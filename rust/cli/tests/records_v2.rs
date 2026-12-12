use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn run(directory: &Path, args: &[&str], expect_success: bool) -> Value {
    let result = Command::new(env!("CARGO_BIN_EXE_ce-cli"))
        .current_dir(directory)
        .args(["--json", "records"])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        result.status.success(),
        expect_success,
        "{args:?}\n{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    if expect_success {
        serde_json::from_slice(&result.stdout).unwrap()
    } else {
        assert!(!String::from_utf8_lossy(&result.stderr).contains("panicked"));
        Value::Null
    }
}

#[test]
fn cli_edits_and_reorders_a_tree_then_applies_atomic_label_and_symbol_changes() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let cli = |args: &[&str]| run(dir, args, true);
    let added = cli(&[
        "add",
        "--name",
        "测试组",
        "--type",
        "group",
        "--address",
        "root",
        "--out",
        "a.CT",
    ]);
    assert_eq!(added["added"][0], 0);
    cli(&[
        "symbol",
        "a.CT",
        "root",
        "--address",
        "example.exe+8",
        "--out",
        "b.CT",
    ]);
    cli(&[
        "add",
        "--table",
        "b.CT",
        "--parent",
        "0",
        "--name",
        "状态",
        "--type",
        "u8",
        "--address",
        "+1",
        "--item",
        "0:关",
        "--item",
        "1:开",
        "--read-only",
        "--description-only",
        "--color",
        "0088FF",
        "--hotkey",
        "H=toggle",
        "--out",
        "c.CT",
    ]);
    cli(&[
        "add",
        "--table",
        "c.CT",
        "--parent",
        "0",
        "--name",
        "计数",
        "--type",
        "u8",
        "--address",
        "+2",
        "--out",
        "d.CT",
    ]);
    cli(&[
        "reorder",
        "d.CT",
        "--id",
        "2",
        "--direction",
        "up",
        "--out",
        "e.CT",
    ]);
    let list = cli(&["list", "e.CT"]);
    assert_eq!(list["total"], 3);
    assert_eq!(list["entries"][1]["id"], 2);
    assert_eq!(list["entries"][2]["parent"], 0);
    assert_eq!(
        list["entries"][2]["metadata"]["dropdown"]["read_only"],
        true
    );
    assert_eq!(list["entries"][2]["metadata"]["hotkeys"][0]["keys"][2], 72);
    assert_eq!(list["entries"][2]["metadata"]["color"], 0x0088FF);
    assert_eq!(list["symbols"]["root"], "\"example.exe\"+8");
    cli(&["copy", "e.CT", "--id", "0,1", "--out", "f.CT"]);
    cli(&[
        "edit", "f.CT", "2", "--name", "代币", "--hex", "--out", "g.CT",
    ]);
    let list = cli(&["list", "g.CT", "--find", "代币"]);
    assert_eq!(list["total"], 1);
    assert_eq!(list["entries"][0]["hex"], true);
    fs::write(dir.join("before.bin"), [0; 16]).unwrap();
    let resolved = cli(&[
        "resolve",
        "before.bin",
        "g.CT",
        "root+1",
        "--module",
        "Example.exe=1000",
        "--base",
        "1000",
    ]);
    assert_eq!(resolved["results"][0]["address"], "0x1009");
    cli(&[
        "write",
        "before.bin",
        "g.CT",
        "--base",
        "1000",
        "--module",
        "example.exe=1000",
        "--set",
        "1=开",
        "--set",
        "2=AB",
        "--out",
        "changed.bin",
    ]);
    assert_eq!(
        &fs::read(dir.join("changed.bin")).unwrap()[9..11],
        &[1, 0xAB]
    );
    assert_eq!(fs::read(dir.join("before.bin")).unwrap(), [0; 16]);
    run(
        dir,
        &[
            "write",
            "before.bin",
            "g.CT",
            "--base",
            "1000",
            "--module",
            "example.exe=1000",
            "--set",
            "1=2",
            "--set",
            "2=AB",
            "--out",
            "fail.bin",
        ],
        false,
    );
    assert!(!dir.join("fail.bin").exists());
    cli(&["remove", "g.CT", "--id", "1,2", "--out", "empty-group.CT"]);
    assert_eq!(cli(&["list", "empty-group.CT"])["total"], 1);
}

