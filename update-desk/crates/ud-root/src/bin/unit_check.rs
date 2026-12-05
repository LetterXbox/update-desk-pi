//! Test driver for the unit check (built only with `test-hooks`, like the
//! stubs): the root-ns tests of Part C1 reach
//! [`ud_root::units::unit_check`] and [`ud_root::units::live_check`]
//! directly through this program, run as uid 0 in the synthetic root, with
//! any effect set and downloads; Part C2a's tests reach them through the
//! apt verbs. It reads one JSON request on standard input:
//!
//! - `{"mode":"plan","effects":[…],"debs":[{"package","version","path"}]}`
//! - `{"mode":"live","units":[…]}`
//!
//! and prints `{"ok":{…}}` or `{"refused":{"code","path","source"}}`.

use std::io::Read;

use serde_json::{Value, json};
use ud_root::units::{Downloaded, Source, UnitRefusal, live_check, unit_check};
use ud_root_proto::Effect;

fn refused(r: UnitRefusal) -> Value {
    let source = match r.source {
        Source::Disk => "disk".to_owned(),
        Source::Candidate(p) => format!("candidate:{p}"),
        Source::Package(p) => format!("package:{p}"),
        Source::System => "system".to_owned(),
    };
    json!({"refused": {"code": r.code, "path": r.path, "source": source}})
}

fn main() {
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    let req: Value = serde_json::from_str(&input).unwrap_or_default();
    let out = match req["mode"].as_str() {
        Some("plan") => {
            let effects: Vec<Effect> =
                serde_json::from_value(req["effects"].clone()).unwrap_or_default();
            let debs: Vec<Downloaded> = req["debs"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|d| Downloaded {
                            package: d["package"].as_str().unwrap_or_default().to_owned(),
                            version: d["version"].as_str().unwrap_or_default().to_owned(),
                            path: d["path"].as_str().unwrap_or_default().to_owned(),
                        })
                        .collect()
                })
                .unwrap_or_default();
            match unit_check(&effects, &debs) {
                Ok(c) => json!({"ok": {"units": c.units, "files": c.files, "shown": c.shown}}),
                Err(r) => refused(r),
            }
        }
        Some("live") => {
            let units: Vec<String> =
                serde_json::from_value(req["units"].clone()).unwrap_or_default();
            match live_check(&units) {
                Ok(c) => json!({"ok": {"shown": c.shown}}),
                Err(r) => refused(r),
            }
        }
        _ => json!({"error": "bad request"}),
    };
    println!("{out}");
}
