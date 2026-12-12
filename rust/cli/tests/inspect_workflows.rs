//! Exercise full CLI parsing and output with self-contained inert byte fixtures.

use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn invoke(dir: &Path, args: &[&str], success: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_ce-cli"))
        .arg("--json")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert_eq!(
        output.status.success(),
        success,
        "{args:?}: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let bytes = if success {
        &output.stdout
    } else {
        &output.stderr
    };
    serde_json::from_slice(bytes)
        .unwrap_or_else(|error| panic!("{args:?}: {error} {}", String::from_utf8_lossy(bytes)))
}

fn inspect(dir: &Path, args: &[&str]) -> Value {
    let mut command = vec!["inspect"];
    command.extend(args);
    invoke(dir, &command, true)
}

fn put<const N: usize>(bytes: &mut [u8], offset: usize, value: [u8; N]) {
    bytes[offset..offset + N].copy_from_slice(&value);
}

#[test]
fn two_memory_regions_extract_without_overwriting_and_reach_the_scanner() {
    let workspace = tempfile::tempdir().unwrap();
    let dir = workspace.path();
    let mut data = vec![0; 96];
    put(&mut data, 0, *b"MDMP");
    for (offset, n) in [
        (4, 0xa793_u32),
        (8, 1),
        (12, 32),
        (32, 5),
        (36, 36),
        (40, 44),
        (44, 2),
        (48, 0x2000),
        (56, 4),
        (60, 80),
        (64, 0x5000),
        (72, 12),
        (76, 84),
        (88, 500),
    ] {
        put(&mut data, offset, n.to_le_bytes());
    }
    fs::write(dir.join("两段.dmp"), &data).unwrap();
    let all = inspect(dir, &["scan", "两段.dmp", "500", "--all", "--align", "4"]);
    assert_eq!(all["count"], 1);
    assert_eq!(all["regions_scanned"], 2);
    assert_eq!(all["results"][0]["region"], 1);
    assert_eq!(all["results"][0]["address"], 0x5004);
    let one = inspect(dir, &["scan", "两段.dmp", "500", "--region", "0"]);
    assert_eq!(one["count"], 0);
    let bounded = inspect(
        dir,
        &[
            "scan",
            "两段.dmp",
            "00",
            "--type",
            "bytes",
            "--region",
            "0,1",
            "--start",
            "5000",
            "--end",
            "5003",
            "--limit",
            "1",
        ],
    );
    assert_eq!(bounded["count"], 4);
    assert_eq!(bounded["truncated"], true);
    assert_eq!(bounded["results"].as_array().unwrap().len(), 1);
    let list = inspect(dir, &["regions", "两段.dmp"]);
    assert_eq!(list["kind"], "Minidump");
    assert_eq!(list["regions"][1]["base"], 0x5000);
    let args = [
        "extract",
        "两段.dmp",
        "1",
        "--offset",
        "4",
        "--length",
        "4",
        "--out",
        "提取.bin",
    ];
    let extracted = inspect(dir, &args);
    assert_eq!(extracted["base"], 0x5004);
    assert_eq!(
        fs::read(dir.join("提取.bin")).unwrap(),
        500u32.to_le_bytes()
    );
    let scan = invoke(
        dir,
        &[
            "scan",
            "两段.dmp",
            "--dump-region",
            "1",
            "--dump-offset",
            "4",
            "--dump-len",
            "4",
            "--value",
            "500",
        ],
        true,
    );
    assert_eq!(scan["count"], 1);
    assert_eq!(scan["results"][0]["address"], 0x5004);
    fs::write(dir.join("提取.bin"), b"keep").unwrap();
    let mut again = vec!["inspect"];
    again.extend(args);
    invoke(dir, &again, false);
    assert_eq!(fs::read(dir.join("提取.bin")).unwrap(), b"keep");
    invoke(
        dir,
        &[
            "inspect",
            "extract",
            "两段.dmp",
            "1",
            "--offset",
            "B",
            "--length",
            "2",
            "--out",
            "越界.bin",
        ],
        false,
    );
    assert!(!dir.join("越界.bin").exists());
    assert_eq!(fs::read(dir.join("两段.dmp")).unwrap(), data);
}

