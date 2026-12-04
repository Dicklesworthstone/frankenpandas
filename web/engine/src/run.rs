//! The playground: a pandas-style method chain, already split into calls by the
//! page (web/src/figures/play.ts), run one call at a time on the FrankenPandas
//! Rust API. Each step is `{ "m": method, "a": [positional], "k": {keyword} }`.
//!
//! The page reads the Python-looking line; this file is where every call meets
//! the real crates. A method that is not wired here is refused by name.

use crate::{fail, table};
use frankenpandas::prelude::*;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

const MAX_ROWS: usize = 5_000;
const MAX_STEPS: usize = 16;

enum State {
    Frame(DataFrame),
    Series(Series),
    GroupBy(DataFrame, Vec<String>),
    SeriesGroupBy(DataFrame, Vec<String>, String),
    Rolling(Series, usize),
    FrameRolling(DataFrame, usize),
    Str(Series),
    Plot(DataFrame),
    Scalar(Scalar),
    Svg(String),
}

impl State {
    fn noun(&self) -> &'static str {
        match self {
            Self::Frame(_) => "DataFrame",
            Self::Series(_) => "Series",
            Self::GroupBy(..) => "DataFrameGroupBy",
            Self::SeriesGroupBy(..) => "SeriesGroupBy",
            Self::Rolling(..) => "Rolling",
            Self::FrameRolling(..) => "Rolling",
            Self::Str(_) => "StringMethods",
            Self::Plot(_) => "PlotAccessor",
            Self::Scalar(_) => "scalar",
            Self::Svg(_) => "figure",
        }
    }
}

struct Call<'a> {
    m: &'a str,
    a: &'a [Value],
    k: Map<String, Value>,
}

impl Call<'_> {
    /// Argument `pos`, or the keyword `name`.
    fn arg(&self, pos: usize, name: &str) -> Option<&Value> {
        self.k.get(name).or_else(|| self.a.get(pos))
    }
    fn str(&self, pos: usize, name: &str) -> Result<String, String> {
        match self.arg(pos, name) {
            Some(Value::String(s)) => Ok(s.clone()),
            Some(Value::Array(v)) if v.len() == 1 && v[0].is_string() => Ok(v[0].as_str().unwrap_or("").to_owned()),
            Some(other) => Err(format!("{}(): `{name}` should be a string, not {other}", self.m)),
            None => Err(format!("{}() is missing `{name}`", self.m)),
        }
    }
    fn strs(&self, pos: usize, name: &str) -> Result<Vec<String>, String> {
        match self.arg(pos, name) {
            Some(Value::String(s)) => Ok(vec![s.clone()]),
            Some(Value::Array(v)) => v
                .iter()
                .map(|x| x.as_str().map(str::to_owned).ok_or_else(|| format!("{}(): `{name}` should list column names", self.m)))
                .collect(),
            Some(other) => Err(format!("{}(): `{name}` should be a column name or a list of them, not {other}", self.m)),
            None => Err(format!("{}() is missing `{name}`", self.m)),
        }
    }
    fn int(&self, pos: usize, name: &str, default: Option<i64>) -> Result<i64, String> {
        match self.arg(pos, name) {
            Some(Value::Number(n)) => n.as_i64().ok_or_else(|| format!("{}(): `{name}` should be a whole number", self.m)),
            Some(other) => Err(format!("{}(): `{name}` should be a number, not {other}", self.m)),
            None => default.ok_or_else(|| format!("{}() is missing `{name}`", self.m)),
        }
    }
    fn flag(&self, pos: usize, name: &str, default: bool) -> Result<bool, String> {
        match self.arg(pos, name) {
            Some(Value::Bool(b)) => Ok(*b),
            Some(other) => Err(format!("{}(): `{name}` should be True or False, not {other}", self.m)),
            None => Ok(default),
        }
    }
    fn scalar(&self, pos: usize, name: &str) -> Result<Scalar, String> {
        match self.arg(pos, name) {
            Some(v) => to_scalar(v).ok_or_else(|| format!("{}(): `{name}` should be a number, string or bool", self.m)),
            None => Err(format!("{}() is missing `{name}`", self.m)),
        }
    }
    fn only(&self, allowed: &[&str]) -> Result<(), String> {
        for key in self.k.keys() {
            if !allowed.contains(&key.as_str()) {
                return Err(format!(
                    "{}(): this page wires {}; the `{key}` keyword is not wired here",
                    self.m,
                    if allowed.is_empty() { "no keywords".to_owned() } else { allowed.iter().map(|a| format!("`{a}`")).collect::<Vec<_>>().join(", ") }
                ));
            }
        }
        Ok(())
    }
}

