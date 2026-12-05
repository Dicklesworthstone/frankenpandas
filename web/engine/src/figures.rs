//! The engine behind the explanatory figures: alignment with its evidence
//! ledger, three-valued logic and validity bits, IO round trips, and the
//! runtime's admission decisions.

use std::time::Instant;

use frankenpandas::prelude::*;
use serde_json::{Value, json};

use crate::{fail, table};

fn label_of(v: &Value) -> Result<IndexLabel, String> {
    match v {
        Value::Number(n) => n
            .as_i64()
            .map(IndexLabel::from)
            .ok_or_else(|| format!("index label {n} should be a whole number")),
        Value::String(s) => Ok(IndexLabel::from(s.as_str())),
        other => Err(format!(
            "index label {other} should be text or a whole number"
        )),
    }
}

fn value_of(v: &Value) -> Result<Scalar, String> {
    match v {
        Value::Null => Ok(Scalar::Null(NullKind::NaN)),
        Value::Bool(b) => Ok(Scalar::Bool(*b)),
        Value::Number(n) => Ok(n.as_i64().map_or_else(
            || Scalar::Float64(n.as_f64().unwrap_or(f64::NAN)),
            Scalar::Int64,
        )),
        Value::String(s) => Ok(Scalar::Utf8(s.clone())),
        other => Err(format!("value {other} is not a scalar")),
    }
}

/// The page's values as pandas would hold them: ints with a missing value among them become
/// float64, as `pd.Series([1, None, 3])` does.
fn values_of(raw: &[Value]) -> Result<Vec<Scalar>, String> {
    let mut values = raw.iter().map(value_of).collect::<Result<Vec<_>, _>>()?;
    let holes = values.iter().any(Scalar::is_missing);
    let ints = values
        .iter()
        .all(|v| v.is_missing() || matches!(v, Scalar::Int64(_) | Scalar::Float64(_)));
    if holes && ints {
        for v in &mut values {
            if let Scalar::Int64(i) = *v {
                // Exact for the |i| < 2**53 a page input carries.
                #[allow(clippy::cast_precision_loss)]
                let f = i as f64;
                *v = Scalar::Float64(f);
            }
        }
    }
    Ok(values)
}

/// `{ name, index: [...], values: [...] }` from the page.
fn series_from(spec: &Value, fallback: &str) -> Result<Series, String> {
    let name = spec.get("name").and_then(Value::as_str).unwrap_or(fallback);
    let labels = spec
        .get("index")
        .and_then(Value::as_array)
        .ok_or("a series needs an index")?;
    let values = spec
        .get("values")
        .and_then(Value::as_array)
        .ok_or("a series needs values")?;
    if labels.len() != values.len() {
        return Err(format!(
            "{name} has {} labels and {} values",
            labels.len(),
            values.len()
        ));
    }
    if labels.len() > 64 {
        return Err("this figure takes up to 64 labels".to_owned());
    }
    let labels = labels.iter().map(label_of).collect::<Result<Vec<_>, _>>()?;
    let values = values_of(values)?;
    Series::from_values(name, labels, values).map_err(fail)
}

fn policy_from(request: &Value) -> RuntimePolicy {
    let cap = request
        .get("cap")
        .and_then(Value::as_u64)
        .and_then(|c| usize::try_from(c).ok());
    match request.get("mode").and_then(Value::as_str) {
        Some("hardened") => RuntimePolicy::hardened(cap),
        _ => RuntimePolicy::strict(),
    }
}

fn ledger_json(ledger: &EvidenceLedger) -> Value {
    let cards: Vec<String> = ledger
        .records()
        .iter()
        .map(|r| decision_to_card(r).render_plain())
        .collect();
    json!({
        "records": serde_json::to_value(ledger.records()).unwrap_or(Value::Null),
        "witnesses": serde_json::to_value(ledger.semantic_witnesses()).unwrap_or(Value::Null),
        "cards": cards,
    })
}