#[test]
fn compare_two_structures_then_reopen_the_saved_csx() {
    let workspace = tempfile::tempdir().unwrap();
    let dir = workspace.path();
    let mut sample = Vec::new();
    for number in [100_u32, 50, 97, 50] {
        sample.extend(number.to_le_bytes());
    }
    fs::write(dir.join("s.bin"), sample).unwrap();
    let guessed = inspect(
        dir,
        &[
            "compare",
            "s.bin",
            "--base",
            "2000",
            "--at",
            "2000,2008",
            "--length",
            "8",
            "--save-layout",
            "fields.csx",
        ],
    );
    assert_eq!(guessed["field_count"], 2);
    assert_eq!(guessed["inferred"], true);
    assert_eq!(guessed["fields"][0]["state"], "Different");
    assert_eq!(guessed["fields"][1]["state"], "Same");
    let saved = inspect(
        dir,
        &[
            "compare",
            "s.bin",
            "--at",
            "0",
            "--at",
            "8",
            "--layout",
            "fields.csx",
            "--changed",
        ],
    );
    assert_eq!(saved["inferred"], false);
    assert_eq!(saved["fields"].as_array().unwrap().len(), 1);
    assert_eq!(saved["fields"][0]["samples"][0]["value"], "100");
    assert_eq!(saved["fields"][0]["samples"][1]["value"], "97");
    invoke(
        dir,
        &[
            "inspect",
            "compare",
            "s.bin",
            "--at",
            "0",
            "--layout",
            "fields.csx",
            "--layout-index",
            "2",
        ],
        false,
    );
}

#[test]
fn find_honors_reverse_wrap_case_and_contiguous_difference_limits() {
    let workspace = tempfile::tempdir().unwrap();
    let dir = workspace.path();
    fs::write(dir.join("a.bin"), b"Ab!aB").unwrap();
    fs::write(dir.join("b.bin"), b"CD!aE").unwrap();
    let found = inspect(
        dir,
        &[
            "find",
            "a.bin",
            "ab",
            "--type",
            "utf8",
            "--from",
            "0",
            "--backwards",
            "--ignore-case",
            "--skip-current",
            "--wrap",
        ],
    );
    assert_eq!(found["match"]["address"], 3);
    assert_eq!(found["match"]["wrapped"], true);
    let found = inspect(dir, &["find", "a.bin", "?? 4?", "--base", "400"]);
    assert_eq!(found["match"]["address"], 0x403);
    let missing = inspect(dir, &["find", "a.bin", "aa aa"]);
    assert!(missing["match"].is_null());
    let diff = inspect(
        dir,
        &["diff", "a.bin", "b.bin", "--base", "800", "--limit", "1"],
    );
    assert_eq!(diff["bytes_changed"], 3);
    assert_eq!(diff["total_runs"], 2);
    assert_eq!(diff["runs"][0]["address"], 0x800);
    assert_eq!(diff["runs"][0]["length"], 2);
}