fn to_scalar(v: &Value) -> Option<Scalar> {
    match v {
        Value::Bool(b) => Some(Scalar::Bool(*b)),
        Value::Number(n) => Some(n.as_i64().map_or_else(|| Scalar::Float64(n.as_f64().unwrap_or(f64::NAN)), Scalar::Int64)),
        Value::String(s) => Some(Scalar::Utf8(s.clone())),
        Value::Null => Some(Scalar::Null(NullKind::NaN)),
        _ => None,
    }
}

fn column_series(df: &DataFrame, name: &str) -> Result<Series, String> {
    let column = df.column(name).ok_or_else(|| {
        let names: Vec<String> = df.column_names().into_iter().map(|n| format!("'{n}'")).collect();
        format!("KeyError: '{name}' (the columns are {})", names.join(", "))
    })?;
    Series::new(name, df.index().clone(), column.clone()).map_err(fail)
}

fn merged(m: MergedDataFrame) -> Result<DataFrame, String> {
    DataFrame::new_with_column_order(m.index, m.columns, m.column_order).map_err(fail)
}

pub fn run(request: &Value) -> Result<Value, String> {
    let tables = request.get("tables").and_then(Value::as_object).ok_or("the request has no tables")?;
    let mut frames = BTreeMap::new();
    for (name, csv) in tables {
        let csv = csv.as_str().ok_or("a table should be CSV text")?;
        let df = read_csv_str(csv).map_err(|e| format!("{name}: {e}"))?;
        if df.len() > MAX_ROWS {
            return Err(format!("{name} has {} rows; this page runs up to {MAX_ROWS}", df.len()));
        }
        frames.insert(name.clone(), df);
    }
    let start = request.get("start").and_then(Value::as_str).unwrap_or("df");
    let mut state = State::Frame(frames.get(start).cloned().ok_or_else(|| format!("NameError: name '{start}' is not defined"))?);
    let steps = request.get("steps").and_then(Value::as_array).cloned().unwrap_or_default();
    if steps.len() > MAX_STEPS {
        return Err(format!("this page runs up to {MAX_STEPS} calls in one line"));
    }
    let mut trace = Vec::new();
    for step in &steps {
        let call = Call {
            m: step.get("m").and_then(Value::as_str).unwrap_or(""),
            a: step.get("a").and_then(Value::as_array).map_or(&[], Vec::as_slice),
            k: step.get("k").and_then(Value::as_object).cloned().unwrap_or_default(),
        };
        let before = state.noun();
        state = apply(state, &call, &frames)?;
        trace.push(json!({ "m": call.m, "from": before, "to": state.noun() }));
    }
    let mut out = match &state {
        State::Frame(df) => table::frame(df),
        State::Series(s) => table::series(s),
        State::Scalar(v) => table::scalar(v),
        State::Svg(svg) => json!({ "kind": "svg", "svg": svg }),
        other => return Err(format!("the line ends on a {}; finish it with a method such as .sum() or .mean()", other.noun())),
    };
    out["trace"] = Value::Array(trace);
    Ok(out)
}