/// `left <op> right` through `Series::*_with_policy`, plus the alignment plan it ran on.
pub fn align(request: &Value) -> Result<Value, String> {
    let left = series_from(request.get("left").ok_or("no left series")?, "left")?;
    let right = series_from(request.get("right").ok_or("no right series")?, "right")?;
    let plan = align_union(left.index(), right.index());
    let policy = policy_from(request);
    let mut ledger = EvidenceLedger::new();
    let op = request
        .get("operator")
        .and_then(Value::as_str)
        .unwrap_or("add");
    let started = Instant::now();
    let result = match op {
        "add" => left.add_with_policy(&right, &policy, &mut ledger),
        "sub" => left.sub_with_policy(&right, &policy, &mut ledger),
        "mul" => left.mul_with_policy(&right, &policy, &mut ledger),
        "div" => left.div_with_policy(&right, &policy, &mut ledger),
        other => return Err(format!("unknown operator {other}")),
    };
    let micros = started.elapsed().as_secs_f64() * 1e6;
    let pos = |p: &[Option<usize>]| {
        p.iter()
            .map(|x| x.map_or(Value::Null, |v| json!(v)))
            .collect::<Vec<_>>()
    };
    Ok(json!({
        "left": table::series(&left),
        "right": table::series(&right),
        "plan": {
            "union": plan.union_index.labels().iter().map(ToString::to_string).collect::<Vec<_>>(),
            "left": pos(&plan.left_positions),
            "right": pos(&plan.right_positions),
            "duplicates": left.index().has_duplicates() || right.index().has_duplicates(),
        },
        "result": match &result { Ok(s) => table::series(s), Err(e) => json!({ "kind": "error", "text": e.to_string() }) },
        "ledger": ledger_json(&ledger),
        "micros": micros,
    }))
}

fn pack_bits(mask: &ValidityMask) -> (Vec<String>, Vec<bool>) {
    let bits: Vec<bool> = mask.bits().collect();
    let words = bits
        .chunks(64)
        .map(|chunk| {
            let word = chunk
                .iter()
                .enumerate()
                .fold(0u64, |w, (i, &b)| if b { w | (1 << i) } else { w });
            format!("{word:016x}")
        })
        .collect();
    (words, bits)
}

/// Kleene `&` / `|` over every pair of True, False, NA; and, for a column with
/// holes, its validity bits and what the reductions do with them.
pub fn logic(request: &Value) -> Result<Value, String> {
    let mut out = serde_json::Map::new();
    let truth = [Value::Bool(true), Value::Bool(false), Value::Null];
    let mut a = Vec::new();
    let mut b = Vec::new();
    for x in &truth {
        for y in &truth {
            a.push(x.clone());
            b.push(y.clone());
        }
    }
    let to_bool = |vs: &[Value]| -> Vec<Scalar> {
        vs.iter()
            .map(|v| {
                v.as_bool()
                    .map_or(Scalar::Null(NullKind::Null), Scalar::Bool)
            })
            .collect()
    };
    let idx: Vec<IndexLabel> = (0..9).map(IndexLabel::from).collect();
    let sa = Series::from_values("a", idx.clone(), to_bool(&a)).map_err(fail)?;
    let sb = Series::from_values("b", idx, to_bool(&b)).map_err(fail)?;
    out.insert(
        "kleene".into(),
        json!({
            "a": sa.values().iter().map(table::cell).collect::<Vec<_>>(),
            "b": sb.values().iter().map(table::cell).collect::<Vec<_>>(),
            "and": sa.and(&sb).map(|s| table::series(&s)).map_err(fail)?,
            "or": sa.or(&sb).map(|s| table::series(&s)).map_err(fail)?,
            "dtype": sa.column().dtype().to_string(),
        }),
    );

    if let Some(values) = request.get("values").and_then(Value::as_array) {
        if values.len() > 256 {
            return Err("this figure takes up to 256 values".to_owned());
        }
        let scalars = values_of(values)?;
        let idx: Vec<IndexLabel> = (0..i64::try_from(scalars.len()).unwrap_or(0))
            .map(IndexLabel::from)
            .collect();
        let s = Series::from_values("x", idx, scalars).map_err(fail)?;
        let (words, bits) = pack_bits(s.column().validity());
        let reduce = |r: Result<Scalar, FrameError>| {
            r.map_or_else(|e| json!({ "error": e.to_string() }), |v| table::scalar(&v))
        };
        out.insert(
            "mask".into(),
            json!({
                "series": table::series(&s),
                "dtype": s.column().dtype().to_string(),
                "bits": bits,
                "words": words,
                "valid": s.column().validity().count_valid(),
                "len": s.len(),
                "sum": reduce(s.sum()),
                "mean": reduce(s.mean()),
                "count": s.count(),
                "isna": s.isna().map(|x| table::series(&x)).map_err(fail)?,
                "fillna0": s.fillna(&Scalar::Int64(0)).map(|x| table::series(&x)).map_err(fail)?,
            }),
        );
    }
    Ok(Value::Object(out))
}

