//! Replays one conformance packet from crates/fp-conformance/fixtures/packets.
//!
//! A packet holds the inputs, the operation, the runtime mode, and the output
//! that pandas 2.2.3 produced for them. This file runs the operation through
//! the same FrankenPandas calls the harness makes and compares the result the
//! way `compare_series_expected` / `compare_dataframe_expected` do: identical
//! index labels, the series name when the packet pins one, the column set (or
//! order, when pinned), and every value under `Scalar::semantic_eq`. The CI
//! harness checks more than this page does (MultiIndex axes, categorical
//! inputs, every option a packet can carry); the page says so.

use crate::{fail, table};
use frankenpandas::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Deserialize)]
struct FixtureSeries {
    name: String,
    index: Vec<IndexLabel>,
    values: Vec<Scalar>,
}

#[derive(Deserialize)]
struct FixtureFrame {
    index: Vec<IndexLabel>,
    columns: BTreeMap<String, Vec<Scalar>>,
    #[serde(default)]
    column_order: Option<Vec<String>>,
}

#[derive(Deserialize)]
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

fn series_of(spec: &FixtureSeries) -> Result<Series, String> {
    let column = Column::from_values(spec.values.clone()).map_err(fail)?;
    Series::new(spec.name.clone(), Index::new(spec.index.clone()), column).map_err(fail)
}

fn order_of(spec: &FixtureFrame) -> Vec<String> {
    let mut order = spec.column_order.clone().unwrap_or_default();
    for name in spec.columns.keys() {
        if !order.contains(name) {
            order.push(name.clone());
        }
    }
    order
}

fn frame_of(spec: &FixtureFrame) -> Result<DataFrame, String> {
    let order = order_of(spec);
    let data: Vec<(&str, Vec<Scalar>)> = order.iter().map(|n| (n.as_str(), spec.columns[n].clone())).collect();
    DataFrame::from_dict_with_index(data, spec.index.clone()).map_err(fail)
}

fn need<'a, T>(v: &'a Option<T>, what: &str) -> Result<&'a T, String> {
    v.as_ref().ok_or_else(|| format!("this packet has no `{what}`"))
}

/// The operations this page can replay. The harness runs every operation in the corpus.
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

fn execute(p: &Packet, ledger: &mut EvidenceLedger) -> Result<Out, String> {
    let policy = if p.mode == "hardened" { RuntimePolicy::hardened(None) } else { RuntimePolicy::strict() };
    let op = p.operation.as_str();
    match op {
        "series_add" | "series_sub" | "series_mul" | "series_div" => {
            let l = series_of(need(&p.left, "left")?)?;
            let r = series_of(need(&p.right, "right")?)?;
            let out = match op {
                "series_add" => l.add_with_policy(&r, &policy, ledger),
                "series_sub" => l.sub_with_policy(&r, &policy, ledger),
                "series_mul" => l.mul_with_policy(&r, &policy, ledger),
                _ => l.div_with_policy(&r, &policy, ledger),
            };
            out.map(Out::Series).map_err(fail)
        }
        "series_value_counts" => {
            let s = series_of(need(&p.left, "left")?)?;
            s.value_counts_with_options(p.value_counts_normalize.unwrap_or(false), true, p.sort_ascending.unwrap_or(false), true)
                .map(Out::Series)
                .map_err(fail)
        }
        "series_isnull" | "series_isna" => series_of(need(&p.left, "left")?)?.isnull().map(Out::Series).map_err(fail),
        "series_notna" | "series_notnull" => series_of(need(&p.left, "left")?)?.notna().map(Out::Series).map_err(fail),
        "series_between" => {
            let s = series_of(need(&p.left, "left")?)?;
            s.between(need(&p.between_left, "between_left")?, need(&p.between_right, "between_right")?, p.between_inclusive.as_deref().unwrap_or("both"))
                .map(Out::Series)
                .map_err(fail)
        }
        "dataframe_head" => frame_of(need(&p.frame, "frame")?)?.head(*need(&p.head_n, "head_n")?).map(Out::Frame).map_err(fail),
        "dataframe_tail" => frame_of(need(&p.frame, "frame")?)?.tail(*need(&p.tail_n, "tail_n")?).map(Out::Frame).map_err(fail),
        "dataframe_sort_values" => frame_of(need(&p.frame, "frame")?)?
            .sort_values(need(&p.sort_column, "sort_column")?, p.sort_ascending.unwrap_or(true))
            .map(Out::Frame)
            .map_err(fail),
        "dataframe_merge" => {
            let l = frame_of(need(&p.frame, "frame")?)?;
            let r = frame_of(need(&p.frame_right, "frame_right")?)?;
            let how = match p.join_type.as_deref().unwrap_or("inner") {
                "inner" => JoinType::Inner,
                "left" => JoinType::Left,
                "right" => JoinType::Right,
                "outer" => JoinType::Outer,
                "cross" => JoinType::Cross,
                other => return Err(format!("unknown join_type {other}")),
            };
            // A cross join takes no keys. (The page leaves out the packet that passes keys to one:
            // that rejection is the harness's argument check, not a FrankenPandas call.)
            let on: Vec<&str> = match (&how, &p.merge_on) {
                (JoinType::Cross, _) => Vec::new(),
                (_, Some(on)) => vec![on.as_str()],
                (_, None) => return Err("this packet has no `merge_on`".to_owned()),
            };
            let m = frankenpandas::merge_dataframes_on(&l, &r, &on, how).map_err(fail)?;
            DataFrame::new_with_column_order(m.index, m.columns, m.column_order).map(Out::Frame).map_err(fail)
        }
        other => Err(format!("this page replays {}; `{other}` runs in the CI harness", SUPPORTED.join(", "))),
    }
}

