//! frankenpandas.com's in-browser engine.
//!
//! A WASI command: it reads one JSON request on stdin, runs it through the
//! FrankenPandas crates, and writes one JSON reply on stdout. The page runs it
//! once per request (see web/src/client/wasi.ts); nothing persists between
//! runs and nothing leaves the browser.
//!
//! | op       | what it runs                                                        |
//! |----------|---------------------------------------------------------------------|
//! | `run`    | a pandas-style method chain on a CSV, step by step (`run.rs`)        |
//! | `align`  | `Series::*_with_policy` with an `EvidenceLedger`, and its plan       |
//! | `logic`  | Kleene `and`/`or`, reductions that skip nulls, the validity bits     |
//! | `replay` | one conformance packet from crates/fp-conformance (`replay.rs`)      |
//! | `io`     | a writer, then its reader, on the same frame (`--features io` only)  |
//! | `decide` | `RuntimePolicy::decide_*`, the Bayesian admission rule               |
#![forbid(unsafe_code)]

mod figures;
mod replay;
mod run;
mod table;

use std::io::Read;

use serde_json::{Value, json};

fn main() {
    let mut input = String::new();
    let reply = match std::io::stdin().read_to_string(&mut input) {
        Err(e) => json!({ "ok": false, "error": format!("could not read the request: {e}") }),
        Ok(_) => match serde_json::from_str::<Value>(&input) {
            Err(e) => json!({ "ok": false, "error": format!("the request is not JSON: {e}") }),
            Ok(request) => handle(&request),
        },
    };
    println!("{reply}");
}

fn handle(request: &Value) -> Value {
    let op = request.get("op").and_then(Value::as_str).unwrap_or("");
    let error = |e: String| json!({ "error": e });
    // An error is an object with `error`; `run` adds the calls it made before the one that failed.
    let result = match op {
        "run" => run::run(request),
        "align" => figures::align(request).map_err(error),
        "logic" => figures::logic(request).map_err(error),
        #[cfg(feature = "io")]
        "io" => figures::io(request).map_err(error),
        "decide" => figures::decide(request).map_err(error),
        "scale" => figures::scale(request).map_err(error),
        "replay" => replay::replay(request).map_err(error),
        _ => Err(error(format!("unknown op `{op}`"))),
    };
    let (ok, value) = match result {
        Ok(v) => (true, v),
        Err(v) => (false, v),
    };
    match value {
        Value::Object(mut map) => {
            map.insert("ok".into(), Value::Bool(ok));
            Value::Object(map)
        }
        other => json!({ "ok": ok, "value": other }),
    }
}

/// An error from the crates, passed to the page as its own message.
pub fn fail(e: impl std::fmt::Display) -> String {
    e.to_string()
}
