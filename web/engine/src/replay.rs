//! Replays one conformance packet from crates/fp-conformance/fixtures/packets.
//!
//! A packet holds the inputs, the operation, the runtime mode, and the output
//! that pandas 2.2.3 produced for them. This file builds the inputs the way the
//! harness does (columns in the packet's order, nullable Int64/boolean for an int
//! or bool payload with a hole, the hardened policy's 100,000-row cap), makes the
//! same FrankenPandas call, and compares the result the way
//! `compare_series_expected` / `compare_dataframe_expected` do: identical index
//! labels, the series name when the packet pins one, the column set (or order,
//! when pinned), flat axes, and every value under `Scalar::semantic_eq`.
//!
//! It replays only the operations in `SUPPORTED`, with only the fields it reads;
//! a packet that carries more (categorical columns, MultiIndex axes, merge
//! options) runs in the CI harness, and the page leaves it out.

use std::collections::{BTreeMap, BTreeSet};

use frankenpandas::prelude::*;
use serde::{
    Deserialize,
    de::{Deserializer, MapAccess, Visitor},
};
use serde_json::{Value, json};

use crate::{fail, table};

/// A frame's `columns` in the order the packet's JSON wrote them, as the harness's
/// `OrderedColumnData` reads them: a repeated name keeps its first place and its last values.
struct Columns(Vec<(String, Vec<Scalar>)>);

impl Columns {
    fn get(&self, name: &str) -> Option<&Vec<Scalar>> {
        self.0.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }
}

