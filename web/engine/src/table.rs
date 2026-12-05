//! What the page draws: a frame or a series as row labels, columns, dtypes and
//! cells, and a scalar as Python would print it.

use frankenpandas::prelude::*;
use serde_json::{Value, json};

/// One cell: its printed text, whether it is missing, and its kind (`int64`, `float64`, `null`, ...).
pub fn cell(v: &Scalar) -> Value {
    cell_as(v, scalar_text(v))
}

fn cell_as(v: &Scalar, text: String) -> Value {
    let kind = serde_json::to_value(v)
        .ok()
        .and_then(|j| j.get("kind").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_default();
    json!({ "t": text, "na": v.is_missing(), "k": kind })
}

/// `5e-08` as `5.000000e-08`, pandas' table spelling of an exponent.
fn exponent(f: f64, precision: Option<usize>) -> String {
    let s = match precision {
        Some(p) => format!("{f:.p$e}"),
        None => format!("{f:e}"),
    };
    let (mantissa, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    format!(
        "{mantissa}e{}{:02}",
        if exp < 0 { '-' } else { '+' },
        exp.unsigned_abs()
    )
}

/// A value as it reads in a table cell. A float gets up to six decimals with trailing zeros
/// trimmed (one kept), and an exponent when the fixed form would hide it (non-zero and below
/// 1e-6) or run past 12 characters above 1e6; pandas decides those per column, this per cell.
pub fn scalar_text(v: &Scalar) -> String {
    match v {
        Scalar::Float64(f) if f.is_finite() => {
            let a = f.abs();
            if a != 0.0 && a < 1e-6 {
                return exponent(*f, Some(6));
            }
            let fixed = if f.fract() == 0.0 {
                format!("{f:.1}")
            } else {
                let short = format!("{f:.6}");
                let trimmed = short.trim_end_matches('0');
                if trimmed.ends_with('.') {
                    format!("{trimmed}0")
                } else {
                    trimmed.to_owned()
                }
            };
            if a > 1e6 && fixed.len() > 12 {
                exponent(*f, Some(6))
            } else {
                fixed
            }
        }
        other => other.to_string(),
    }
}

/// A float as Python's `repr` prints it: the shortest text that reads back as the same
/// number, with an exponent below 1e-4 and from 1e16.
pub fn float_repr(f: f64) -> String {
    if !f.is_finite() {
        return if f.is_nan() {
            "nan".to_owned()
        } else if f > 0.0 {
            "inf".to_owned()
        } else {
            "-inf".to_owned()
        };
    }
    let a = f.abs();
    if a != 0.0 && !(1e-4..1e16).contains(&a) {
        return exponent(f, None);
    }
    let s = format!("{f}");
    if s.contains('.') { s } else { format!("{s}.0") }
}

fn labels(index: &Index) -> Vec<String> {
    index.labels().iter().map(ToString::to_string).collect()
}

/// The row labels: always the flat `index`, and for a MultiIndex also each level's labels
/// and names, which the page draws as one column per level.
fn rows(json: &mut Value, index: &Index, levels: Option<&MultiIndex>) {
    json["index"] = json!(labels(index));
    json["index_name"] = json!(index.name().map(ToString::to_string));
    if let Some(mi) = levels.filter(|mi| mi.nlevels() > 1) {
        let values: Vec<Vec<String>> = (0..mi.nlevels())
            .map(|l| {
                mi.get_level_values(l)
                    .map(|ix| labels(&ix))
                    .unwrap_or_default()
            })
            .collect();
        if values.iter().all(|v| v.len() == index.len()) {
            json["index_levels"] = json!(values);
            json["index_names"] = json!(
                mi.names()
                    .iter()
                    .map(|n| n.as_ref().map(ToString::to_string))
                    .collect::<Vec<_>>()
            );
        }
    }
}

pub fn frame(df: &DataFrame) -> Value {
    let n = df.len();
    let names: Vec<String> = df.column_names().into_iter().cloned().collect();
    let mut dtypes = Vec::with_capacity(names.len());
    let mut cells: Vec<Vec<Value>> = vec![Vec::with_capacity(names.len()); n];
    // By position, so two columns that share a name each show their own values.
    for i in 0..names.len() {
        let column = df.column_at(i);
        dtypes.push(column.map_or_else(String::new, |c| c.dtype().to_string()));
        for (r, row) in cells.iter_mut().enumerate() {
            row.push(
                column
                    .and_then(|c| c.values().get(r))
                    .map_or(Value::Null, cell),
            );
        }
    }
    let mut out = json!({
        "kind": "frame",
        "columns": names,
        "dtypes": dtypes,
        "cells": cells,
        "shape": [n, df.column_names().len()],
    });
    rows(&mut out, df.index(), df.row_multiindex());
    out
}

pub fn series(s: &Series) -> Value {
    let values: Vec<Value> = s.values().iter().map(cell).collect();
    // The library keeps an empty name where pandas has None.
    let name = s.name().to_string();
    let mut out = json!({
        "kind": "series",
        "name": if name.is_empty() { Value::Null } else { Value::String(name) },
        "dtype": s.column().dtype().to_string(),
        "values": values,
        "shape": [s.len()],
    });
    rows(&mut out, s.index(), s.index().row_multiindex());
    out
}

/// A scalar result, printed as Python prints it (`9.25`, `0.3333333333333333`, `5e-08`, `nan`).
pub fn scalar(v: &Scalar) -> Value {
    let text = match v {
        Scalar::Float64(f) => float_repr(*f),
        Scalar::Null(NullKind::NaN) => "nan".to_owned(),
        other => scalar_text(other),
    };
    json!({ "kind": "scalar", "value": cell_as(v, text) })
}