fn apply(state: State, c: &Call, frames: &BTreeMap<String, DataFrame>) -> Result<State, String> {
    match state {
        State::Frame(df) => frame_call(df, c, frames),
        State::Series(s) => series_call(s, c),
        State::GroupBy(df, by) => groupby_call(&df, &by, c),
        State::SeriesGroupBy(df, by, col) => {
            let sub = {
                let mut cols: Vec<&str> = by.iter().map(String::as_str).collect();
                cols.push(&col);
                df.select_columns(&cols).map_err(fail)?
            };
            // df.groupby(k)["col"].sum() is a Series in pandas, so the one column comes back out as one.
            match groupby_call(&sub, &by, c)? {
                State::Frame(f) if c.m != "agg" && c.m != "aggregate" && f.column(&col).is_some() => Ok(State::Series(column_series(&f, &col)?)),
                other => Ok(other),
            }
        }
        State::Rolling(s, w) => {
            c.only(&[])?;
            let r = s.rolling(w, None);
            let out = match c.m {
                "mean" => r.mean(),
                "sum" => r.sum(),
                "min" => r.min(),
                "max" => r.max(),
                "std" => r.std(),
                "var" => r.var(),
                "median" => r.median(),
                "count" => r.count(),
                other => return Err(format!("Rolling.{other} is not wired into this page; try mean, sum, min, max, std, var, median or count")),
            };
            Ok(State::Series(out.map_err(fail)?))
        }
        State::FrameRolling(df, w) => {
            c.only(&[])?;
            let r = df.rolling(w, None);
            let out = match c.m {
                "mean" => r.mean(),
                "sum" => r.sum(),
                "min" => r.min(),
                "max" => r.max(),
                "std" => r.std(),
                "var" => r.var(),
                "count" => r.count(),
                other => return Err(format!("Rolling.{other} is not wired into this page; try mean, sum, min, max, std, var or count")),
            };
            Ok(State::Frame(out.map_err(fail)?))
        }
        State::Str(s) => {
            c.only(&[])?;
            let acc = s.str();
            let out = match c.m {
                "upper" => acc.upper(),
                "lower" => acc.lower(),
                "title" => acc.title(),
                "capitalize" => acc.capitalize(),
                "len" => acc.len(),
                "strip" => acc.strip(),
                "contains" => acc.contains(&c.str(0, "pat")?),
                "startswith" => acc.startswith(&c.str(0, "pat")?),
                "endswith" => acc.endswith(&c.str(0, "pat")?),
                other => return Err(format!("str.{other} is not wired into this page; FrankenPandas has 50+ string methods, this demo wires upper, lower, title, capitalize, len, strip, contains, startswith and endswith")),
            };
            Ok(State::Series(out.map_err(fail)?))
        }
        State::Plot(df) => {
            c.only(&[])?;
            let svg = match c.m {
                "line" | "__call__" => df.line_to_svg(),
                "bar" => df.bar_to_svg(),
                "barh" => df.barh_to_svg(),
                "area" => df.area_to_svg(),
                "hist" => df.hist_to_svg(),
                "box" => df.boxplot_to_svg(),
                "kde" | "density" => df.kde_to_svg(),
                "pie" => df.pie_to_svg(),
                other => return Err(format!("plot.{other} is not wired into this page; try line, bar, barh, area, hist, box or kde")),
            };
            Ok(State::Svg(svg.map_err(fail)?))
        }
        State::Scalar(_) | State::Svg(_) => Err(format!("a {} has no method `{}` here", state_noun_static(&state), c.m)),
    }
}

fn state_noun_static(s: &State) -> &'static str {
    s.noun()
}