impl<'de> Deserialize<'de> for Columns {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Ordered;
        impl<'de> Visitor<'de> for Ordered {
            type Value = Columns;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a map of column name to values")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Columns, A::Error> {
                let mut out: Vec<(String, Vec<Scalar>)> = Vec::new();
                while let Some((name, values)) = access.next_entry::<String, Vec<Scalar>>()? {
                    match out.iter_mut().find(|(n, _)| *n == name) {
                        Some(slot) => slot.1 = values,
                        None => out.push((name, values)),
                    }
                }
                Ok(Columns(out))
            }
        }
        deserializer.deserialize_map(Ordered)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FixtureSeries {
    name: String,
    index: Vec<IndexLabel>,
    values: Vec<Scalar>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FixtureFrame {
    index: Vec<IndexLabel>,
    columns: Columns,
    #[serde(default)]
    column_order: Option<Vec<String>>,
    // Read only to refuse them: a frame that carries one is not the frame this page would build.
    #[serde(default)]
    categorical_columns: Option<Value>,
    #[serde(default)]
    row_multiindex: Option<Value>,
    #[serde(default)]
    column_multiindex: Option<Value>,
}

impl FixtureFrame {
    fn flat(&self, what: &str) -> Result<(), String> {
        for (field, set) in [
            ("categorical_columns", self.categorical_columns.is_some()),
            ("row_multiindex", self.row_multiindex.is_some()),
            ("column_multiindex", self.column_multiindex.is_some()),
        ] {
            if set {
                return Err(format!(
                    "`{what}` carries `{field}`, which this page does not replay; the CI harness does"
                ));
            }
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExpectedSeries {
    #[serde(default)]
    name: Option<String>,
    index: Vec<IndexLabel>,
    values: Vec<Scalar>,
}

#[derive(Deserialize)]
struct Packet {
    packet_id: String,
    case_id: String,
    mode: String,
    operation: String,
    left: Option<FixtureSeries>,
    right: Option<FixtureSeries>,
    frame: Option<FixtureFrame>,
    frame_right: Option<FixtureFrame>,
    expected_series: Option<ExpectedSeries>,
    expected_frame: Option<FixtureFrame>,
    expected_error_contains: Option<String>,
    join_type: Option<String>,
    merge_on: Option<String>,
    head_n: Option<i64>,
    tail_n: Option<i64>,
    sort_column: Option<String>,
    sort_ascending: Option<bool>,
    value_counts_normalize: Option<bool>,
    between_left: Option<Scalar>,
    between_right: Option<Scalar>,
    between_inclusive: Option<String>,
}

enum Out {
    Series(Series),
    Frame(DataFrame),
}

/// The harness's `declared_payload_dtype`: an int or bool payload with a missing value is
/// pandas' nullable Int64 or boolean; any other payload is left to inference.
fn column_of(values: Vec<Scalar>) -> Result<Column, String> {
    let mut kinds = BTreeSet::new();
    let mut holes = false;
    for v in &values {
        if v.is_missing() {
            holes = true;
        } else {
            kinds.insert(v.dtype());
        }
    }
    let declared = match (holes, kinds.len(), kinds.first()) {
        (true, 1, Some(DType::Int64)) => Some(DType::Int64Nullable),
        (true, 1, Some(DType::Bool)) => Some(DType::BoolNullable),
        _ => None,
    };
    match declared {
        Some(dtype) => Column::new(dtype, values).map_err(fail),
        None => Column::from_values(values).map_err(fail),
    }
}

fn series_of(spec: &FixtureSeries) -> Result<Series, String> {
    Series::new(
        spec.name.clone(),
        Index::new(spec.index.clone()),
        column_of(spec.values.clone())?,
    )
    .map_err(fail)
}

/// `column_order` first, then the rest in the packet's order (the harness's `resolve_frame_column_order`).
fn order_of(spec: &FixtureFrame) -> Result<Vec<String>, String> {
    let mut order = Vec::new();
    for name in spec.column_order.iter().flatten() {
        if spec.columns.get(name).is_none() {
            return Err(format!(
                "frame column_order references missing column '{name}'"
            ));
        }
        order.push(name.clone());
    }
    for (name, _) in &spec.columns.0 {
        if !order.contains(name) {
            order.push(name.clone());
        }
    }
    Ok(order)
}

fn frame_of(spec: &FixtureFrame, what: &str) -> Result<DataFrame, String> {
    spec.flat(what)?;
    let order = order_of(spec)?;
    let mut columns = BTreeMap::new();
    for name in &order {
        let values = spec
            .columns
            .get(name)
            .ok_or_else(|| format!("frame is missing column '{name}'"))?;
        if values.len() != spec.index.len() {
            return Err(format!(
                "column '{name}' has {} values but the index has {}",
                values.len(),
                spec.index.len()
            ));
        }
        columns.insert(name.clone(), column_of(values.clone())?);
    }
    DataFrame::new_with_column_order(Index::new(spec.index.clone()), columns, order).map_err(fail)
}

fn need<'a, T>(v: &'a Option<T>, what: &str) -> Result<&'a T, String> {
    v.as_ref()
        .ok_or_else(|| format!("this packet has no `{what}`"))
}

/// The operations this page can replay (web/src/samples.ts lists the same). The harness runs every operation in the corpus.
pub const SUPPORTED: &[&str] = &[
    "series_add",
    "series_sub",
    "series_mul",
    "series_div",
    "series_value_counts",
    "series_isnull",
    "series_isna",
    "series_notna",
    "series_notnull",
    "series_between",
    "dataframe_head",
    "dataframe_tail",
    "dataframe_sort_values",
    "dataframe_merge",
];

fn execute(p: &Packet, policy: &RuntimePolicy, ledger: &mut EvidenceLedger) -> Result<Out, String> {
    let op = p.operation.as_str();
    match op {
        "series_add" | "series_sub" | "series_mul" | "series_div" => {
            let l = series_of(need(&p.left, "left")?)?;
            let r = series_of(need(&p.right, "right")?)?;
            let out = match op {
                "series_add" => l.add_with_policy(&r, policy, ledger),
                "series_sub" => l.sub_with_policy(&r, policy, ledger),
                "series_mul" => l.mul_with_policy(&r, policy, ledger),
                _ => l.div_with_policy(&r, policy, ledger),
            };
            out.map(Out::Series).map_err(fail)
        }
        "series_value_counts" => {
            let s = series_of(need(&p.left, "left")?)?;
            s.value_counts_with_options(
                p.value_counts_normalize.unwrap_or(false),
                true,
                p.sort_ascending.unwrap_or(false),
                true,
            )
            .map(Out::Series)
            .map_err(fail)
        }
        "series_isnull" | "series_isna" => series_of(need(&p.left, "left")?)?
            .isnull()
            .map(Out::Series)
            .map_err(fail),
        "series_notna" | "series_notnull" => series_of(need(&p.left, "left")?)?
            .notna()
            .map(Out::Series)
            .map_err(fail),
        "series_between" => {
            let s = series_of(need(&p.left, "left")?)?;
            s.between(
                need(&p.between_left, "between_left")?,
                need(&p.between_right, "between_right")?,
                p.between_inclusive.as_deref().unwrap_or("both"),
            )
            .map(Out::Series)
            .map_err(fail)
        }
        "dataframe_head" => frame_of(need(&p.frame, "frame")?, "frame")?
            .head(*need(&p.head_n, "head_n")?)
            .map(Out::Frame)
            .map_err(fail),
        "dataframe_tail" => frame_of(need(&p.frame, "frame")?, "frame")?
            .tail(*need(&p.tail_n, "tail_n")?)
            .map(Out::Frame)
            .map_err(fail),
        "dataframe_sort_values" => frame_of(need(&p.frame, "frame")?, "frame")?
            .sort_values(
                need(&p.sort_column, "sort_column")?,
                p.sort_ascending.unwrap_or(true),
            )
            .map(Out::Frame)
            .map_err(fail),
        "dataframe_merge" => {
            let l = frame_of(need(&p.frame, "frame")?, "frame")?;
            let r = frame_of(need(&p.frame_right, "frame_right")?, "frame_right")?;
            let how = match need(&p.join_type, "join_type")?.as_str() {
                "inner" => JoinType::Inner,
                "left" => JoinType::Left,
                "right" => JoinType::Right,
                "outer" => JoinType::Outer,
                "cross" => JoinType::Cross,
                other => return Err(format!("unknown join_type {other}")),
            };
            // A cross join takes no keys. (The page leaves out the packet that passes keys to one:
            // that rejection is the harness's argument check, not a FrankenPandas call.)
            let on: Vec<&str> = match (&how, p.merge_on.as_deref().map(str::trim)) {
                (JoinType::Cross, _) => Vec::new(),
                (_, Some("")) => {
                    return Err("dataframe_merge merge_on must be a non-empty string".to_owned());
                }
                (_, Some(on)) => vec![on],
                (_, None) => return Err("this packet has no `merge_on`".to_owned()),
            };
            let m = frankenpandas::merge_dataframes_on(&l, &r, &on, how).map_err(fail)?;
            DataFrame::new_with_column_order(m.index, m.columns, m.column_order)
                .map(Out::Frame)
                .map_err(fail)
        }
        other => Err(format!(
            "this page replays {}; `{other}` runs in the CI harness",
            SUPPORTED.join(", ")
        )),
    }
}

fn labels_text(labels: &[IndexLabel]) -> Vec<String> {
    labels.iter().map(ToString::to_string).collect()
}

/// pandas' recorded output, drawn the same way as FrankenPandas' output. A packet that does not pin
/// a column order is compared as a set of columns; when the names match, they are drawn in the order
/// FrankenPandas returned, so the two tables line up, and the reply says the order was not recorded.
fn expected_table(p: &Packet, actual_order: Option<&[String]>) -> Result<Option<Value>, String> {
    if let Some(s) = &p.expected_series {
        return Ok(Some(json!({
            "kind": "series",
            "name": s.name,
            "index": labels_text(&s.index),
            "values": s.values.iter().map(table::cell).collect::<Vec<_>>(),
        })));
    }
    let Some(f) = &p.expected_frame else {
        return Ok(None);
    };
    let mut order = order_of(f)?;
    let pinned = f.column_order.is_some();
    if let (false, Some(actual)) = (pinned, actual_order) {
        let (mut a, mut b) = (actual.to_vec(), order.clone());
        a.sort();
        b.sort();
        if a == b {
            order = actual.to_vec();
        }
    }
    let cells: Vec<Vec<Value>> = (0..f.index.len())
        .map(|r| {
            order
                .iter()
                .map(|c| {
                    f.columns
                        .get(c)
                        .and_then(|v| v.get(r))
                        .map_or(Value::Null, table::cell)
                })
                .collect()
        })
        .collect();
    Ok(Some(
        json!({ "kind": "frame", "index": labels_text(&f.index), "columns": order, "cells": cells, "order_recorded": pinned }),
    ))
}

/// Every check the page makes, in the order it makes them; the first failure is the verdict.
fn compare(actual: &Out, p: &Packet) -> Vec<Value> {
    let mut checks = Vec::new();
    let mut check = |what: &str, ok: bool, detail: String| {
        checks.push(json!({ "check": what, "ok": ok, "detail": detail }))
    };
    match (actual, &p.expected_series, &p.expected_frame) {
        (Out::Series(s), Some(e), _) => {
            if let Some(name) = &e.name {
                check("name", s.name() == name, format!("{} vs {name}", s.name()));
            }
            let same_index = s.index().labels() == e.index.as_slice();
            check(
                "index labels",
                same_index,
                format!("{} vs {} labels", s.len(), e.index.len()),
            );
            check(
                "length",
                s.values().len() == e.values.len(),
                format!("{} vs {}", s.values().len(), e.values.len()),
            );
            let n = s.values().len().min(e.values.len());
            let bad: Vec<usize> = (0..n)
                .filter(|&i| !s.values()[i].semantic_eq(&e.values[i]))
                .collect();
            check(
                "values",
                bad.is_empty(),
                if bad.is_empty() {
                    format!("{n} of {n} equal")
                } else {
                    format!("differ at {bad:?}")
                },
            );
        }
        (Out::Frame(f), _, Some(e)) => {
            check(
                "index labels",
                f.index().labels() == e.index.as_slice(),
                format!("{} vs {} rows", f.len(), e.index.len()),
            );
            let actual_names: Vec<String> = f.column_names().into_iter().cloned().collect();
            if let Some(order) = &e.column_order {
                check(
                    "column order",
                    &actual_names == order,
                    format!("{actual_names:?}"),
                );
            } else {
                let mut a = actual_names.clone();
                a.sort();
                let mut b: Vec<String> = e.columns.0.iter().map(|(n, _)| n.clone()).collect();
                b.sort();
                check("column set", a == b, format!("{actual_names:?}"));
            }
            let flat = f.row_multiindex().is_none() && f.column_multiindex().is_none();
            check(
                "flat axes",
                flat,
                if flat {
                    "no MultiIndex, as recorded".to_owned()
                } else {
                    "FrankenPandas returned a MultiIndex".to_owned()
                },
            );
            let mut equal = 0usize;
            let mut total = 0usize;
            let mut bad = Vec::new();
            for (name, want) in &e.columns.0 {
                let Some(col) = f.column(name) else {
                    bad.push(format!("{name} missing"));
                    continue;
                };
                if col.values().len() != want.len() {
                    bad.push(format!(
                        "{name} has {} values, not {}",
                        col.values().len(),
                        want.len()
                    ));
                    continue;
                }
                for (i, w) in want.iter().enumerate() {
                    total += 1;
                    if col.values()[i].semantic_eq(w) {
                        equal += 1;
                    } else {
                        bad.push(format!("{name}[{i}]"));
                    }
                }
            }
            check(
                "values",
                bad.is_empty(),
                if bad.is_empty() {
                    format!("{equal} of {total} equal")
                } else {
                    format!("differ at {}", bad.join(", "))
                },
            );
        }
        _ => check(
            "shape",
            false,
            "FrankenPandas returned a different kind of result".to_owned(),
        ),
    }
    checks
}

pub fn replay(request: &Value) -> Result<Value, String> {
    let raw = request.get("packet").ok_or("the request has no packet")?;
    let p: Packet = serde_json::from_value(raw.clone())
        .map_err(|e| format!("could not read the packet: {e}"))?;
    // The harness's policies (fp-conformance: RuntimePolicy::hardened(Some(100_000)) for a hardened packet).
    let policy = match p.mode.as_str() {
        "strict" => RuntimePolicy::strict(),
        "hardened" => RuntimePolicy::hardened(Some(100_000)),
        other => {
            return Err(format!(
                "unknown mode `{other}`; a packet runs strict or hardened"
            ));
        }
    };
    if let Some(e) = &p.expected_frame {
        e.flat("expected_frame")?;
    }
    let mut ledger = EvidenceLedger::new();
    let result = execute(&p, &policy, &mut ledger);
    let actual_order: Option<Vec<String>> = match &result {
        Ok(Out::Frame(f)) => Some(f.column_names().into_iter().cloned().collect()),
        _ => None,
    };
    let (actual, checks, verdict) = match (&result, &p.expected_error_contains) {
        (Err(msg), Some(want)) => {
            let ok = msg.contains(want.as_str());
            (
                json!({ "kind": "error", "text": msg }),
                vec![
                    json!({ "check": "error message", "ok": ok, "detail": format!("contains {want:?}") }),
                ],
                ok,
            )
        }
        (Err(msg), None) => (
            json!({ "kind": "error", "text": msg }),
            vec![json!({ "check": "ran", "ok": false, "detail": msg })],
            false,
        ),
        (Ok(_), Some(want)) => (
            json!({ "kind": "none" }),
            vec![
                json!({ "check": "error message", "ok": false, "detail": format!("pandas raised an error containing {want:?}; FrankenPandas returned a value") }),
            ],
            false,
        ),
        (Ok(out), None) => {
            let checks = compare(out, &p);
            let ok = checks.iter().all(|c| c["ok"] == Value::Bool(true));
            let shown = match out {
                Out::Series(s) => table::series(s),
                Out::Frame(f) => table::frame(f),
            };
            (shown, checks, ok)
        }
    };
    Ok(json!({
        "packet_id": p.packet_id,
        "case_id": p.case_id,
        "mode": p.mode,
        "operation": p.operation,
        "actual": actual,
        "expected": expected_table(&p, actual_order.as_deref())?.unwrap_or_else(|| json!({ "kind": "error", "text": p.expected_error_contains })),
        "checks": checks,
        "match": verdict,
        "ledger": serde_json::to_value(ledger.records()).unwrap_or(Value::Null),
    }))
}