fn labels_text(labels: &[IndexLabel]) -> Vec<String> {
    labels.iter().map(ToString::to_string).collect()
}

/// pandas' recorded output, drawn the same way as FrankenPandas' output. A packet that does not pin
/// a column order stores its columns as a map; when the names match, they are drawn in the order
/// FrankenPandas returned, so the two tables line up, and the reply says the order was not recorded.
fn expected_table(p: &Packet, actual_order: Option<&[String]>) -> Option<Value> {
    if let Some(s) = &p.expected_series {
        return Some(json!({
            "kind": "series",
            "name": s.name,
            "index": labels_text(&s.index),
            "values": s.values.iter().map(table::cell).collect::<Vec<_>>(),
        }));
    }
    p.expected_frame.as_ref().map(|f| {
        let mut order = order_of(f);
        let pinned = f.column_order.is_some();
        if let (false, Some(actual)) = (pinned, actual_order) {
            let mut sorted = actual.to_vec();
            sorted.sort();
            if sorted == order {
                order = actual.to_vec();
            }
        }
        let rows = f.index.len();
        let cells: Vec<Vec<Value>> = (0..rows)
            .map(|r| order.iter().map(|c| f.columns[c].get(r).map_or(Value::Null, table::cell)).collect())
            .collect();
        json!({ "kind": "frame", "index": labels_text(&f.index), "columns": order, "cells": cells, "order_recorded": pinned })
    })
}

/// Every check the page makes, in the order it makes them; the first failure is the verdict.
fn compare(actual: &Out, p: &Packet) -> Vec<Value> {
    let mut checks = Vec::new();
    let mut check = |what: &str, ok: bool, detail: String| checks.push(json!({ "check": what, "ok": ok, "detail": detail }));
    match (actual, &p.expected_series, &p.expected_frame) {
        (Out::Series(s), Some(e), _) => {
            if let Some(name) = &e.name {
                check("name", s.name().to_string() == *name, format!("{} vs {name}", s.name()));
            }
            let same_index = s.index().labels() == e.index.as_slice();
            check("index labels", same_index, format!("{} vs {} labels", s.len(), e.index.len()));
            let n = s.values().len().min(e.values.len());
            let bad: Vec<usize> = (0..n).filter(|&i| !s.values()[i].semantic_eq(&e.values[i])).collect();
            check("length", s.values().len() == e.values.len(), format!("{} vs {}", s.values().len(), e.values.len()));
            check("values", bad.is_empty(), if bad.is_empty() { format!("{n} of {n} equal") } else { format!("differ at {bad:?}") });
        }
        (Out::Frame(f), _, Some(e)) => {
            check("index labels", f.index().labels() == e.index.as_slice(), format!("{} vs {} rows", f.len(), e.index.len()));
            let actual_names: Vec<String> = f.column_names().into_iter().cloned().collect();
            if let Some(order) = &e.column_order {
                check("column order", &actual_names == order, format!("{actual_names:?}"));
            } else {
                let mut a = actual_names.clone();
                a.sort();
                let b: Vec<String> = e.columns.keys().cloned().collect();
                check("column set", a == b, format!("{actual_names:?}"));
            }
            let mut equal = 0usize;
            let mut total = 0usize;
            let mut bad = Vec::new();
            for (name, want) in &e.columns {
                let Some(col) = f.column(name) else {
                    bad.push(format!("{name} missing"));
                    continue;
                };
                for (i, w) in want.iter().enumerate() {
                    total += 1;
                    match col.values().get(i) {
                        Some(v) if v.semantic_eq(w) => equal += 1,
                        _ => bad.push(format!("{name}[{i}]")),
                    }
                }
            }
            check("values", bad.is_empty(), if bad.is_empty() { format!("{equal} of {total} equal") } else { format!("differ at {}", bad.join(", ")) });
        }
        _ => check("shape", false, "FrankenPandas returned a different kind of result".to_owned()),
    }
    checks
}

pub fn replay(request: &Value) -> Result<Value, String> {
    let raw = request.get("packet").ok_or("the request has no packet")?;
    let p: Packet = serde_json::from_value(raw.clone()).map_err(|e| format!("could not read the packet: {e}"))?;
    let mut ledger = EvidenceLedger::new();
    let result = execute(&p, &mut ledger);
    let actual_order: Option<Vec<String>> = match &result {
        Ok(Out::Frame(f)) => Some(f.column_names().into_iter().cloned().collect()),
        _ => None,
    };
    let (actual, checks, verdict) = match (&result, &p.expected_error_contains) {
        (Err(msg), Some(want)) => {
            let ok = msg.contains(want.as_str());
            (json!({ "kind": "error", "text": msg }), vec![json!({ "check": "error message", "ok": ok, "detail": format!("contains {want:?}") })], ok)
        }
        (Err(msg), None) => (json!({ "kind": "error", "text": msg }), vec![json!({ "check": "ran", "ok": false, "detail": msg })], false),
        (Ok(_), Some(want)) => (json!({ "kind": "none" }), vec![json!({ "check": "error message", "ok": false, "detail": format!("pandas raised an error containing {want:?}; FrankenPandas returned a value") })], false),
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
        "expected": expected_table(&p, actual_order.as_deref()).unwrap_or_else(|| json!({ "kind": "error", "text": p.expected_error_contains })),
        "checks": checks,
        "match": verdict,
        "ledger": serde_json::to_value(ledger.records()).unwrap_or(Value::Null),
    }))
}