fn frame_call(df: DataFrame, c: &Call, frames: &BTreeMap<String, DataFrame>) -> Result<State, String> {
    let frame = |r: Result<DataFrame, FrameError>| r.map(State::Frame).map_err(fail);
    match c.m {
        "__getitem__" => match c.a.first() {
            Some(Value::String(name)) => Ok(State::Series(column_series(&df, name)?)),
            Some(Value::Array(_)) => {
                let names = c.strs(0, "key")?;
                let refs: Vec<&str> = names.iter().map(String::as_str).collect();
                for n in &refs {
                    column_series(&df, n)?;
                }
                frame(df.select_columns(&refs))
            }
            _ => Err("df[...] takes a column name or a list of names here".to_owned()),
        },
        "query" => {
            c.only(&["expr"])?;
            df.query(&c.str(0, "expr")?).map(State::Frame).map_err(fail)
        }
        "eval" => {
            c.only(&["expr"])?;
            df.eval(&c.str(0, "expr")?).map(State::Series).map_err(fail)
        }
        "head" | "tail" => {
            c.only(&["n"])?;
            let n = c.int(0, "n", Some(5))?;
            frame(if c.m == "head" { df.head(n) } else { df.tail(n) })
        }
        "sort_values" => {
            c.only(&["by", "ascending"])?;
            let by = c.str(0, "by")?;
            column_series(&df, &by)?;
            frame(df.sort_values(&by, c.flag(1, "ascending", true)?))
        }
        "sort_index" => {
            c.only(&["ascending"])?;
            frame(df.sort_index(c.flag(0, "ascending", true)?))
        }
        "describe" => {
            c.only(&[])?;
            frame(df.describe())
        }
        "dropna" => {
            c.only(&[])?;
            frame(df.dropna())
        }
        "fillna" => {
            c.only(&["value"])?;
            frame(df.fillna(&c.scalar(0, "value")?))
        }
        "isna" | "isnull" => {
            c.only(&[])?;
            frame(df.isna())
        }
        "nlargest" | "nsmallest" => {
            c.only(&["n", "columns"])?;
            let n = usize::try_from(c.int(0, "n", None)?).map_err(|_| "n should not be negative".to_owned())?;
            let col = c.str(1, "columns")?;
            column_series(&df, &col)?;
            frame(if c.m == "nlargest" { df.nlargest(n, &col) } else { df.nsmallest(n, &col) })
        }
        "groupby" => {
            c.only(&["by"])?;
            let by = c.strs(0, "by")?;
            for k in &by {
                column_series(&df, k)?;
            }
            Ok(State::GroupBy(df, by))
        }
        "pivot_table" => {
            c.only(&["values", "index", "columns", "aggfunc"])?;
            let agg = c.arg(3, "aggfunc").and_then(Value::as_str).unwrap_or("mean").to_owned();
            frame(df.pivot_table(&c.str(0, "values")?, &c.str(1, "index")?, &c.str(2, "columns")?, &agg))
        }
        "melt" => {
            c.only(&["id_vars", "value_vars", "var_name", "value_name"])?;
            let ids = c.strs(0, "id_vars")?;
            let vals = c.strs(1, "value_vars")?;
            let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
            let vals: Vec<&str> = vals.iter().map(String::as_str).collect();
            let var = c.k.get("var_name").and_then(Value::as_str);
            let value = c.k.get("value_name").and_then(Value::as_str);
            frame(df.melt(&ids, &vals, var, value))
        }
        "merge" => {
            c.only(&["right", "on", "how"])?;
            let right_name = match c.arg(0, "right") {
                Some(Value::Object(o)) => o.get("$name").and_then(Value::as_str).unwrap_or("").to_owned(),
                _ => return Err("merge(): pass another frame by name, for example merge(regions, on=\"region\")".to_owned()),
            };
            let right = frames.get(&right_name).ok_or_else(|| format!("NameError: name '{right_name}' is not defined"))?;
            let on = c.strs(1, "on")?;
            let on: Vec<&str> = on.iter().map(String::as_str).collect();
            let how = match c.arg(2, "how").and_then(Value::as_str).unwrap_or("inner") {
                "inner" => JoinType::Inner,
                "left" => JoinType::Left,
                "right" => JoinType::Right,
                "outer" => JoinType::Outer,
                "cross" => JoinType::Cross,
                other => return Err(format!("merge(): how='{other}' is not one of inner, left, right, outer, cross")),
            };
            let m = frankenpandas::merge_dataframes_on(&df, right, &on, how).map_err(fail)?;
            merged(m).map(State::Frame)
        }
        "set_index" => {
            c.only(&["keys", "drop"])?;
            let key = c.str(0, "keys")?;
            column_series(&df, &key)?;
            frame(df.set_index(&key, c.flag(1, "drop", true)?))
        }
        "reset_index" => {
            c.only(&["drop"])?;
            frame(df.reset_index(c.flag(0, "drop", false)?))
        }
        "cumsum" => {
            c.only(&[])?;
            frame(df.cumsum())
        }
        "corr" => {
            c.only(&[])?;
            frame(df.corr())
        }
        "T" | "transpose" => {
            c.only(&[])?;
            frame(df.transpose())
        }
        "rolling" => {
            c.only(&["window"])?;
            let w = usize::try_from(c.int(0, "window", None)?).map_err(|_| "window should be positive".to_owned())?;
            Ok(State::FrameRolling(df, w))
        }
        "value_counts" => {
            c.only(&["subset"])?;
            match c.arg(0, "subset") {
                Some(_) => {
                    let subset = c.strs(0, "subset")?;
                    let refs: Vec<&str> = subset.iter().map(String::as_str).collect();
                    df.value_counts_subset(&refs).map(State::Series).map_err(fail)
                }
                None => df.value_counts().map(State::Series).map_err(fail),
            }
        }
        "dtypes" => df.dtypes().map(State::Series).map_err(fail),
        "plot" => Ok(State::Plot(df)),
        "sum" | "mean" | "min" | "max" | "median" | "std" | "var" | "count" | "nunique" => {
            c.only(&[])?;
            let out = match c.m {
                "sum" => df.sum(),
                "mean" => df.mean(),
                "min" => df.min(),
                "max" => df.max(),
                "median" => df.median(),
                "std" => df.std(),
                "var" => df.var(),
                "nunique" => df.nunique(),
                _ => df.count(),
            };
            out.map(State::Series).map_err(fail)
        }
        name => match df.column(name) {
            Some(_) if c.a.is_empty() && c.k.is_empty() => Ok(State::Series(column_series(&df, name)?)),
            _ => Err(format!(
                "DataFrame.{name} is not wired into this page. FrankenPandas has 960+ DataFrame methods; this demo wires query, eval, head, tail, sort_values, describe, groupby, pivot_table, melt, merge, rolling, value_counts, nlargest, fillna, dropna, cumsum, corr, plot and the reductions"
            )),
        },
    }
}

