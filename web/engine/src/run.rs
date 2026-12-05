//! The playground: a pandas-style method chain, already split into calls by the
//! page (web/src/figures/_parse.ts), run one call at a time on the FrankenPandas
//! Rust API. Each step is `{ "m": name, "call": bool, "a": [positional], "k": {keyword} }`,
//! where `call` is false for an attribute such as `df.T`.
//!
//! Each method lists the pandas parameters this page passes on: by position, in
//! pandas' order, and by keyword. Any other argument is refused by name, as is a
//! method that is not wired, so the page never answers a different call from the
//! one that was typed.

use std::{cell::Cell, collections::BTreeMap};

use frankenpandas::prelude::*;
use serde_json::{Map, Value, json};

use crate::{fail, table};

/// The most rows an input table, or the result of any one call, may have.
const MAX_ROWS: usize = 5_000;
/// The most cells (rows × columns) the result of any one call may have.
const MAX_CELLS: usize = 200_000;
/// The most columns an answer may have: the page draws every one.
const MAX_COLS: usize = 1_000;
/// The same limits for a reader's own file (`"large": true`), which the page runs in a worker.
/// Its answer still goes back in part, at most `MAX_ROWS` rows and `MAX_CELLS` cells.
const LARGE_ROWS: usize = 2_000_000;
const LARGE_CELLS: usize = 30_000_000;
const MAX_STEPS: usize = 16;
/// The position of a keyword-only parameter: it has none.
const KEYWORD: usize = usize::MAX;

thread_local! {
    /// This request's limits on rows and cells: one request runs per process.
    static LIMITS: Cell<(usize, usize)> = const { Cell::new((MAX_ROWS, MAX_CELLS)) };
}
fn max_rows() -> usize {
    LIMITS.with(|l| l.get().0)
}
fn max_cells() -> usize {
    LIMITS.with(|l| l.get().1)
}

const FRAME_WIRED: &str = "[] selection, query, eval, head, tail, sort_values, sort_index, describe, isna, dropna, fillna, nlargest, nsmallest, groupby, pivot_table, melt, merge, set_index, reset_index, cumsum, corr, rolling, value_counts, T, dtypes, plot and the reductions sum, mean, min, max, median, std, var, prod, count and nunique";
const SERIES_WIRED: &str = "sum, mean, min, max, median, prod, std, var, count, nunique, value_counts, cumsum, describe, isna, dropna, fillna, head, tail, sort_values, nlargest, nsmallest, between, rolling, to_frame, str and plot";
const GROUP_WIRED: &str =
    "sum, mean, count, size, min, max, median, std, var, first, last, nunique, prod or agg";

enum State {
    Frame(DataFrame),
    Series(Series),
    GroupBy(DataFrame, Vec<String>),
    SeriesGroupBy(DataFrame, Vec<String>, String),
    /// The series, its window and `min_periods`.
    Rolling(Series, usize, Option<usize>),
    FrameRolling(DataFrame, usize, Option<usize>),
    Str(Series),
    /// The frame to plot, and whether it came from a Series.
    Plot(DataFrame, bool),
    Scalar(Scalar),
    Svg(String),
}

impl State {
    const fn noun(&self) -> &'static str {
        match self {
            Self::Frame(_) => "DataFrame",
            Self::Series(_) => "Series",
            Self::GroupBy(..) => "DataFrameGroupBy",
            Self::SeriesGroupBy(..) => "SeriesGroupBy",
            Self::Rolling(..) | Self::FrameRolling(..) => "Rolling",
            Self::Str(_) => "StringMethods",
            Self::Plot(..) => "PlotAccessor",
            Self::Scalar(_) => "scalar",
            Self::Svg(_) => "figure",
        }
    }

    /// Refuses a result larger than the page runs, before the next call builds on it.
    fn check_size(&self, c: &Call) -> Result<(), String> {
        let (rows, cols) = match self {
            Self::Frame(df) => (df.len(), df.column_names().len()),
            Self::Series(s) => (s.len(), 1),
            _ => return Ok(()),
        };
        let (most, cells) = (max_rows(), max_cells());
        if rows > most || rows.saturating_mul(cols) > cells {
            return Err(format!(
                "{} returned {rows} rows × {cols} columns; this page runs up to {most} rows and {cells} cells",
                c.shown()
            ));
        }
        Ok(())
    }
}

struct Call<'a> {
    m: &'a str,
    /// Whether the line calls it, `df.head()`, or only names it, `df.T`.
    called: bool,
    a: &'a [Value],
    k: Map<String, Value>,
}