#[test]
fn previous_frame_restore_freeze_and_pointer_relocation_work_on_copies() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let cli = |args: &[&str]| run(dir, args, true);
    cli(&[
        "add",
        "--type",
        "i8",
        "--address",
        "[1000]+2",
        "--out",
        "pointer.CT",
    ]);
    cli(&[
        "relocate",
        "pointer.CT",
        "--id",
        "0",
        "--last-pointer",
        "--delta",
        "-1",
        "--out",
        "adjusted.CT",
    ]);
    let mut first = [0u8; 16];
    first[..4].copy_from_slice(&0x1008u32.to_le_bytes());
    first[9] = 25;
    let mut next = [0u8; 16];
    next[..4].copy_from_slice(&0x100Cu32.to_le_bytes());
    next[13] = 3;
    fs::write(dir.join("old.bin"), first).unwrap();
    fs::write(dir.join("current.bin"), next).unwrap();
    for (command, mode, target, value) in [
        ("freeze", "increase", "up.bin", 25),
        ("freeze", "decrease", "down.bin", 3),
        ("restore", "", "restored.bin", 25),
    ] {
        let mut args = vec![
            command,
            "current.bin",
            "adjusted.CT",
            "--base",
            "1000",
            "--pointer-width",
            "4",
            "--baseline",
            "old.bin",
            "--id",
            "0",
            "--out",
            target,
        ];
        if !mode.is_empty() {
            args.extend(["--mode", mode]);
        }
        cli(&args);
        let bytes = fs::read(dir.join(target)).unwrap();
        assert_eq!(bytes[13], value);
        assert_eq!(bytes[9], 0);
    }
    assert_eq!(fs::read(dir.join("current.bin")).unwrap(), next);
    run(
        dir,
        &[
            "relocate",
            "adjusted.CT",
            "--id",
            "0",
            "--delta",
            "-FFFF",
            "--out",
            "invalid.CT",
        ],
        false,
    );
    assert!(!dir.join("invalid.CT").exists());
}

#[test]
fn cli_requires_an_explicit_encoding_before_modifying_a_legacy_ct() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let xml = r#"<CheatTable CheatEngineTableVersion="45"><CheatEntries><CheatEntry>
    <ID>10</ID><Address>1000</Address><VariableType>String</VariableType><Length>4</Length>
    <Unicode>0</Unicode><CodePage>1</CodePage><ZeroTerminate>0</ZeroTerminate>
    </CheatEntry></CheatEntries></CheatTable>"#;
    fs::write(dir.join("legacy.CT"), xml).unwrap();
    fs::write(dir.join("in.bin"), [0, 0, 0xAA, 0xBB]).unwrap();
    run(
        dir,
        &[
            "write",
            "in.bin",
            "legacy.CT",
            "--base",
            "1000",
            "--set",
            "10=中",
            "--out",
            "unsafe.bin",
        ],
        false,
    );
    assert!(!dir.join("unsafe.bin").exists());
    run(
        dir,
        &[
            "edit",
            "legacy.CT",
            "10",
            "--type",
            "gbk",
            "--out",
            "named.CT",
        ],
        true,
    );
    let bytes = fs::read_to_string(dir.join("named.CT")).unwrap();
    assert!(bytes.contains("<CodePageName>gbk</CodePageName>"));
    run(
        dir,
        &[
            "write", "in.bin", "named.CT", "--base", "1000", "--set", "10=中", "--out", "ok.bin",
        ],
        true,
    );
    assert_eq!(
        fs::read(dir.join("ok.bin")).unwrap(),
        [0xD6, 0xD0, 0xAA, 0xBB]
    );
}