fn series_call(s: Series, c: &Call) -> Result<State, String> {
    let series = |r: Result<Series, FrameError>| r.map(State::Series).map_err(fail);
    let reduce = |r: Result<Scalar, FrameError>| r.map(State::Scalar).map_err(fail);
    match c.m {
        "sum" => reduce(s.sum()),
        "mean" => reduce(s.mean()),
        "min" => reduce(s.min()),
        "max" => reduce(s.max()),
        "median" => reduce(s.median()),
        "std" => reduce(s.std()),
        "var" => reduce(s.var()),
        "count" => Ok(State::Scalar(Scalar::Int64(i64::try_from(s.count()).unwrap_or(i64::MAX)))),
        "nunique" => Ok(State::Scalar(Scalar::Int64(i64::try_from(s.nunique()).unwrap_or(i64::MAX)))),
        "value_counts" => {
            c.only(&["normalize", "dropna"])?;
            series(s.value_counts_with_options(c.flag(0, "normalize", false)?, true, false, c.flag(1, "dropna", true)?))
        }
        "cumsum" => series(s.cumsum()),
        "describe" => series(s.describe()),
        "isna" | "isnull" => series(s.isna()),
        "dropna" => series(s.dropna()),
        "fillna" => series(s.fillna(&c.scalar(0, "value")?)),
        "head" | "tail" => {
            let n = c.int(0, "n", Some(5))?;
            series(if c.m == "head" { s.head(n) } else { s.tail(n) })
        }
        "sort_values" => {
            c.only(&["ascending"])?;
            series(s.sort_values(c.flag(0, "ascending", true)?))
        }
        "nlargest" | "nsmallest" => {
            let n = usize::try_from(c.int(0, "n", Some(5))?).map_err(|_| "n should not be negative".to_owned())?;
            series(if c.m == "nlargest" { s.nlargest(n) } else { s.nsmallest(n) })
        }
        "between" => {
            c.only(&["left", "right", "inclusive"])?;
            let inclusive = c.arg(2, "inclusive").and_then(Value::as_str).unwrap_or("both").to_owned();
            series(s.between(&c.scalar(0, "left")?, &c.scalar(1, "right")?, &inclusive))
        }
        "rolling" => {
            c.only(&["window"])?;
            let w = usize::try_from(c.int(0, "window", None)?).map_err(|_| "window should be positive".to_owned())?;
            Ok(State::Rolling(s, w))
        }
        "str" => Ok(State::Str(s)),
        "plot" => {
            let df = s.to_frame(None).map_err(fail)?;
            Ok(State::Plot(df))
        }
        "to_frame" => s.to_frame(None).map(State::Frame).map_err(fail),
        other => Err(format!(
            "Series.{other} is not wired into this page. FrankenPandas has 800+ Series methods; this demo wires the reductions, value_counts, cumsum, describe, isna, fillna, dropna, head, tail, sort_values, nlargest, between, rolling, str and plot"
        )),
    }
}

