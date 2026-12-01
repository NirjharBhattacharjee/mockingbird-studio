//! A plan item's points: set from the CLI, read over MCP, kept when an item
//! comes back by id without them, and limited to 8 lines of 120 characters.

use std::fs;

use serde_json::{Value, json};
use studio_core::ops::dispatch;
use studio_core::project::Via;

#[test]
fn points_are_set_kept_and_checked() {
    let t = tempfile::tempdir().unwrap();
    // SAFETY: set before any thread this test starts reads the environment.
    unsafe { std::env::set_var("MOCKINGBIRD_STUDIO_HOME", t.path().join("home")) };
    let dir = t.path().join("stream");
    let cli = |op: &str, args: Value| dispatch(op, &args, Via::Cli);
    let mcp = |op: &str, args: Value| dispatch(op, &args, Via::Mcp);
    cli(
        "project_new",
        json!({"dir": dir, "title": "S", "workflow": "live"}),
    )
    .unwrap();

    let items = json!([{"title": "Demo", "minutes": 15, "points": ["what changed", "the fix"]}]);
    cli("plan_set", json!({"project": dir, "items": items})).unwrap();
    let v = mcp("stream_status", json!({"project": dir})).unwrap();
    assert_eq!(v["plan"][0]["points"], json!(["what changed", "the fix"]));
    let s = mcp("status", json!({"project": dir})).unwrap();
    assert_eq!(s["stream"]["plan"][0]["points"][1], "the fix", "{s}");

    // Sent by id without points, the item keeps them; with [] it drops them.
    let id = v["plan"][0]["id"].clone();
    let v = mcp(
        "plan_set",
        json!({"project": dir, "items": [{"id": id, "title": "Demo!"}, {"title": "Q&A"}]}),
    )
    .unwrap();
    assert_eq!(v["plan"][0]["points"], json!(["what changed", "the fix"]));
    assert!(v["plan"][1]["points"].is_null(), "{v}");
    let v = mcp(
        "plan_set",
        json!({"project": dir, "items": [{"id": id, "title": "Demo", "points": []}]}),
    )
    .unwrap();
    assert!(v["plan"][0]["points"].is_null(), "{v}");

    let refused = |points: Value| {
        let items = json!([{"id": id, "title": "Demo", "points": points}]);
        cli("plan_set", json!({"project": dir, "items": items})).unwrap_err()
    };
    let e = refused(json!(vec!["x"; 9]));
    assert!(e.contains("at most 8"), "{e}");
    let e = refused(json!(["one\ntwo"]));
    assert!(e.contains("one line"), "{e}");
    let e = refused(json!(["x".repeat(121)]));
    assert!(e.contains("120"), "{e}");
    refused(json!([""]));
    // Eight points of 120 characters are fine.
    let items = json!([{"id": id, "title": "Demo", "points": vec!["y".repeat(120); 8]}]);
    cli("plan_set", json!({"project": dir, "items": items})).unwrap();

    // A project.toml written before points still loads.
    let toml = dir.join("project.toml");
    let text = fs::read_to_string(&toml).unwrap();
    let old: String = text.split("[[plan]]").next().unwrap().to_string()
        + "[[plan]]\nid = 1\ntitle = \"Old\"\nminutes = 5\n";
    fs::write(&toml, old).unwrap();
    let v = mcp("stream_status", json!({"project": dir})).unwrap();
    assert_eq!(v["plan"][0]["title"], "Old", "{v}");
    assert!(v["plan"][0]["points"].is_null(), "{v}");
}
