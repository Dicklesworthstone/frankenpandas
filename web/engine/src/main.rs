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

use serde_json::{Value, json};
use std::io::Read;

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
    let result = match op {
        "run" => run::run(request),
        "align" => figures::align(request),
        "logic" => figures::logic(request),
        #[cfg(feature = "io")]
        "io" => figures::io(request),
        "decide" => figures::decide(request),
        "replay" => replay::replay(request),
        _ => Err(format!("unknown op `{op}`")),
    };
    match result {
        Ok(Value::Object(mut map)) => {
            map.insert("ok".into(), Value::Bool(true));
            Value::Object(map)
        }
        Ok(other) => json!({ "ok": true, "value": other }),
        Err(error) => json!({ "ok": false, "error": error }),
    }
}

/// Every error the crates return, as the message a pandas user would read.
pub fn fail(e: impl std::fmt::Display) -> String {
    e.to_string()
}