/// `` `a`, `b` `` for messages.
fn list(names: &[&str]) -> String {
    names
        .iter()
        .map(|n| format!("`{n}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A value from the page the way Python prints it, for messages.
fn py(v: &Value) -> String {
    match v {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'")),
        Value::Array(items) => format!("[{}]", items.iter().map(py).collect::<Vec<_>>().join(", ")),
        Value::Object(o) => match (
            o.get("$name").and_then(Value::as_str),
            o.get("$float").and_then(Value::as_f64),
        ) {
            (Some(name), _) => name.to_owned(),
            (None, Some(f)) => table::float_repr(f),
            (None, None) => format!(
                "{{{}}}",
                o.iter()
                    .map(|(k, v)| format!("'{k}': {}", py(v)))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        },
    }
}

/// A number from the page: a JSON number, or `{ "$float": n }` for a float such as `2.0`,
/// which JSON alone would carry as the int 2.
fn number(v: &Value) -> Option<Scalar> {
    match v {
        Value::Number(n) => Some(n.as_i64().map_or_else(
            || Scalar::Float64(n.as_f64().unwrap_or(f64::NAN)),
            Scalar::Int64,
        )),
        Value::Object(o) => o.get("$float").and_then(Value::as_f64).map(Scalar::Float64),
        _ => None,
    }
}

fn to_scalar(v: &Value) -> Option<Scalar> {
    match v {
        Value::Bool(b) => Some(Scalar::Bool(*b)),
        Value::String(s) => Some(Scalar::Utf8(s.clone())),
        Value::Null => Some(Scalar::Null(NullKind::NaN)),
        other => number(other),
    }
}

impl Call<'_> {
    /// How the call reads in a message.
    fn shown(&self) -> String {
        match self.m {
            "__getitem__" => "[...]".to_owned(),
            "__call__" => "plot()".to_owned(),
            m if self.called => format!(".{m}()"),
            m => format!(".{m}"),
        }
    }

    /// Checks the call against the parameters this page passes on. `pos` lists pandas'
    /// positional parameters in pandas' order, up to the last one wired; `kw` lists the
    /// others it accepts by keyword.
    fn sig(&self, pos: &[&str], kw: &[&str]) -> Result<(), String> {
        if !self.called {
            return Err(format!("`.{0}` is a method; call it, as in .{0}()", self.m));
        }
        if self.a.len() > pos.len() {
            return Err(match pos {
                [] => format!("{}() takes no positional arguments on this page", self.m),
                _ => format!(
                    "{}() takes at most {} positional argument{} on this page ({}); this line gives {}",
                    self.m,
                    pos.len(),
                    if pos.len() == 1 { "" } else { "s" },
                    list(pos),
                    self.a.len()
                ),
            });
        }
        for key in self.k.keys() {
            match pos.iter().position(|p| p == key) {
                Some(i) if i < self.a.len() => {
                    return Err(format!(
                        "TypeError: {}() got multiple values for argument '{key}'",
                        self.m
                    ));
                }
                Some(_) => {}
                None if kw.contains(&key.as_str()) => {}
                None => {
                    let wired: Vec<&str> = pos.iter().chain(kw).copied().collect();
                    return Err(format!(
                        "{}(): this page wires {}; the `{key}` keyword is not wired here",
                        self.m,
                        if wired.is_empty() {
                            "no arguments".to_owned()
                        } else {
                            list(&wired)
                        }
                    ));
                }
            }
        }
        Ok(())
    }

    /// An attribute such as `df.T`, which is not callable.
    fn attr(&self, noun: &str) -> Result<(), String> {
        if self.called {
            Err(format!("TypeError: '{noun}' object is not callable"))
        } else {
            Ok(())
        }
    }

    /// Argument `pos`, or the keyword `name`.
    fn arg(&self, pos: usize, name: &str) -> Option<&Value> {
        self.k.get(name).or_else(|| self.a.get(pos))
    }

    fn missing(&self, name: &str) -> String {
        format!("TypeError: {}() is missing the argument `{name}`", self.m)
    }

    fn str(&self, pos: usize, name: &str) -> Result<String, String> {
        match self.arg(pos, name) {
            Some(Value::String(s)) => Ok(s.clone()),
            Some(other) => Err(format!(
                "{}(): `{name}` should be a string, not {}",
                self.m,
                py(other)
            )),
            None => Err(self.missing(name)),
        }
    }

    fn opt_str(&self, pos: usize, name: &str, default: &str) -> Result<String, String> {
        if self.arg(pos, name).is_none() {
            Ok(default.to_owned())
        } else {
            self.str(pos, name)
        }
    }

    /// A string, or None.
    fn opt_name(&self, pos: usize, name: &str) -> Result<Option<String>, String> {
        match self.arg(pos, name) {
            None | Some(Value::Null) => Ok(None),
            Some(_) => self.str(pos, name).map(Some),
        }
    }

    /// One column name, written alone or as a one-item list.
    fn column(&self, pos: usize, name: &str) -> Result<String, String> {
        match self.arg(pos, name) {
            Some(Value::Array(v)) => match v.as_slice() {
                [Value::String(s)] => Ok(s.clone()),
                _ => Err(format!(
                    "{}(): this page takes one column for `{name}`",
                    self.m
                )),
            },
            _ => self.str(pos, name),
        }
    }

    fn strs(&self, pos: usize, name: &str) -> Result<Vec<String>, String> {
        match self.arg(pos, name) {
            Some(Value::String(s)) => Ok(vec![s.clone()]),
            Some(Value::Array(v)) => v
                .iter()
                .map(|x| {
                    x.as_str().map(str::to_owned).ok_or_else(|| {
                        format!(
                            "{}(): `{name}` should list column names, not {}",
                            self.m,
                            py(x)
                        )
                    })
                })
                .collect(),
            Some(other) => Err(format!(
                "{}(): `{name}` should be a column name or a list of them, not {}",
                self.m,
                py(other)
            )),
            None => Err(self.missing(name)),
        }
    }

    fn opt_strs(&self, pos: usize, name: &str) -> Result<Option<Vec<String>>, String> {
        match self.arg(pos, name) {
            None | Some(Value::Null) => Ok(None),
            Some(_) => self.strs(pos, name).map(Some),
        }
    }

    fn int(&self, pos: usize, name: &str, default: Option<i64>) -> Result<i64, String> {
        match self.arg(pos, name) {
            Some(Value::Number(n)) => n
                .as_i64()
                .ok_or_else(|| format!("{}(): `{name}` should be an int, not {n}", self.m)),
            Some(other) => Err(format!(
                "{}(): `{name}` should be an int, not {}",
                self.m,
                py(other)
            )),
            None => default.ok_or_else(|| self.missing(name)),
        }
    }

    /// A count: an int, 0 or more, small enough to run here.
    fn count(&self, pos: usize, name: &str, default: Option<i64>) -> Result<usize, String> {
        let n = self.int(pos, name, default)?;
        if n < 0 {
            return Err(format!(
                "{}(): `{name}` should be 0 or more, not {n}",
                self.m
            ));
        }
        usize::try_from(n)
            .ok()
            .filter(|&n| n <= 1 << 30)
            .ok_or_else(|| format!("{}(): `{name}` = {n} is more than this page runs", self.m))
    }

    fn opt_count(&self, pos: usize, name: &str) -> Result<Option<usize>, String> {
        match self.arg(pos, name) {
            None | Some(Value::Null) => Ok(None),
            Some(_) => self.count(pos, name, None).map(Some),
        }
    }

    fn flag(&self, pos: usize, name: &str, default: bool) -> Result<bool, String> {
        match self.arg(pos, name) {
            Some(Value::Bool(b)) => Ok(*b),
            Some(other) => Err(format!(
                "{}(): `{name}` should be True or False, not {}",
                self.m,
                py(other)
            )),
            None => Ok(default),
        }
    }

    /// True, False or None.
    fn opt_flag(&self, pos: usize, name: &str) -> Result<Option<bool>, String> {
        match self.arg(pos, name) {
            None | Some(Value::Null) => Ok(None),
            Some(_) => self.flag(pos, name, false).map(Some),
        }
    }

    fn scalar(&self, pos: usize, name: &str) -> Result<Scalar, String> {
        match self.arg(pos, name) {
            Some(v) => to_scalar(v).ok_or_else(|| {
                format!(
                    "{}(): `{name}` should be a number, string or bool, not {}",
                    self.m,
                    py(v)
                )
            }),
            None => Err(self.missing(name)),
        }
    }

    /// fillna's `value`, which pandas requires.
    fn fill_value(&self) -> Result<Scalar, String> {
        match self.arg(0, "value") {
            None | Some(Value::Null) => {
                Err("ValueError: Must specify a fill 'value' or 'method'.".to_owned())
            }
            Some(_) => self.scalar(0, "value"),
        }
    }
}

fn refs(names: &[String]) -> Vec<&str> {
    names.iter().map(String::as_str).collect()
}

fn missing_column(df: &DataFrame, name: &str) -> String {
    let names: Vec<String> = df
        .column_names()
        .into_iter()
        .map(|n| format!("'{n}'"))
        .collect();
    format!("KeyError: '{name}' (the columns are {})", names.join(", "))
}

fn need_column(df: &DataFrame, name: &str) -> Result<(), String> {
    if df.column(name).is_some() {
        Ok(())
    } else {
        Err(missing_column(df, name))
    }
}

/// `df[name]`, keeping the frame's row index, levels included.
fn column_series(df: &DataFrame, name: &str) -> Result<Series, String> {
    let column = df.column(name).ok_or_else(|| missing_column(df, name))?;
    Series::new(name, df.series_index(), column.clone()).map_err(fail)
}

/// The columns pandas treats as numbers: for plots, ints and floats; with `bool`, the bool
/// columns too, as `numeric_only=True` keeps them.
fn numeric_columns(df: &DataFrame, bool_too: bool) -> Vec<&str> {
    df.column_names()
        .into_iter()
        .filter(|n| {
            df.column(n).is_some_and(|c| match c.dtype() {
                DType::Int64 | DType::Float64 | DType::Int64Nullable | DType::Float64Nullable => {
                    true
                }
                DType::Bool | DType::BoolNullable => bool_too,
                _ => false,
            })
        })
        .map(String::as_str)
        .collect()
}

fn count_scalar(n: usize) -> Scalar {
    Scalar::Int64(i64::try_from(n).unwrap_or(i64::MAX))
}

fn merged(m: MergedDataFrame) -> Result<DataFrame, String> {
    DataFrame::new_with_column_order(m.index, m.columns, m.column_order).map_err(fail)
}

/// The input tables, by name.
fn tables(request: &Value) -> Result<BTreeMap<String, DataFrame>, String> {
    let tables = request
        .get("tables")
        .and_then(Value::as_object)
        .ok_or("the request has no tables")?;
    let mut frames = BTreeMap::new();
    for (name, csv) in tables {
        let csv = csv.as_str().ok_or("a table should be CSV text")?;
        let df = read_csv_str(csv).map_err(|e| format!("{name}: {e}"))?;
        if df.len() > max_rows() {
            return Err(format!(
                "{name} has {} rows; this page runs up to {}",
                df.len(),
                max_rows()
            ));
        }
        frames.insert(name.clone(), df);
    }
    Ok(frames)
}

/// Runs the line. On failure the error object carries `trace`: the calls that ran, then the one
/// that raised, with `to: null`.
pub fn run(request: &Value) -> Result<Value, Value> {
    let error = |e: String, trace: &[Value]| json!({ "error": e, "trace": trace });
    let large = request
        .get("large")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    LIMITS.with(|l| {
        l.set(if large {
            (LARGE_ROWS, LARGE_CELLS)
        } else {
            (MAX_ROWS, MAX_CELLS)
        });
    });
    let frames = tables(request).map_err(|e| error(e, &[]))?;
    let start = request.get("start").and_then(Value::as_str).unwrap_or("df");
    let first = frames
        .get(start)
        .cloned()
        .ok_or_else(|| error(format!("NameError: name '{start}' is not defined"), &[]))?;
    let steps = request
        .get("steps")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    if steps.len() > MAX_STEPS {
        return Err(error(
            format!("this page runs up to {MAX_STEPS} calls in one line"),
            &[],
        ));
    }
    let mut state = State::Frame(first);
    let mut trace = Vec::with_capacity(steps.len());
    for step in steps {
        let call = Call {
            m: step.get("m").and_then(Value::as_str).unwrap_or(""),
            called: step.get("call").and_then(Value::as_bool).unwrap_or(true),
            a: step
                .get("a")
                .and_then(Value::as_array)
                .map_or(&[], Vec::as_slice),
            k: step
                .get("k")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
        };
        let before = state.noun();
        match apply(state, &call, &frames).and_then(|next| next.check_size(&call).map(|()| next)) {
            Ok(next) => {
                trace.push(json!({ "m": call.m, "from": before, "to": next.noun() }));
                state = next;
            }
            Err(e) => {
                trace.push(json!({ "m": call.m, "from": before, "to": null }));
                return Err(error(e, &trace));
            }
        }
    }
    // A long result from a reader's file goes back in part, as pandas prints a long frame: its
    // first rows, as many as fit in MAX_CELLS (at most MAX_ROWS), and its full length. One with
    // more columns than the page draws (say, the transpose of a long file) is refused. The page's
    // own tables never reach either limit: check_size has held every result to MAX_CELLS.
    if let State::Frame(df) = &state {
        let cols = df.column_names().len();
        if cols > MAX_COLS {
            return Err(error(
                format!("the answer has {cols} columns; this page shows up to {MAX_COLS}"),
                &trace,
            ));
        }
    }
    let fits = |cols: usize| (MAX_CELLS / cols.max(1)).min(MAX_ROWS);
    let first = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
    let mut out = match &state {
        State::Frame(df) if df.len() > fits(df.column_names().len()) => {
            let n = fits(df.column_names().len());
            let mut o = table::frame(&df.head(first(n)).map_err(|e| error(fail(e), &trace))?);
            o["rows_total"] = json!(df.len());
            o
        }
        State::Series(s) if s.len() > MAX_ROWS => {
            let mut o = table::series(
                &s.head(first(MAX_ROWS))
                    .map_err(|e| error(fail(e), &trace))?,
            );
            o["rows_total"] = json!(s.len());
            o
        }
        State::Frame(df) => table::frame(df),
        State::Series(s) => table::series(s),
        State::Scalar(v) => table::scalar(v),
        State::Svg(svg) => json!({ "kind": "svg", "svg": svg }),
        other => {
            let next = match other {
                State::Str(_) => "a string method such as .upper()",
                State::Plot(..) => "a kind of plot such as .line() or .bar()",
                _ => "a function such as .sum() or .mean()",
            };
            return Err(error(
                format!("the line ends on a {}; finish it with {next}", other.noun()),
                &trace,
            ));
        }
    };
    out["trace"] = Value::Array(trace);
    Ok(out)
}

fn apply(state: State, c: &Call, frames: &BTreeMap<String, DataFrame>) -> Result<State, String> {
    match state {
        State::Frame(df) => frame_call(df, c, frames),
        State::Series(s) => series_call(s, c),
        State::GroupBy(df, by) => groupby_call(&df, &by, c),
        State::SeriesGroupBy(df, by, col) => series_groupby_call(&df, &by, &col, c),
        State::Rolling(s, window, min_periods) => {
            let ddof = rolling_ddof(c)?;
            let r = s.rolling(window, min_periods);
            let out = match c.m {
                "mean" => r.mean(),
                "sum" => r.sum(),
                "min" => r.min(),
                "max" => r.max(),
                "median" => r.median(),
                "count" => r.count(),
                "std" => r.std_ddof(ddof),
                _ => r.var_ddof(ddof),
            };
            Ok(State::Series(out.map_err(fail)?))
        }
        State::FrameRolling(df, window, min_periods) => {
            let ddof = rolling_ddof(c)?;
            let r = df.rolling(window, min_periods);
            let out = match c.m {
                "mean" => r.mean(),
                "sum" => r.sum(),
                "min" => r.min(),
                "max" => r.max(),
                "median" => r.median(),
                "count" => r.count(),
                "std" => r.std_ddof(ddof),
                _ => r.var_ddof(ddof),
            };
            Ok(State::Frame(out.map_err(fail)?))
        }
        State::Str(s) => {
            let acc = s.str();
            let out = match c.m {
                "upper" | "lower" | "title" | "capitalize" | "len" | "strip" => {
                    c.sig(&[], &[])?;
                    match c.m {
                        "upper" => acc.upper(),
                        "lower" => acc.lower(),
                        "title" => acc.title(),
                        "capitalize" => acc.capitalize(),
                        "len" => acc.len(),
                        _ => acc.strip(),
                    }
                }
                "contains" => {
                    // pandas: contains(pat, case=True, flags=0, na=None, regex=True). `flags` is not wired.
                    c.sig(&["pat", "case"], &["na", "regex"])?;
                    acc.contains_with_options(
                        &c.str(0, "pat")?,
                        c.flag(1, "case", true)?,
                        c.opt_flag(KEYWORD, "na")?,
                        c.flag(KEYWORD, "regex", true)?,
                    )
                }
                "startswith" | "endswith" => {
                    c.sig(&["pat", "na"], &[])?;
                    let (pat, na) = (c.str(0, "pat")?, c.opt_flag(1, "na")?);
                    if c.m == "startswith" {
                        acc.startswith_with_na(&pat, na)
                    } else {
                        acc.endswith_with_na(&pat, na)
                    }
                }
                other => {
                    return Err(format!(
                        "str.{other} is not wired into this page; FrankenPandas has 50+ string methods, this demo wires upper, lower, title, capitalize, len, strip, contains, startswith and endswith"
                    ));
                }
            };
            Ok(State::Series(out.map_err(fail)?))
        }
        State::Plot(df, from_series) => {
            let kind = if c.m == "__call__" {
                // pandas: df.plot(x=None, y=None, kind="line", ...). Only `kind` is wired.
                c.sig(&[], &["kind"])?;
                c.opt_str(KEYWORD, "kind", "line")?
            } else {
                c.sig(&[], &[])?;
                c.m.to_owned()
            };
            plot(&df, from_series, &kind).map(State::Svg)
        }
        done @ (State::Scalar(_) | State::Svg(_)) => Err(format!(
            "the line already has its answer, a {}; this page runs no method on it",
            done.noun()
        )),
    }
}

/// The checks for a Rolling reduction; returns the `ddof` that std and var take.
fn rolling_ddof(c: &Call) -> Result<usize, String> {
    match c.m {
        "std" | "var" => {
            c.sig(&["ddof"], &[])?;
            c.count(0, "ddof", Some(1))
        }
        "mean" | "sum" | "min" | "max" | "median" | "count" => {
            c.sig(&[], &[])?;
            Ok(1)
        }
        other => Err(format!(
            "Rolling.{other} is not wired into this page; try mean, sum, min, max, median, std, var or count"
        )),
    }
}

fn plot(df: &DataFrame, from_series: bool, kind: &str) -> Result<String, String> {
    if !matches!(
        kind,
        "line" | "bar" | "barh" | "area" | "hist" | "box" | "kde" | "density" | "pie"
    ) {
        return Err(format!(
            "plot.{kind} is not wired into this page; try line, bar, barh, area, hist, box, kde or pie"
        ));
    }
    if kind == "pie" && !from_series {
        return Err("ValueError: pie requires either y column or 'subplots=True'".to_owned());
    }
    // pandas plots the numeric columns and leaves the rest out.
    let numeric = numeric_columns(df, false);
    if numeric.is_empty() {
        return Err("TypeError: no numeric data to plot".to_owned());
    }
    // Line, bar, area and pie draw one mark per row; histograms, box plots and densities summarize
    // any number. A reader's long file is plotted the second way, or after an aggregation.
    if !matches!(kind, "hist" | "box" | "kde" | "density") && df.len() > MAX_ROWS {
        return Err(format!(
            "plot.{kind} draws one mark per row, and this has {} rows; this page draws up to {MAX_ROWS}. Aggregate first, or try .hist()",
            df.len()
        ));
    }
    let data = df.select_columns(&numeric).map_err(fail)?;
    match kind {
        "line" => data.line_to_svg(),
        "bar" => data.bar_to_svg(),
        "barh" => data.barh_to_svg(),
        "area" => data.area_to_svg(),
        "hist" => data.hist_to_svg(),
        "box" => data.boxplot_to_svg(),
        "pie" => data.pie_to_svg(),
        _ => data.kde_to_svg(),
    }
    .map_err(fail)
}

/// `df.dtypes`: each column's dtype as pandas names it (int64, float64, object, ...).
fn dtypes(df: &DataFrame) -> Result<Series, String> {
    let names = df.column_names();
    let labels: Vec<IndexLabel> = names.iter().map(|n| IndexLabel::from(n.as_str())).collect();
    let values: Vec<Scalar> = (0..names.len())
        .map(|i| {
            Scalar::Utf8(
                df.column_at(i)
                    .map_or_else(String::new, |c| c.dtype().to_string()),
            )
        })
        .collect();
    Series::from_values("", labels, values).map_err(fail)
}

fn frame_call(
    df: DataFrame,
    c: &Call,
    frames: &BTreeMap<String, DataFrame>,
) -> Result<State, String> {
    let frame = |r: Result<DataFrame, FrameError>| r.map(State::Frame).map_err(fail);
    let series = |r: Result<Series, FrameError>| r.map(State::Series).map_err(fail);
    match c.m {
        "__getitem__" => match c.a.first() {
            Some(Value::String(name)) => Ok(State::Series(column_series(&df, name)?)),
            Some(Value::Array(_)) => {
                let names = c.strs(0, "key")?;
                for n in &names {
                    need_column(&df, n)?;
                }
                frame(df.select_columns(&refs(&names)))
            }
            Some(other) => Err(format!(
                "KeyError: {} (df[...] takes a column name or a list of names here)",
                py(other)
            )),
            None => Err("df[] needs a column name".to_owned()),
        },
        "T" => {
            c.attr("DataFrame")?;
            frame(df.transpose())
        }
        "transpose" => {
            c.sig(&[], &[])?;
            frame(df.transpose())
        }
        "dtypes" => {
            c.attr("Series")?;
            dtypes(&df).map(State::Series)
        }
        "plot" => {
            c.attr("PlotAccessor")?;
            Ok(State::Plot(df, false))
        }
        "query" | "eval" => {
            c.sig(&["expr"], &[])?;
            let expr = c.str(0, "expr")?;
            if c.m == "query" {
                df.query(&expr).map(State::Frame).map_err(fail)
            } else {
                df.eval(&expr).map(State::Series).map_err(fail)
            }
        }
        "head" | "tail" => {
            c.sig(&["n"], &[])?;
            let n = c.int(0, "n", Some(5))?;
            frame(if c.m == "head" {
                df.head(n)
            } else {
                df.tail(n)
            })
        }
        "sort_values" => {
            // pandas: sort_values(by, *, axis=0, ascending=True, ...).
            c.sig(&["by"], &["ascending"])?;
            let by = c.column(0, "by")?;
            need_column(&df, &by)?;
            frame(df.sort_values(&by, c.flag(KEYWORD, "ascending", true)?))
        }
        "sort_index" => {
            c.sig(&[], &["ascending"])?;
            frame(df.sort_index(c.flag(KEYWORD, "ascending", true)?))
        }
        "describe" => {
            c.sig(&[], &[])?;
            frame(df.describe())
        }
        "isna" | "isnull" => {
            c.sig(&[], &[])?;
            frame(df.isna())
        }
        "dropna" => {
            c.sig(&[], &[])?;
            frame(df.dropna())
        }
        "fillna" => {
            c.sig(&["value"], &[])?;
            frame(df.fillna(&c.fill_value()?))
        }
        "nlargest" | "nsmallest" => {
            c.sig(&["n", "columns"], &[])?;
            let n = c.count(0, "n", None)?;
            let col = c.column(1, "columns")?;
            need_column(&df, &col)?;
            frame(if c.m == "nlargest" {
                df.nlargest(n, &col)
            } else {
                df.nsmallest(n, &col)
            })
        }
        "groupby" => {
            c.sig(&["by"], &[])?;
            let by = c.strs(0, "by")?;
            if by.is_empty() {
                return Err("ValueError: No group keys passed!".to_owned());
            }
            for k in &by {
                need_column(&df, k)?;
            }
            Ok(State::GroupBy(df, by))
        }
        "pivot_table" => {
            c.sig(&["values", "index", "columns", "aggfunc"], &[])?;
            // pandas lets any of the three be left out; the library's pivot_table takes one
            // column for each, so a missing one is this page's limit, not pandas' TypeError.
            for (pos, name) in [(0, "values"), (1, "index"), (2, "columns")] {
                if c.arg(pos, name).is_none() {
                    return Err(format!(
                        "pivot_table(): this page needs `values`, `index` and `columns`, one \
                         column each; `{name}` is missing (pandas lets you leave it out)"
                    ));
                }
            }
            frame(df.pivot_table(
                &c.str(0, "values")?,
                &c.str(1, "index")?,
                &c.str(2, "columns")?,
                &c.opt_str(3, "aggfunc", "mean")?,
            ))
        }
        "melt" => {
            c.sig(&["id_vars", "value_vars", "var_name", "value_name"], &[])?;
            let ids = c.opt_strs(0, "id_vars")?.unwrap_or_default();
            // pandas melts every other column when value_vars is not given.
            let vals = match c.opt_strs(1, "value_vars")? {
                Some(v) => v,
                None => df
                    .column_names()
                    .into_iter()
                    .filter(|n| !ids.contains(n))
                    .cloned()
                    .collect(),
            };
            let (var, value) = (c.opt_name(2, "var_name")?, c.opt_name(3, "value_name")?);
            frame(df.melt(&refs(&ids), &refs(&vals), var.as_deref(), value.as_deref()))
        }
        "merge" => merge(&df, c, frames),
        "set_index" => {
            // pandas: set_index(keys, *, drop=True, ...).
            c.sig(&["keys"], &["drop"])?;
            let key = c.column(0, "keys")?;
            need_column(&df, &key)?;
            frame(df.set_index(&key, c.flag(KEYWORD, "drop", true)?))
        }
        "reset_index" => {
            // pandas: reset_index(level=None, *, drop=False, ...). `level` is not wired.
            c.sig(&[], &["drop"])?;
            frame(df.reset_index(c.flag(KEYWORD, "drop", false)?))
        }
        "cumsum" => {
            c.sig(&[], &[])?;
            frame(df.cumsum())
        }
        "corr" => {
            c.sig(&[], &["numeric_only"])?;
            frame(df.corr_with_numeric_only(c.flag(KEYWORD, "numeric_only", false)?))
        }
        "rolling" => {
            c.sig(&["window", "min_periods"], &[])?;
            Ok(State::FrameRolling(
                df,
                c.count(0, "window", None)?,
                c.opt_count(1, "min_periods")?,
            ))
        }
        "value_counts" => {
            c.sig(&["subset"], &[])?;
            let subset = c.opt_strs(0, "subset")?;
            let counts = match &subset {
                Some(cols) => df.value_counts_subset(&refs(cols)),
                None => df.value_counts(),
            }
            .map_err(fail)?;
            // pandas' index is a MultiIndex even over one column, so its one level keeps the
            // column's name; the library leaves a one-column result's index unnamed.
            let cols = subset.unwrap_or_else(|| df.column_names().into_iter().cloned().collect());
            match cols.as_slice() {
                [one] => Series::new(
                    counts.name().clone(),
                    counts.index().rename_index(Some(one.as_str())),
                    counts.column().clone(),
                )
                .map(State::Series)
                .map_err(fail),
                _ => Ok(State::Series(counts)),
            }
        }
        "sum" | "mean" | "min" | "max" | "median" | "std" | "var" | "prod" => {
            c.sig(&[], &["numeric_only"])?;
            let numeric_only = c.flag(KEYWORD, "numeric_only", false)?;
            series(match (c.m, numeric_only) {
                ("sum", false) => df.sum(),
                ("sum", true) => df.sum_with_numeric_only(true),
                ("mean", false) => df.mean(),
                ("mean", true) => df.mean_with_numeric_only(true),
                ("min", false) => df.min(),
                ("min", true) => df.min_agg_with_numeric_only(true),
                ("max", false) => df.max(),
                ("max", true) => df.max_agg_with_numeric_only(true),
                ("median", false) => df.median(),
                ("median", true) => df.median_with_numeric_only(true),
                ("std", false) => df.std(),
                ("std", true) => df.std_agg_with_numeric_only(true),
                ("var", false) => df.var(),
                ("var", true) => df.var_agg_with_numeric_only(true),
                (_, numeric_only) => df.prod_with_numeric_only(numeric_only),
            })
        }
        "count" => {
            c.sig(&[], &[])?;
            series(df.count())
        }
        "nunique" => {
            c.sig(&[], &["dropna"])?;
            series(df.nunique_with_dropna(c.flag(KEYWORD, "dropna", true)?))
        }
        name => match df.column(name) {
            Some(_) if !c.called => Ok(State::Series(column_series(&df, name)?)),
            Some(_) => Err("TypeError: 'Series' object is not callable".to_owned()),
            None => Err(format!(
                "DataFrame.{name} is not wired into this page{}. FrankenPandas has 960+ DataFrame methods; this demo wires {FRAME_WIRED}",
                if c.called {
                    ""
                } else {
                    ", and it is not a column"
                }
            )),
        },
    }
}

fn merge(df: &DataFrame, c: &Call, frames: &BTreeMap<String, DataFrame>) -> Result<State, String> {
    // pandas: merge(right, how="inner", on=None, ...).
    c.sig(&["right", "how", "on"], &[])?;
    let right_name = match c.arg(0, "right") {
        Some(Value::Object(o)) => o.get("$name").and_then(Value::as_str).unwrap_or_default(),
        Some(other) => {
            return Err(format!(
                "merge(): `right` should be a table, such as regions, not {}",
                py(other)
            ));
        }
        None => {
            return Err(
                "TypeError: merge() missing 1 required positional argument: 'right'".to_owned(),
            );
        }
    };
    let right = frames
        .get(right_name)
        .ok_or_else(|| format!("NameError: name '{right_name}' is not defined"))?;
    let how = match c.opt_str(1, "how", "inner")?.as_str() {
        "inner" => JoinType::Inner,
        "left" => JoinType::Left,
        "right" => JoinType::Right,
        "outer" => JoinType::Outer,
        "cross" => JoinType::Cross,
        other => {
            return Err(format!(
                "merge(): how='{other}' is not one of inner, left, right, outer, cross"
            ));
        }
    };
    let cross = matches!(how, JoinType::Cross);
    let on: Vec<String> = match c.arg(2, "on") {
        None | Some(Value::Null) if cross => Vec::new(),
        Some(_) if cross => return Err("MergeError: Can not pass on, right_on, left_on or set right_index=True or left_index=True".to_owned()),
        // pandas joins on the columns the two frames share.
        None | Some(Value::Null) => {
            let shared: Vec<String> = df.column_names().into_iter().filter(|n| right.column(n).is_some()).cloned().collect();
            if shared.is_empty() {
                return Err("MergeError: No common columns to perform merge on. Merge options: left_on=None, right_on=None, left_index=False, right_index=False".to_owned());
            }
            shared
        }
        Some(_) => c.strs(2, "on")?,
    };
    if !cross && on.is_empty() {
        return Err("merge(): `on` names no columns".to_owned());
    }
    for k in &on {
        need_column(df, k)?;
        need_column(right, k)?;
    }
    let rows = df.len().saturating_mul(right.len());
    if cross && rows > max_rows() {
        return Err(format!(
            "a cross merge of {} by {} rows makes {rows} rows; this page runs up to {}",
            df.len(),
            right.len(),
            max_rows()
        ));
    }
    let m = frankenpandas::merge_dataframes_on(df, right, &refs(&on), how).map_err(fail)?;
    merged(m).map(State::Frame)
}

fn series_call(s: Series, c: &Call) -> Result<State, String> {
    let series = |r: Result<Series, FrameError>| r.map(State::Series).map_err(fail);
    let reduce = |r: Result<Scalar, FrameError>| r.map(State::Scalar).map_err(fail);
    match c.m {
        "sum" | "mean" | "min" | "max" | "median" | "prod" => {
            c.sig(&[], &["skipna"])?;
            let skipna = c.flag(KEYWORD, "skipna", true)?;
            reduce(match c.m {
                "sum" => s.sum_skipna(skipna),
                "mean" => s.mean_skipna(skipna),
                "min" => s.min_skipna(skipna),
                "max" => s.max_skipna(skipna),
                "median" => s.median_skipna(skipna),
                _ => s.prod_skipna(skipna),
            })
        }
        "std" | "var" => {
            c.sig(&[], &["skipna", "ddof"])?;
            let skipna = c.flag(KEYWORD, "skipna", true)?;
            let ddof = c.count(KEYWORD, "ddof", Some(1))?;
            let std = c.m == "std";
            reduce(match (skipna, ddof) {
                (true, _) if std => s.std_ddof(ddof),
                (true, _) => s.var_ddof(ddof),
                (false, 1) if std => s.std_skipna(false),
                (false, 1) => s.var_skipna(false),
                (false, _) => {
                    return Err(format!(
                        "{}(): this page passes skipna=False or a ddof, not both",
                        c.m
                    ));
                }
            })
        }
        "count" => {
            c.sig(&[], &[])?;
            Ok(State::Scalar(count_scalar(s.count())))
        }
        "nunique" => {
            c.sig(&["dropna"], &[])?;
            Ok(State::Scalar(count_scalar(
                s.nunique_with_dropna(c.flag(0, "dropna", true)?),
            )))
        }
        "value_counts" => {
            // pandas: value_counts(normalize=False, sort=True, ascending=False, bins=None, dropna=True).
            c.sig(&["normalize", "sort", "ascending"], &["dropna"])?;
            series(s.value_counts_with_options(
                c.flag(0, "normalize", false)?,
                c.flag(1, "sort", true)?,
                c.flag(2, "ascending", false)?,
                c.flag(KEYWORD, "dropna", true)?,
            ))
        }
        "cumsum" => {
            c.sig(&[], &["skipna"])?;
            series(s.cumsum_with_skipna(c.flag(KEYWORD, "skipna", true)?))
        }
        "describe" => {
            c.sig(&[], &[])?;
            series(s.describe())
        }
        "isna" | "isnull" => {
            c.sig(&[], &[])?;
            series(s.isna())
        }
        "dropna" => {
            c.sig(&[], &[])?;
            series(s.dropna())
        }
        "fillna" => {
            c.sig(&["value"], &[])?;
            series(s.fillna(&c.fill_value()?))
        }
        "head" | "tail" => {
            c.sig(&["n"], &[])?;
            let n = c.int(0, "n", Some(5))?;
            series(if c.m == "head" { s.head(n) } else { s.tail(n) })
        }
        "sort_values" => {
            // pandas: sort_values(*, axis=0, ascending=True, ...).
            c.sig(&[], &["ascending"])?;
            series(s.sort_values(c.flag(KEYWORD, "ascending", true)?))
        }
        "nlargest" | "nsmallest" => {
            c.sig(&["n"], &[])?;
            let n = c.count(0, "n", Some(5))?;
            series(if c.m == "nlargest" {
                s.nlargest(n)
            } else {
                s.nsmallest(n)
            })
        }
        "between" => {
            c.sig(&["left", "right", "inclusive"], &[])?;
            series(s.between(
                &c.scalar(0, "left")?,
                &c.scalar(1, "right")?,
                &c.opt_str(2, "inclusive", "both")?,
            ))
        }
        "rolling" => {
            c.sig(&["window", "min_periods"], &[])?;
            Ok(State::Rolling(
                s,
                c.count(0, "window", None)?,
                c.opt_count(1, "min_periods")?,
            ))
        }
        "str" => {
            c.attr("StringMethods")?;
            Ok(State::Str(s))
        }
        "plot" => {
            c.attr("PlotAccessor")?;
            Ok(State::Plot(s.to_frame(None).map_err(fail)?, true))
        }
        "to_frame" => {
            c.sig(&["name"], &[])?;
            s.to_frame(c.opt_name(0, "name")?.as_deref())
                .map(State::Frame)
                .map_err(fail)
        }
        other => Err(format!(
            "Series.{other} is not wired into this page. FrankenPandas has 800+ Series methods; this demo wires {SERIES_WIRED}"
        )),
    }
}

/// What a groupby reduction takes besides its name.
#[derive(Clone, Copy)]
struct GroupOpts {
    numeric_only: bool,
    ddof: usize,
    dropna: bool,
}

impl Default for GroupOpts {
    fn default() -> Self {
        Self {
            numeric_only: false,
            ddof: 1,
            dropna: true,
        }
    }
}

/// One groupby reduction, by name, over `df` grouped by `by`.
fn group_reduce(df: &DataFrame, by: &[String], func: &str, o: GroupOpts) -> Result<State, String> {
    let numeric;
    let df = if o.numeric_only {
        let mut cols = refs(by);
        cols.extend(
            numeric_columns(df, true)
                .into_iter()
                .filter(|n| !by.iter().any(|b| b == n)),
        );
        numeric = df.select_columns(&cols).map_err(fail)?;
        &numeric
    } else {
        df
    };
    let gb = df.groupby(&refs(by)).map_err(fail)?;
    let out = match func {
        "sum" => gb.sum(),
        "mean" => gb.mean(),
        "count" => gb.count(),
        "min" => gb.min(),
        "max" => gb.max(),
        "median" => gb.median(),
        "std" => gb.std_ddof(o.ddof),
        "var" => gb.var_ddof(o.ddof),
        "first" => gb.first(),
        "last" => gb.last(),
        "nunique" => gb.nunique_with_dropna(o.dropna),
        "prod" => gb.prod(),
        "size" => {
            // pandas returns an unnamed Series whose index carries the key's name; the library
            // names it "size" and leaves a single key's index unnamed. (Several keys keep their
            // names on the MultiIndex.)
            let s = gb.size().map_err(fail)?;
            let index = match by {
                [key] => s.index().rename_index(Some(key.as_str())),
                _ => s.index().clone(),
            };
            return Series::new("", index, s.column().clone())
                .map(State::Series)
                .map_err(fail);
        }
        other => {
            return Err(format!(
                "GroupBy.{other} is not wired into this page; try {GROUP_WIRED}"
            ));
        }
    };
    out.map(State::Frame).map_err(fail)
}

/// The checks for a groupby reduction, and the options it passes on.
fn group_opts(c: &Call, numeric_only: bool) -> Result<GroupOpts, String> {
    let mut o = GroupOpts::default();
    match c.m {
        "count" | "size" => c.sig(&[], &[])?,
        "nunique" => {
            c.sig(&["dropna"], &[])?;
            o.dropna = c.flag(0, "dropna", true)?;
        }
        // pandas: std(ddof=1, engine=None, engine_kwargs=None, numeric_only=False).
        "std" | "var" => {
            c.sig(
                &["ddof"],
                if numeric_only { &["numeric_only"] } else { &[] },
            )?;
            o.ddof = c.count(0, "ddof", Some(1))?;
            o.numeric_only = c.flag(KEYWORD, "numeric_only", false)?;
        }
        // pandas: sum(numeric_only=False, min_count=0, ...), and the same first parameter for the rest.
        "sum" | "mean" | "min" | "max" | "median" | "first" | "last" | "prod" => {
            if numeric_only {
                c.sig(&["numeric_only"], &[])?;
                o.numeric_only = c.flag(0, "numeric_only", false)?;
            } else {
                c.sig(&[], &[])?;
            }
        }
        other => {
            return Err(format!(
                "GroupBy.{other} is not wired into this page; try {GROUP_WIRED}"
            ));
        }
    }
    Ok(o)
}

fn groupby_call(df: &DataFrame, by: &[String], c: &Call) -> Result<State, String> {
    match c.m {
        "__getitem__" => {
            let chosen = match c.a.first() {
                Some(Value::String(col)) => vec![col.clone()],
                Some(Value::Array(_)) => c.strs(0, "key")?,
                _ => {
                    return Err(
                        "groupby(...)[...] takes a column name or a list of names here".to_owned(),
                    );
                }
            };
            for col in &chosen {
                need_column(df, col)?;
                if by.contains(col) {
                    return Err(format!(
                        "this page aggregates the other columns; selecting the grouping column '{col}' itself is not wired"
                    ));
                }
            }
            match c.a.first() {
                // groupby(k)["col"] is a SeriesGroupBy; groupby(k)[["col"]] stays a DataFrameGroupBy.
                Some(Value::String(col)) => {
                    Ok(State::SeriesGroupBy(df.clone(), by.to_vec(), col.clone()))
                }
                _ => {
                    let mut cols = refs(by);
                    cols.extend(refs(&chosen));
                    Ok(State::GroupBy(
                        df.select_columns(&cols).map_err(fail)?,
                        by.to_vec(),
                    ))
                }
            }
        }
        "agg" | "aggregate" => {
            if !c.called {
                return Err(format!("`.{0}` is a method; call it, as in .{0}()", c.m));
            }
            if c.a.len() > 1 {
                return Err("agg() takes one function, list or dict here".to_owned());
            }
            // Named aggregation (out=("col", "func")), a dict ({"col": "func"}) or one function name.
            let mut specs: Vec<(String, String, String)> = Vec::new();
            for (out, v) in &c.k {
                match v.as_array().map(Vec::as_slice) {
                    Some([Value::String(col), Value::String(func)]) => {
                        need_column(df, col)?;
                        specs.push((out.clone(), col.clone(), func.clone()));
                    }
                    _ => {
                        return Err(format!(
                            "agg(): `{out}=` should be a (column, function) pair such as (\"units\", \"sum\"), not {}",
                            py(v)
                        ));
                    }
                }
            }
            match c.a.first() {
                Some(_) if !specs.is_empty() => return Err("agg(): pass a function or name=(column, function) pairs, not both".to_owned()),
                Some(Value::Object(dict)) if !dict.contains_key("$name") => {
                    for (col, func) in dict {
                        need_column(df, col)?;
                        let func = func.as_str().ok_or_else(|| format!("agg(): this page takes one function name per column, such as \"sum\", not {}", py(func)))?;
                        specs.push((col.clone(), col.clone(), func.to_owned()));
                    }
                }
                Some(Value::String(func)) => {
                    for col in df.column_names().into_iter().filter(|n| !by.contains(n)) {
                        specs.push((col.clone(), col.clone(), func.clone()));
                    }
                }
                Some(Value::Array(_)) => return Err("agg() with a list of functions makes a two-level column index, which this page does not draw; use name=(column, function) pairs".to_owned()),
                Some(other) => return Err(format!("agg() takes a dict, a function name, or name=(column, function) pairs here, not {}", py(other))),
                None => {}
            }
            if specs.is_empty() {
                return Err(
                    "TypeError: Must provide 'func' or tuples of '(column, aggfunc).".to_owned(),
                );
            }
            let gb = df.groupby(&refs(by)).map_err(fail)?;
            let refs: Vec<(&str, &str, &str)> = specs
                .iter()
                .map(|(a, b, f)| (a.as_str(), b.as_str(), f.as_str()))
                .collect();
            gb.agg_named(&refs).map(State::Frame).map_err(fail)
        }
        func => group_reduce(df, by, func, group_opts(c, true)?),
    }
}

/// `df.groupby(by)[col]`: each function gives a Series named after the column, as in pandas.
fn series_groupby_call(
    df: &DataFrame,
    by: &[String],
    col: &str,
    c: &Call,
) -> Result<State, String> {
    let mut cols = refs(by);
    cols.push(col);
    let sub = df.select_columns(&cols).map_err(fail)?;
    let one = |func: &str, o: GroupOpts| -> Result<Series, String> {
        match group_reduce(&sub, by, func, o)? {
            State::Frame(f) => column_series(&f, col),
            State::Series(s) => s.rename(col).map_err(fail),
            _ => Err(format!("{func}() did not return a column")),
        }
    };
    match c.m {
        "agg" | "aggregate" => {
            if !c.called {
                return Err(format!("`.{0}` is a method; call it, as in .{0}()", c.m));
            }
            if c.a.len() > 1 {
                return Err("agg() takes one function or a list of them here".to_owned());
            }
            // One function gives a Series; a list, or out="func" pairs, a frame with a column each.
            let mut named: Vec<(String, String)> = Vec::new();
            for (out, v) in &c.k {
                let func = v.as_str().ok_or_else(|| {
                    format!(
                        "agg(): `{out}=` should be a function name such as \"sum\", not {}",
                        py(v)
                    )
                })?;
                named.push((out.clone(), func.to_owned()));
            }
            match c.a.first() {
                Some(_) if !named.is_empty() => {
                    return Err(
                        "agg(): pass a function or name=\"function\" pairs, not both".to_owned(),
                    );
                }
                Some(Value::String(func)) => {
                    return Ok(State::Series(one(func, GroupOpts::default())?));
                }
                Some(Value::Array(funcs)) => {
                    for f in funcs {
                        let f = f.as_str().ok_or_else(|| format!("agg(): each item should be a function name such as \"sum\", not {}", py(f)))?;
                        named.push((f.to_owned(), f.to_owned()));
                    }
                }
                Some(Value::Object(o)) if !o.contains_key("$name") => {
                    return Err("SpecificationError: nested renamer is not supported".to_owned());
                }
                Some(other) => {
                    return Err(format!(
                        "agg() takes a function name or a list of them here, not {}",
                        py(other)
                    ));
                }
                None => {}
            }
            if named.is_empty() {
                return Err(
                    "TypeError: Must provide 'func' or named aggregation **kwargs.".to_owned(),
                );
            }
            let mut seen = Vec::new();
            for (out, _) in &named {
                if seen.contains(&out) {
                    return Err("SpecificationError: Function names must be unique if there is no new column names assigned".to_owned());
                }
                seen.push(out);
            }
            let series = named
                .iter()
                .map(|(out, func)| {
                    one(func, GroupOpts::default())?
                        .rename(out.as_str())
                        .map_err(fail)
                })
                .collect::<Result<Vec<_>, _>>()?;
            DataFrame::from_series(series)
                .map(State::Frame)
                .map_err(fail)
        }
        func => Ok(State::Series(one(func, group_opts(c, false)?)?)),
    }
}