#[cfg(feature = "io")]
fn hex_head(bytes: &[u8], n: usize) -> String {
    bytes
        .iter()
        .take(n)
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(feature = "io")]
fn text_head(s: &str, n: usize) -> String {
    let mut out: String = s.chars().take(n).collect();
    if s.chars().count() > n {
        out.push('…');
    }
    out
}

#[cfg(feature = "io")]
/// Which of the original columns came back with every value equal.
fn round_trip(original: &DataFrame, back: &DataFrame) -> Value {
    let mut same = Vec::new();
    let mut changed = Vec::new();
    for name in original.column_names() {
        let a = original.column(name);
        let b = back.column(name);
        match (a, b) {
            (Some(a), Some(b)) if a.values().len() == b.values().len() && a.values().iter().zip(b.values()).all(|(x, y)| x.semantic_eq(y)) => {
                let dtype_kept = a.dtype() == b.dtype();
                same.push(json!({ "name": name, "dtype": b.dtype().to_string(), "dtype_kept": dtype_kept }));
            }
            (Some(_), Some(b)) => changed.push(json!({ "name": name, "why": format!("values differ (came back as {})", b.dtype()) })),
            _ => changed.push(json!({ "name": name, "why": "not in the read-back frame" })),
        }
    }
    let extra: Vec<String> = back
        .column_names()
        .into_iter()
        .filter(|n| original.column(n).is_none())
        .cloned()
        .collect();
    json!({ "same": same, "changed": changed, "extra": extra, "shape": [back.len(), back.column_names().len()] })
}