fn groupby_call(df: &DataFrame, by: &[String], c: &Call) -> Result<State, String> {
    let keys: Vec<&str> = by.iter().map(String::as_str).collect();
    if c.m == "__getitem__" {
        let col = c.str(0, "key")?;
        column_series(df, &col)?;
        return Ok(State::SeriesGroupBy(df.clone(), by.to_vec(), col));
    }
    let gb = df.groupby(&keys).map_err(fail)?;
    let out = match c.m {
        "sum" => gb.sum(),
        "mean" => gb.mean(),
        "count" => gb.count(),
        "min" => gb.min(),
        "max" => gb.max(),
        "median" => gb.median(),
        "std" => gb.std(),
        "var" => gb.var(),
        "first" => gb.first(),
        "last" => gb.last(),
        "nunique" => gb.nunique(),
        "prod" => gb.prod(),
        "size" => return gb.size().map(State::Series).map_err(fail),
        "agg" | "aggregate" => {
            // Named aggregation (out=("col", "func")), a dict ({"col": "func"}) or one function name.
            let mut specs: Vec<(String, String, String)> = Vec::new();
            for (out, v) in &c.k {
                match v.as_array().map(Vec::as_slice) {
                    Some([Value::String(col), Value::String(func)]) => specs.push((out.clone(), col.clone(), func.clone())),
                    _ => return Err(format!("agg(): `{out}=` should be a (column, function) pair")),
                }
            }
            match c.a.first() {
                Some(Value::Object(dict)) if !dict.contains_key("$name") => {
                    for (col, func) in dict {
                        let func = func.as_str().ok_or("agg(): each dict value should be a function name such as \"sum\"")?;
                        specs.push((col.clone(), col.clone(), func.to_owned()));
                    }
                }
                Some(Value::String(func)) => {
                    let named: Vec<String> = df.column_names().into_iter().filter(|n| !by.contains(n)).cloned().collect();
                    for col in named {
                        specs.push((col.clone(), col, func.clone()));
                    }
                }
                Some(other) => return Err(format!("agg() takes a dict, a function name, or name=(column, function) pairs here, not {other}")),
                None => {}
            }
            if specs.is_empty() {
                return Err("agg() needs at least one aggregation".to_owned());
            }
            let refs: Vec<(&str, &str, &str)> = specs.iter().map(|(a, b, f)| (a.as_str(), b.as_str(), f.as_str())).collect();
            gb.agg_named(&refs)
        }
        other => {
            return Err(format!(
                "GroupBy.{other} is not wired into this page; try sum, mean, count, min, max, median, std, var, first, last, nunique, prod, size or agg"
            ));
        }
    };
    out.map(State::Frame).map_err(fail)
}
