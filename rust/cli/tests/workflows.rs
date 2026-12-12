use ce_core::Demo;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

fn cli() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ce-cli"));
    command.arg("--json");
    command
}

fn success(command: &mut Command) -> Value {
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{command:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn failure(command: &mut Command) -> Value {
    let output = command.output().unwrap();
    assert!(
        !output.status.success(),
        "{command:?}: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    serde_json::from_slice(&output.stderr).unwrap()
}

fn generate(directory: &Path) {
    let generated = success(cli().args(["demo", "--out"]).arg(directory));
    assert_eq!(generated["base"], Demo::BASE);
}

#[test]
fn tutorial_scans_edits_and_reads_back_saved_data() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("练习 文件");
    generate(&directory);
    let initial = directory.join("initial.bin");
    let damaged = directory.join("damaged.bin");
    let edited = directory.join("edited.bin");
    let results = success(
        cli()
            .arg("scan")
            .arg(&initial)
            .args([
                "--base", "10000000", "--type", "u32", "--value", "100", "--align", "4", "--next",
            ])
            .arg(&damaged)
            .args(["exact", "--next-value", "1=73"]),
    );
    assert_eq!(results["rounds"][0]["count"], 6);
    assert_eq!(results["count"], 1);
    assert_eq!(results["results"][0]["address"], Demo::HEALTH);

    let edit = success(
        cli()
            .arg("edit")
            .arg(&damaged)
            .args([
                "100001A0", "1000", "--base", "10000000", "--type", "u32", "--out",
            ])
            .arg(&edited),
    );
    assert_eq!(edit["changed"], true);
    let original = success(
        cli()
            .arg("dump")
            .arg(&damaged)
            .args(["100001A0", "--base", "10000000", "--type", "u32"]),
    );
    assert_eq!(original["results"][0]["value"], "73");
    let edited_value = success(
        cli()
            .arg("dump")
            .arg(&edited)
            .args(["100001A0", "--base", "10000000", "--type", "u32"]),
    );
    assert_eq!(edited_value["results"][0]["value"], "1000");

    let refined = success(
        cli()
            .arg("scan")
            .arg(&initial)
            .args([
                "--base", "10000000", "--type", "u32", "--value", "100", "--align", "4", "--next",
            ])
            .arg(&damaged)
            .args(["changed", "--next"])
            .arg(&edited)
            .args(["exact", "--next-value", "2=1000"]),
    );
    assert_eq!(refined["rounds"][1]["count"], 2);
    assert_eq!(refined["results"][0]["address"], Demo::HEALTH);
    assert_eq!(refined["results"][0]["value"], "1000");

    let existing = fs::read(&edited).unwrap();
    failure(
        cli()
            .arg("edit")
            .arg(&damaged)
            .args([
                "100001A0", "999", "--base", "10000000", "--type", "u32", "--out",
            ])
            .arg(&edited),
    );
    assert_eq!(fs::read(edited).unwrap(), existing);
}

#[test]
fn tutorial_exposes_hidden_values_and_a_relocating_pointer() {
    let temp = tempfile::tempdir().unwrap();
    generate(temp.path());
    let initial = temp.path().join("initial.bin");
    let damaged = temp.path().join("damaged.bin");
    let relocated = temp.path().join("relocated.bin");
    let table = temp.path().join("tutorial.CT");
    let unknown = success(
        cli()
            .arg("scan")
            .arg(&initial)
            .args([
                "--base", "10000000", "--type", "i32", "--mode", "unknown", "--align", "4",
                "--next",
            ])
            .arg(&damaged)
            .args(["increased-by", "--next-value", "1=55101"]),
    );
    assert_eq!(unknown["count"], 1);
    assert_eq!(unknown["results"][0]["address"], Demo::HIDDEN);
    let resolved = success(
        cli()
            .arg("table")
            .arg("watch")
            .arg(&relocated)
            .arg(&table)
            .args(["--base", "10000000"]),
    );
    let rows = resolved["entries"].as_array().unwrap();
    for (index, value) in ["0", "1439822", "20.25", "44.5", "练习进行中", "73"]
        .iter()
        .enumerate()
    {
        assert_eq!(rows[index]["value"], *value);
    }
    let paths = success(
        cli()
            .arg("pointers")
            .arg(&damaged)
            .args([
                "100001A0",
                "--base",
                "10000000",
                "--max-depth",
                "2",
                "--max-offset",
                "64",
                "--recheck",
            ])
            .arg(&relocated)
            .args(["--recheck-target", "10000980"]),
    );
    assert!(paths["paths"].as_array().unwrap().len() > 1);
    assert_eq!(
        paths["rechecked"],
        json!([{"base": {"Absolute": Demo::POINTER_ROOT}, "offsets": Demo::POINTER_OFFSETS}])
    );
    let exported = temp.path().join("copied.CT");
    success(
        cli()
            .args(["table", "export"])
            .arg(&table)
            .arg("--out")
            .arg(&exported),
    );
    let copied = success(
        cli()
            .args(["table", "watch"])
            .arg(&relocated)
            .arg(&exported)
            .args(["--base", "10000000"]),
    );
    assert_eq!(resolved["entries"], copied["entries"]);
}

#[test]
fn cooperative_host_accepts_edits_and_reports_conflicts() {
    let directory = tempfile::tempdir().unwrap();
    let endpoint = directory.path().join("练习.ce-debug");
    let mut host = Host(
        cli()
            .args(["demo", "--serve"])
            .arg(&endpoint)
            .args(["--serve-for-ms", "12000"])
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    let start = Instant::now();
    while !endpoint.exists() {
        assert!(host.0.try_wait().unwrap().is_none(), "练习主机提前退出");
        assert!(start.elapsed() < Duration::from_secs(5), "练习主机发布超时");
        thread::sleep(Duration::from_millis(10));
    }
    let before = success(
        cli()
            .args(["live", "read"])
            .arg(&endpoint)
            .args(["--address", "100001A0"]),
    );
    assert_eq!(before["value"], "100");
    let generation = before["generation"].to_string();
    let edited = success(cli().args(["live", "edit"]).arg(&endpoint).args([
        "100001A0",
        "1000",
        "--generation",
        &generation,
    ]));
    assert_eq!(edited["accepted"], true);
    let after = success(
        cli()
            .args(["live", "read"])
            .arg(&endpoint)
            .args(["--address", "100001A0"]),
    );
    assert_eq!(after["value"], "1000");
    assert_eq!(edited["request_id"], after["receipt"]["request_id"]);
    let stale = failure(cli().args(["live", "edit"]).arg(&endpoint).args([
        "100001A0",
        "10",
        "--generation",
        &generation,
    ]));
    assert!(stale["error"].as_str().unwrap().contains("版本已变化"));
    let readonly = failure(
        cli()
            .args(["live", "edit"])
            .arg(&endpoint)
            .args(["10000040", "1"]),
    );
    assert!(readonly["error"].as_str().unwrap().contains("主机批准"));

    let unrelated = directory.path().join("untrusted.bin");
    let original = vec![0xAA; 4096];
    fs::write(&unrelated, &original).unwrap();
    failure(
        cli()
            .args(["live", "edit"])
            .arg(&unrelated)
            .args(["100001A0", "1"]),
    );
    assert_eq!(fs::read(unrelated).unwrap(), original);
}

struct Host(Child);

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn scan_session_can_resume_in_a_fresh_process() {
    let directory = tempfile::tempdir().unwrap();
    generate(directory.path());
    let initial = directory.path().join("initial.bin");
    let damaged = directory.path().join("damaged.bin");
    let saved = directory.path().join("first.cescan");
    let resumed = directory.path().join("second.cescan");
    let first = success(
        cli()
            .arg("scan")
            .arg(&initial)
            .args([
                "--base",
                "10000000",
                "--type",
                "u32",
                "--value",
                "100",
                "--align",
                "4",
                "--save-session",
            ])
            .arg(&saved),
    );
    assert_eq!(first["count"], 6);
    assert!(saved.exists());
    fs::remove_file(initial).unwrap();
    let second = success(
        cli()
            .args(["scan", "--resume"])
            .arg(&saved)
            .arg("--next")
            .arg(damaged)
            .args([
                "decreased-by",
                "--next-value",
                "1=27",
                "--reference",
                "first",
                "--save-session",
            ])
            .arg(&resumed),
    );
    assert_eq!(second["rounds"][1]["round"], 2);
    assert_eq!(second["count"], 1);
    assert_eq!(second["results"][0]["address"], Demo::HEALTH);
    let read = success(cli().args(["scan", "--resume"]).arg(&resumed));
    assert_eq!(read["results"], second["results"]);
    let original = fs::read(&saved).unwrap();
    failure(
        cli()
            .args(["scan", "--resume"])
            .arg(&resumed)
            .arg("--save-session")
            .arg(&saved),
    );
    assert_eq!(original, fs::read(&saved).unwrap());
}

#[test]
fn mixed_numeric_results_keep_types_after_resuming() {
    let directory = tempfile::tempdir().unwrap();
    let initial = directory.path().join("numeric.bin");
    let changed = directory.path().join("numeric-changed.bin");
    let saved = directory.path().join("numeric.cescan");
    let saved_again = directory.path().join("numeric-changed.cescan");
    let sample = |integer: u64, float: f32, double: f64| {
        let mut bytes = [0; 24];
        bytes[0..8].copy_from_slice(&integer.to_le_bytes());
        bytes[8..12].copy_from_slice(&float.to_le_bytes());
        bytes[16..24].copy_from_slice(&double.to_le_bytes());
        bytes
    };
    fs::write(&initial, sample(100, 100.0, 100.0)).unwrap();
    fs::write(&changed, sample(73, 73.0, 73.0)).unwrap();
    let first = success(
        cli()
            .arg("scan")
            .arg(&initial)
            .args([
                "--type",
                "all",
                "--value",
                "100",
                "--align",
                "8",
                "--save-session",
            ])
            .arg(&saved),
    );
    assert_eq!(first["type"], "all");
    assert_eq!(first["count"], 6);
    let second = success(
        cli()
            .args(["scan", "--resume"])
            .arg(&saved)
            .arg("--next")
            .arg(&changed)
            .args(["exact", "--next-value", "1=73", "--save-session"])
            .arg(&saved_again),
    );
    assert_eq!(second["count"], 6);
    assert!(second["width"].is_null());
    let expected = [
        ("u8", 0, 1),
        ("u16", 0, 2),
        ("u32", 0, 4),
        ("u64", 0, 8),
        ("f32", 8, 4),
        ("f64", 16, 8),
    ];
    for (row, (kind, address, width)) in second["results"].as_array().unwrap().iter().zip(expected)
    {
        assert_eq!(row["type"], kind);
        assert_eq!(row["address"], address);
        assert_eq!(row["width"], width);
        assert_eq!(row["value"], "73");
    }
    let read = success(cli().args(["scan", "--resume"]).arg(&saved_again));
    assert_eq!(read["results"], second["results"]);
}

#[test]
fn analysis_reads_instructions_and_typed_structure() {
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("instructions.bin");
    fs::write(&input, [0x90, 0xC3, 0x2A, 0x00]).unwrap();
    let disassembly = success(cli().args(["analyze", "disassemble"]).arg(&input).args([
        "2000",
        "--base",
        "2000",
        "--bytes",
        "2",
        "--instructions",
        "2",
    ]));
    assert_eq!(disassembly["instructions"][0]["text"], "nop");
    assert_eq!(disassembly["instructions"][1]["text"], "ret");
    let structure = success(cli().args(["analyze", "structure"]).arg(&input).args([
        "2000",
        "--base",
        "2000",
        "--field",
        "编号:2:u16",
    ]));
    assert_eq!(structure["fields"][0]["address"], 0x2002);
    assert_eq!(structure["fields"][0]["value"], "42");
    let binary = success(cli().args(["analyze", "binary", env!("CARGO_BIN_EXE_ce-cli")]));
    assert!(!binary["sections"].as_array().unwrap().is_empty());
}

#[test]
fn plain_output_escapes_control_characters_and_json_preserves_text() {
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("text.bin");
    let value = "甲\t\u{1b}\u{85}乙";
    fs::write(&input, value).unwrap();
    let width = value.len().to_string();
    let plain = Command::new(env!("CARGO_BIN_EXE_ce-cli"))
        .arg("dump")
        .arg(&input)
        .args(["0", "--type", "utf8", "--len", &width])
        .output()
        .unwrap();
    assert!(plain.status.success());
    let text = String::from_utf8(plain.stdout).unwrap();
    assert!(text.contains("甲\\t\\u{1b}\\u{85}乙"));
    assert!(!text.contains('\u{1b}'));
    let structured = success(
        cli()
            .arg("dump")
            .arg(&input)
            .args(["0", "--type", "utf8", "--len", &width]),
    );
    assert_eq!(structured["results"][0]["value"], value);
}

#[test]
fn lists_and_reads_layouts_from_csx_and_ct() {
    let directory = tempfile::tempdir().unwrap();
    let image = directory.path().join("layout-values.bin");
    let csx = directory.path().join("layouts.CSX");
    let ct = directory.path().join("layouts.CT");
    let layouts = r#"
<Structures>
  <Structure Name="角色"><Elements>
    <Element Offset="-4" Vartype="4 Bytes" Bytesize="4" DisplayMethod="signed integer" Description="生命值"/>
    <Element Offset="0" Vartype="Custom" Bytesize="2" Description="跳过的字段"/>
  </Elements></Structure>
  <Structure Name="备选"><Elements>
    <Element Offset="0" Vartype="2 Bytes" Bytesize="2" Description="编号"/>
  </Elements></Structure>
</Structures>"#;
    fs::write(&csx, layouts).unwrap();
    fs::write(
        &ct,
        format!(
            r#"<CheatTable CheatEngineTableVersion="45"><CheatEntries/>{layouts}</CheatTable>"#
        ),
    )
    .unwrap();
    fs::write(&image, [0xF6, 0xFF, 0xFF, 0xFF, 7, 0]).unwrap();
    for layout in [&csx, &ct] {
        let index = success(cli().args(["analyze", "layouts"]).arg(layout));
        assert_eq!(index["layouts"].as_array().unwrap().len(), 2);
        assert_eq!(index["layouts"][0]["index"], 1);
        assert_eq!(index["layouts"][0]["name"], "角色");
        assert_eq!(index["layouts"][0]["fields"][0]["type"], "i32");
        assert_eq!(index["layouts"][0]["fields"][0]["offset"], -4);
        assert!(!index["warnings"].as_array().unwrap().is_empty());
        failure(
            cli()
                .args(["analyze", "structure"])
                .arg(&image)
                .args(["2004", "--base", "2000", "--layout"])
                .arg(layout),
        );
        let inspected = success(
            cli()
                .args(["analyze", "structure"])
                .arg(&image)
                .args(["2004", "--base", "2000", "--layout-index", "1", "--layout"])
                .arg(layout),
        );
        assert_eq!(inspected["layout"], "角色");
        assert_eq!(inspected["fields"][0]["type"], "i32");
        assert_eq!(inspected["fields"][0]["value"], "-10");
        assert_eq!(inspected["fields"][0]["address"], 0x2000);
        assert!(!inspected["warnings"].as_array().unwrap().is_empty());
    }
}

#[test]
fn wide_scan_and_table_values_use_bounded_previews() {
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("large-fields.bin");
    let table = directory.path().join("large-fields.CT");
    fs::write(&input, [0_u8; 2048]).unwrap();
    fs::write(&table, r#"<CheatTable CheatEngineTableVersion="45"><CheatEntries><CheatEntry><ID>1</ID><VariableType>Array of byte</VariableType><ByteLength>512</ByteLength><Address>0</Address></CheatEntry></CheatEntries></CheatTable>"#).unwrap();
    let scan = success(cli().arg("scan").arg(&input).args([
        "--mode", "unknown", "--type", "bytes", "--len", "512", "--limit", "50",
    ]));
    assert!(scan["count"].as_u64().unwrap() > 50);
    assert_eq!(scan["truncated"], true);
    let rows = scan["results"].as_array().unwrap();
    assert_eq!(rows.len(), 50);
    for row in rows {
        assert_eq!(row["value_truncated"], true);
        assert!(row["value"].as_str().unwrap().len() < 400);
    }
    let watched = success(cli().args(["table", "watch"]).arg(&input).arg(&table));
    assert_eq!(watched["entries"][0]["value"], rows[0]["value"]);
    assert_eq!(watched["entries"][0]["value_truncated"], true);
}