#[cfg(feature = "io")]
/// Each writer on one frame, then the matching reader on what it wrote.
pub fn io(request: &Value) -> Result<Value, String> {
    let csv = request.get("csv").and_then(Value::as_str).ok_or("no csv")?;
    let df = read_csv_str(csv).map_err(fail)?;
    let only: Option<Vec<&str>> = request
        .get("formats")
        .and_then(Value::as_array)
        .map(|v| v.iter().filter_map(Value::as_str).collect());
    let wanted = |f: &str| only.as_ref().is_none_or(|o| o.contains(&f));
    let mut rows = Vec::new();

    macro_rules! text_format {
        ($id:literal, $label:literal, $write:expr, $read:expr) => {
            if wanted($id) {
                let t = Instant::now();
                let written: Result<String, _> = $write;
                let write_us = t.elapsed().as_secs_f64() * 1e6;
                match written {
                    Ok(s) => {
                        let t = Instant::now();
                        let back: Option<Result<DataFrame, IoError>> = $read(&s);
                        let read_us = t.elapsed().as_secs_f64() * 1e6;
                        rows.push(json!({
                            "id": $id, "label": $label, "binary": false, "bytes": s.len(),
                            "preview": text_head(&s, 900), "write_us": write_us,
                            "read_us": back.as_ref().map(|_| read_us),
                            "round_trip": match back { Some(Ok(b)) => round_trip(&df, &b), Some(Err(e)) => json!({ "error": e.to_string() }), None => Value::Null },
                        }));
                    }
                    Err(e) => rows.push(json!({ "id": $id, "label": $label, "error": e.to_string() })),
                }
            }
        };
    }
    macro_rules! binary_format {
        ($id:literal, $label:literal, $write:expr, $read:expr) => {
            if wanted($id) {
                let t = Instant::now();
                let written: Result<Vec<u8>, _> = $write;
                let write_us = t.elapsed().as_secs_f64() * 1e6;
                match written {
                    Ok(bytes) => {
                        let t = Instant::now();
                        let back: Result<DataFrame, IoError> = $read(&bytes);
                        let read_us = t.elapsed().as_secs_f64() * 1e6;
                        rows.push(json!({
                            "id": $id, "label": $label, "binary": true, "bytes": bytes.len(),
                            "preview": hex_head(&bytes, 48), "write_us": write_us, "read_us": read_us,
                            "round_trip": match back { Ok(b) => round_trip(&df, &b), Err(e) => json!({ "error": e.to_string() }) },
                        }));
                    }
                    Err(e) => rows.push(json!({ "id": $id, "label": $label, "error": e.to_string() })),
                }
            }
        };
    }

    text_format!("csv", "CSV", write_csv_string(&df), |s: &str| Some(
        read_csv_str(s)
    ));
    text_format!(
        "json",
        "JSON (records)",
        write_json_string(&df, JsonOrient::Records),
        |s: &str| Some(read_json_str(s, JsonOrient::Records))
    );
    text_format!("jsonl", "JSON Lines", write_jsonl_string(&df), |s: &str| {
        Some(read_jsonl_str(s))
    });
    text_format!("html", "HTML", write_html_string(&df), |s: &str| Some(
        read_html_str(s)
    ));
    text_format!("xml", "XML", write_xml_string(&df), |s: &str| Some(
        read_xml_str(s)
    ));
    text_format!(
        "markdown",
        "Markdown",
        write_markdown_string(&df),
        |_s: &str| None
    );
    text_format!("latex", "LaTeX", write_latex_string(&df), |_s: &str| None);
    binary_format!(
        "parquet",
        "Parquet",
        write_parquet_bytes(&df),
        |b: &[u8]| read_parquet_bytes(b)
    );
    binary_format!(
        "feather",
        "Feather (Arrow IPC file)",
        write_feather_bytes(&df),
        |b: &[u8]| read_feather_bytes(b)
    );
    binary_format!(
        "arrow",
        "Arrow IPC stream",
        write_ipc_stream_bytes(&df),
        |b: &[u8]| read_ipc_stream_bytes(b)
    );
    binary_format!(
        "excel",
        "Excel (.xlsx)",
        write_excel_bytes(&df),
        |b: &[u8]| read_excel_bytes(b, &ExcelReadOptions::default())
    );
    binary_format!("pickle", "pickle", write_pickle_bytes(&df), |b: &[u8]| {
        read_pickle_bytes(b)
    });
    binary_format!(
        "stata",
        "Stata (.dta)",
        write_stata_bytes(&df),
        |b: &[u8]| read_stata_bytes(b, true)
    );

    let svg = match request.get("plot").and_then(Value::as_str) {
        Some(kind) => {
            let numeric: Vec<&str> = df
                .column_names()
                .into_iter()
                .filter(|n| {
                    df.column(n)
                        .is_some_and(|c| matches!(c.dtype(), DType::Int64 | DType::Float64))
                })
                .map(String::as_str)
                .collect();
            let plotted = df.select_columns(&numeric).map_err(fail)?;
            let svg = match kind {
                "bar" => plotted.bar_to_svg(),
                "area" => plotted.area_to_svg(),
                "hist" => plotted.hist_to_svg(),
                "box" => plotted.boxplot_to_svg(),
                _ => plotted.line_to_svg(),
            };
            svg.map_or_else(|e| json!({ "error": e.to_string() }), Value::String)
        }
        None => Value::Null,
    };
    Ok(json!({ "frame": table::frame(&df), "formats": rows, "svg": svg }))
}

/// One admission decision, and the evidence record it leaves.
pub fn decide(request: &Value) -> Result<Value, String> {
    let policy = policy_from(request);
    let mut ledger = EvidenceLedger::new();
    let action = match request.get("kind").and_then(Value::as_str) {
        Some("join") => {
            let rows = request
                .get("rows")
                .and_then(Value::as_u64)
                .ok_or("a join decision needs rows")?;
            policy.decide_join_admission(usize::try_from(rows).unwrap_or(usize::MAX), &mut ledger)
        }
        _ => {
            let subject = request
                .get("subject")
                .and_then(Value::as_str)
                .unwrap_or("read_csv");
            let detail = request
                .get("detail")
                .and_then(Value::as_str)
                .unwrap_or("engine='pyarrow'");
            policy.decide_unknown_feature(subject, detail, &mut ledger)
        }
    };
    Ok(
        json!({ "action": serde_json::to_value(action).unwrap_or(Value::Null), "ledger": ledger_json(&ledger) }),
    )
}
