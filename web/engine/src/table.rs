//! What the page draws: a frame or a series as labels, columns, dtypes and
//! cells, next to the text FrankenPandas itself prints for it.

use frankenpandas::prelude::*;
use serde_json::{Value, json};

/// One cell: its printed text, whether it is missing, and its kind (`int64`, `float64`, `null`, ...).
pub fn cell(v: &Scalar) -> Value {
    let kind = serde_json::to_value(v)
        .ok()
        .and_then(|j| j.get("kind").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_default();
    json!({ "t": scalar_text(v), "na": v.is_missing(), "k": kind })
}

/// A scalar the way pandas prints it in a table: floats keep a decimal point.
pub fn scalar_text(v: &Scalar) -> String {
    match v {
        Scalar::Float64(f) if f.is_finite() && f.fract() == 0.0 && f.abs() < 1e16 => format!("{f:.1}"),
        Scalar::Float64(f) if f.is_finite() => {
            let short = format!("{f:.6}");
            let trimmed = short.trim_end_matches('0');
            if trimmed.ends_with('.') { format!("{trimmed}0") } else { trimmed.to_owned() }
        }
        other => other.to_string(),
    }
}

fn labels(index: &Index) -> Vec<String> {
    index.labels().iter().map(ToString::to_string).collect()
}

pub fn frame(df: &DataFrame) -> Value {
    let rows = df.len();
    let names: Vec<String> = df.column_names().into_iter().cloned().collect();
    let mut dtypes = Vec::with_capacity(names.len());
    let mut cells: Vec<Vec<Value>> = vec![Vec::with_capacity(names.len()); rows];
    for name in &names {
        if let Some(column) = df.column(name) {
            dtypes.push(column.dtype().to_string());
            for (row, value) in column.values().iter().enumerate().take(rows) {
                cells[row].push(cell(value));
            }
        }
    }
    json!({
        "kind": "frame",
        "index_name": df.index().name().map(ToString::to_string),
        "index": labels(df.index()),
        "columns": names,
        "dtypes": dtypes,
        "cells": cells,
        "shape": [rows, df.column_names().len()],
        "text": df.to_string_table(true),
    })
}

pub fn series(s: &Series) -> Value {
    let values: Vec<Value> = s.values().iter().map(cell).collect();
    json!({
        "kind": "series",
        "name": s.name().to_string(),
        "index_name": s.index().name().map(ToString::to_string),
        "index": labels(s.index()),
        "dtype": s.column().dtype().to_string(),
        "values": values,
        "shape": [s.len()],
        "text": s.to_string(),
    })
}

pub fn scalar(v: &Scalar) -> Value {
    json!({ "kind": "scalar", "value": cell(v), "text": scalar_text(v) })
}
