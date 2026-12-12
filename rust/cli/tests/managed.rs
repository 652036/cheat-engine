#[path = "../../core/tests/managed/fixtures.rs"]
mod fixtures;

use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn inspect(path: &Path, args: &[&str]) -> Value {
    let result = Command::new(env!("CARGO_BIN_EXE_ce-cli"))
        .args(["--json", "inspect", "managed"])
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}

#[test]
fn filters_type_and_member_names_and_limits_independently() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("资料.dll");
    let bytes = fixtures::pe(true);
    fs::write(&path, &bytes).unwrap();
    let typed = inspect(&path, &["--filter", "Demo.", "--member", "Get"]);
    assert_eq!(typed["format"], "dot_net");
    assert_eq!(typed["total_types"], 3);
    assert_eq!(typed["matched"], 1);
    assert_eq!(typed["matched_members"], 1);
    assert_eq!(typed["types"][0]["name"], "Demo.Scene+Inner");
    assert_eq!(
        typed["types"][0]["methods"][0]["signature"],
        "(int) -> string"
    );
    assert_eq!(typed["limited"], false);
    let limited = inspect(&path, &["--filter", "Scene", "--members", "1"]);
    assert_eq!(limited["matched"], 2);
    assert_eq!(limited["matched_members"], 3);
    assert_eq!(limited["displayed_members"], 1);
    assert_eq!(limited["types"][1]["method_count"], 1);
    assert_eq!(limited["types"][1]["methods"], serde_json::json!([]));
    assert_eq!(limited["limited"], true);
    let counts = inspect(&path, &["--limit", "0"]);
    assert_eq!(counts["types"], serde_json::json!([]));
    assert_eq!(counts["total_members"], 3);
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn class_is_read_only_and_errors_are_machine_readable() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("Plain.class");
    fs::write(&path, fixtures::java()).unwrap();
    let j = inspect(&path, &["--member", "values"]);
    assert_eq!(j["format"], "java");
    assert_eq!(j["types"][0]["name"], "demo.记录");
    let out = Command::new(env!("CARGO_BIN_EXE_ce-cli"))
        .args(["inspect", "managed"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("values\t(long) -> double[]"));
    assert!(text.contains("静态\tcount\tint"));
    fs::write(&path, b"invalid").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_ce-cli"))
        .args(["--json", "inspect", "managed"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert!(serde_json::from_slice::<Value>(&result.stderr).unwrap()["error"].is_string());
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}