#[test]
fn map_and_export_an_elf_section_at_its_virtual_base() {
    let workspace = tempfile::tempdir().unwrap();
    let dir = workspace.path();
    let mut object = vec![0; 0x140];
    put(&mut object, 0, *b"\x7FELF\x02\x01\x01");
    for (offset, n) in [
        (16, 1_u16),
        (18, 62),
        (20, 1),
        (40, 0x80),
        (52, 64),
        (58, 64),
        (60, 3),
        (62, 2),
        (0xc0, 1),
        (0xc4, 1),
        (0xc8, 6),
        (0xd0, 0x1010),
        (0xd8, 0x40),
        (0xe0, 2),
        (0xf0, 1),
        (0x100, 7),
        (0x104, 3),
        (0x118, 0x48),
        (0x120, 17),
        (0x130, 1),
    ] {
        put(&mut object, offset, n.to_le_bytes());
    }
    put(&mut object, 0x40, [0x90, 0xc3]);
    put(&mut object, 0x48, *b"\0.text\0.shstrtab\0");
    fs::write(dir.join("file.o"), object).unwrap();
    let symbols = inspect(dir, &["symbols", "file.o", "--limit", "3"]);
    assert_eq!(symbols["matched"], 0);
    let mapped = inspect(dir, &["map", "file.o", "--offset", "41"]);
    assert_eq!(mapped["address"], 0x1011);
    let reversed = inspect(dir, &["map", "file.o", "--address", "1011"]);
    assert_eq!(mapped, reversed);
    let section = inspect(
        dir,
        &["section", "file.o", "--name", ".text", "--out", "bytes.bin"],
    );
    assert_eq!(section["base"], 0x1010);
    assert_eq!(fs::read(dir.join("bytes.bin")).unwrap(), [0x90, 0xc3]);
    invoke(
        dir,
        &[
            "inspect", "section", "file.o", "--index", "777", "--out", "none.bin",
        ],
        false,
    );
    assert!(!dir.join("none.bin").exists());
}

#[test]
fn explicit_nested_path_keeps_all_layouts_and_never_saves_a_failed_expansion() {
    let workspace = tempfile::tempdir().unwrap();
    let dir = workspace.path();
    let mut data = vec![0; 48];
    put(&mut data, 0, 0x1014_u32.to_le_bytes());
    put(&mut data, 4, 0x1024_u32.to_le_bytes());
    put(&mut data, 24, 75_u32.to_le_bytes());
    put(&mut data, 40, 45_u32.to_le_bytes());
    fs::write(dir.join("s.bin"), data).unwrap();
    fs::write(dir.join("root.csx"),r#"<Structures>
        <Structure Name="Root"><Elements><Element Offset="0" Vartype="Pointer" Bytesize="4" ChildStruct="Outer" ChildStructStart="4"/></Elements></Structure>
        <Structure Name="Outer"><Elements><Element Offset="8" Vartype="Pointer" Bytesize="4" Nested="1"><Structure Name="Leaf"><Elements>
            <Element Description="score" Offset="0" Vartype="4 Bytes" Bytesize="4"/>
        </Elements></Structure></Element></Elements></Structure>
        </Structures>"#).unwrap();
    let args = [
        "compare",
        "s.bin",
        "--base",
        "1000",
        "--at",
        "1000,1004",
        "--layout",
        "root.csx",
        "--layout-index",
        "1",
    ];
    let parent = inspect(dir, &args);
    assert_eq!(parent["name"], "Root");
    assert_eq!(parent["fields"][0]["reference"]["child_start"], 4);
    assert_eq!(parent["fields"][0]["reference"]["target"], "Outer");
    let child = inspect(
        dir,
        &[
            &args[..],
            &["--expand", "1,1", "--changed", "--save-layout", "saved.csx"],
        ]
        .concat(),
    );
    assert_eq!(child["name"], "Leaf");
    assert_eq!(child["layout_count"], 2);
    assert_eq!(child["samples"], serde_json::json!([0x1018, 0x1028]));
    assert_eq!(child["fields"][0]["samples"][0]["value"], "75");
    assert_eq!(child["fields"][0]["samples"][1]["value"], "45");
    let recovered = ce_core::StructureLayout::load(&dir.join("saved.csx")).unwrap();
    assert_eq!(
        recovered,
        ce_core::StructureLayout::load(&dir.join("root.csx")).unwrap()
    );
    for bad in ["0", "2", "1,1,1"] {
        let args = [
            &["inspect"][..],
            &args[..],
            &["--expand", bad, "--save-layout", "invalid.csx"],
        ]
        .concat();
        let result = Command::new(env!("CARGO_BIN_EXE_ce-cli"))
            .args(&args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert!(!dir.join("invalid.csx").exists());
    }
}
