//! Run the actual command line, including negative input, CT migration,
//! workspace continuation and failures before any output is committed.
use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn run(dir: &Path, args: &[&str], success: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_ce-cli"))
        .current_dir(dir)
        .arg("--json")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        output.status.success(),
        success,
        "{args:?}\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if success {
        serde_json::from_slice(&output.stdout).unwrap()
    } else {
        assert!(!String::from_utf8_lossy(&output.stderr).contains("panicked"));
        Value::Null
    }
}

#[test]
fn cli_fixed_point_roundtrip_batch_resume_and_comparison_are_exact() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let cli = |args: &[&str]| run(dir, args, true);
    fs::write(dir.join("raw"), [0u8; 8]).unwrap();
    cli(&[
        "edit", "raw", "0", "-12.34", "--type", "i32be:2", "--out", "price",
    ]);
    assert_eq!(
        fs::read(dir.join("price")).unwrap(),
        [0xff, 0xff, 0xfb, 0x2e, 0, 0, 0, 0]
    );
    let dump = cli(&["dump", "price", "0", "--type", "i32be:2", "--count", "2"]);
    assert_eq!(dump["type"], "i32be:2");
    assert_eq!(dump["results"][0]["value"], "-12.34");
    assert_eq!(dump["results"][1]["value"], "0.00");
    let fields = cli(&[
        "analyze",
        "structure",
        "price",
        "0",
        "--field",
        "金额:0:i32be:2",
    ]);
    assert_eq!(fields["fields"][0]["value"], "-12.34");
    let result = cli(&[
        "scan",
        "price",
        "--type",
        "i32be:2",
        "--value",
        "-12.34",
        "--save-session",
        "one.cescan",
        "--save-workspace",
        "two.cework",
    ]);
    assert_eq!(result["count"], 1);
    assert_eq!(result["results"][0]["address"], 0);
    assert_eq!(result["results"][0]["type"], "i32be:2");
    let restored = cli(&["scan", "--workspace", "two.cework", "--run-draft"]);
    assert_eq!(restored["results"][0]["value"], "-12.34");
    let changed = cli(&[
        "scan",
        "--resume",
        "one.cescan",
        "--rows",
        "1",
        "--batch-value",
        "-12.33",
        "--out",
        "adjusted",
    ]);
    assert_eq!(changed["changed"], true);
    assert_eq!(
        fs::read(dir.join("adjusted")).unwrap(),
        [0xff, 0xff, 0xfb, 0x2f, 0, 0, 0, 0]
    );
    let second = cli(&[
        "scan",
        "--resume",
        "one.cescan",
        "--next",
        "adjusted",
        "increased-by",
        "--next-value",
        "1=0.01",
    ]);
    assert_eq!(second["count"], 1);
    assert_eq!(second["results"][0]["value"], "-12.33");
    assert_eq!(fs::read(dir.join("raw")).unwrap(), [0; 8]);
    for (kind, input) in [
        ("i32be:2", "1.001"),
        ("i16be:3", "-32.769"),
        ("f32be", "NaN"),
        ("u64le:19", "0"),
    ] {
        run(
            dir,
            &[
                "edit", "raw", "0", input, "--type", kind, "--out", "invalid",
            ],
            false,
        );
        assert!(!dir.join("invalid").exists());
    }
}

#[test]
fn cli_binds_an_inert_ce_name_only_on_explicit_type_selection() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let cli = |args: &[&str]| run(dir, args, true);
    let xml = r#"<CheatTable CheatEngineTableVersion="45"><CheatEntries>
        <CheatEntry><ID>7</ID><Description>"计数"</Description><VariableType>Custom</VariableType>
        <CustomType>u64le</CustomType><Address>1000</Address></CheatEntry>
        </CheatEntries></CheatTable>"#;
    fs::write(dir.join("foreign.CT"), xml).unwrap();
    let initial = 9_007_199_254_740_993u64.to_be_bytes();
    fs::write(dir.join("raw"), initial).unwrap();
    let list = cli(&["records", "list", "foreign.CT"]);
    assert_eq!(list["entries"][0]["type"], "unbound-custom");
    assert_eq!(list["entries"][0]["metadata"]["custom_name"], "u64le");
    assert_eq!(list["warnings"].as_array().unwrap().len(), 1);
    let watch = cli(&["table", "watch", "raw", "foreign.CT", "--base", "1000"]);
    assert!(watch["entries"][0]["value"].is_null());
    assert!(watch["entries"][0]["error"].is_string());
    run(
        dir,
        &[
            "records",
            "write",
            "raw",
            "foreign.CT",
            "--base",
            "1000",
            "--set",
            "7=4",
            "--out",
            "unsafe-output",
        ],
        false,
    );
    assert!(!dir.join("unsafe-output").exists());
    run(
        dir,
        &[
            "records",
            "edit",
            "foreign.CT",
            "7",
            "--type",
            "u64be",
            "--out",
            "foreign.CT",
            "--overwrite",
        ],
        false,
    );
    assert_eq!(fs::read_to_string(dir.join("foreign.CT")).unwrap(), xml);
    cli(&[
        "records",
        "edit",
        "foreign.CT",
        "7",
        "--type",
        "u64be",
        "--custom-name",
        "计数 & 合计",
        "--out",
        "bound.CT",
    ]);
    let saved = fs::read_to_string(dir.join("bound.CT")).unwrap();
    assert!(saved.contains("<RustNumericFormat>u64be</RustNumericFormat>"));
    assert!(saved.contains("<CustomType>计数 &amp; 合计</CustomType>"));
    let watch = cli(&["table", "watch", "raw", "bound.CT", "--base", "1000"]);
    assert_eq!(watch["entries"][0]["value"], "9007199254740993");
    cli(&[
        "records",
        "write",
        "raw",
        "bound.CT",
        "--base",
        "1000",
        "--set",
        "7=18446744073709551615",
        "--out",
        "updated",
    ]);
    assert_eq!(
        fs::read(dir.join("updated")).unwrap(),
        u64::MAX.to_be_bytes()
    );
    assert_eq!(fs::read(dir.join("raw")).unwrap(), initial);
    run(
        dir,
        &[
            "records",
            "edit",
            "bound.CT",
            "7",
            "--type",
            "u32",
            "--custom-name",
            "unrelated",
            "--out",
            "bad.CT",
        ],
        false,
    );
    assert!(!dir.join("bad.CT").exists());
}
