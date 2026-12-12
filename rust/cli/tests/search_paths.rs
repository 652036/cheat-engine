//! File format boundaries must survive aliases and explicit overwrite flags.
use ce_core::{Demo, LiveClient, LiveHost, Table, same_destination};
use std::{fs, path::Path, process::Command};

fn cli(dir: &Path, args: &[&str], expected_error: Option<&str>) {
    let result = Command::new(env!("CARGO_BIN_EXE_ce-cli"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert_eq!(
        result.status.success(),
        expected_error.is_none(),
        "{args:?}: {stderr}"
    );
    if let Some(text) = expected_error {
        assert!(stderr.contains(text), "{args:?}: {stderr}");
    }
}

#[test]
fn ct_edits_and_freezes_only_replace_snapshot_outputs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    Demo::new().unwrap().write(root).unwrap();
    fs::create_dir(root.join("alias")).unwrap();
    let table = root.join("tutorial.CT");
    let original = fs::read_to_string(&table)
        .unwrap()
        .replace("</CheatTable>", "<ExtraData>keep</ExtraData></CheatTable>");
    fs::write(&table, &original).unwrap();
    assert!(!Table::load(&table).unwrap().warnings.is_empty());
    let aliases = vec!["tutorial.CT", "./tutorial.CT", "alias/../tutorial.CT"];
    #[cfg(unix)]
    let aliases = {
        let mut aliases = aliases;
        std::os::unix::fs::symlink(&table, root.join("alias/link.CT")).unwrap();
        fs::hard_link(&table, root.join("alias/hard.CT")).unwrap();
        aliases.extend(["alias/link.CT", "alias/hard.CT"]);
        aliases
    };
    for path in aliases {
        assert!(same_destination(&table, &root.join(path)).unwrap());
        for command in ["edit", "freeze"] {
            cli(
                root,
                &[
                    "table",
                    command,
                    "initial.bin",
                    "tutorial.CT",
                    "1",
                    "1234",
                    "--base",
                    "10000000",
                    "--out",
                    path,
                    "--overwrite",
                ],
                Some("源 CT"),
            );
        }
        cli(
            root,
            &[
                "records",
                "write",
                "initial.bin",
                "tutorial.CT",
                "--set",
                "1=1234",
                "--base",
                "10000000",
                "--out",
                path,
                "--overwrite",
            ],
            Some("源 CT"),
        );
        assert_eq!(fs::read_to_string(root.join(path)).unwrap(), original);
    }
    cli(
        root,
        &[
            "table",
            "edit",
            "initial.bin",
            "tutorial.CT",
            "1",
            "1234",
            "--base",
            "10000000",
            "--out",
            "initial.bin",
            "--overwrite",
        ],
        None,
    );
    assert_eq!(
        &fs::read(root.join("initial.bin")).unwrap()[0x1a0..0x1a4],
        1234u32.to_le_bytes()
    );
    assert_eq!(fs::read_to_string(table).unwrap(), original);
}

#[test]
fn exporting_a_cooperative_read_never_replaces_the_endpoint() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let endpoint = root.join("host.cebuf");
    let demo = Demo::new().unwrap();
    let _host =
        LiveHost::create(&endpoint, demo.initial().clone(), Demo::writable_ranges()).unwrap();
    let before = fs::read(&endpoint).unwrap();
    cli(
        root,
        &[
            "live",
            "read",
            "host.cebuf",
            "--out",
            "./host.cebuf",
            "--overwrite",
        ],
        Some("协作缓冲区文件"),
    );
    assert_eq!(fs::read(&endpoint).unwrap(), before);
    assert!(LiveClient::connect_snapshot(&endpoint).is_ok());
    cli(
        root,
        &["live", "read", "host.cebuf", "--out", "copy.bin"],
        None,
    );
    assert_eq!(
        fs::read(root.join("copy.bin")).unwrap(),
        demo.initial().bytes()
    );
}

#[test]
fn all_scan_inputs_are_protected_from_cross_format_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let demo = Demo::new().unwrap();
    demo.write(root).unwrap();
    fs::create_dir(root.join("alias")).unwrap();
    let first = ["scan", "initial.bin", "--value", "100"];
    let next = ["--next", "damaged.bin", "changed"];
    for (extra, output) in [
        (vec![], "./initial.bin"),
        (next.to_vec(), "alias/../damaged.bin"),
        (
            [next.as_slice(), &["--reference", "relocated.bin"]].concat(),
            "./relocated.bin",
        ),
        (
            [next.as_slice(), &["--reference-at", "1=relocated.bin"]].concat(),
            "relocated.bin",
        ),
        (
            vec!["--apply-to", "relocated.bin"],
            "alias/../relocated.bin",
        ),
        (
            vec![
                "--rows",
                "1",
                "--restore",
                "damaged.bin",
                "--out",
                "staged.bin",
            ],
            "./damaged.bin",
        ),
        (
            vec![
                "--save-reference",
                "baseline.bin",
                "--export-reference",
                "relocated.bin",
            ],
            "./relocated.bin",
        ),
    ] {
        for (save, overwrite) in [
            ("--save-workspace", "--overwrite-workspace"),
            ("--save-session", "--overwrite-session"),
            ("--export-csv", "--overwrite-csv"),
        ] {
            let args = [
                first.as_slice(),
                extra.as_slice(),
                &[save, output, overwrite],
            ]
            .concat();
            cli(root, &args, Some("其他格式覆盖输入文件"));
            assert!(!root.join("staged.bin").exists());
            assert!(!root.join("baseline.bin").exists());
        }
    }
    cli(
        root,
        &[
            "scan",
            "initial.bin",
            "--value",
            "100",
            "--dump-region",
            "0",
            "--rows",
            "1",
            "--batch-value",
            "1",
            "--out",
            "./initial.bin",
            "--overwrite",
        ],
        Some("其他格式覆盖输入文件"),
    );
    for output in ["initial.bin", "./relocated.bin"] {
        cli(
            root,
            &[
                "pointers",
                "initial.bin",
                "100001A0",
                "--base",
                "10000000",
                "--recheck",
                "relocated.bin",
                "--recheck-target",
                "10000980",
                "--save-paths",
                output,
                "--overwrite-paths",
            ],
            Some("指针结果覆盖"),
        );
    }
    for (name, image) in [
        ("initial.bin", demo.initial()),
        ("damaged.bin", demo.damaged()),
        ("relocated.bin", demo.relocated()),
    ] {
        assert_eq!(fs::read(root.join(name)).unwrap(), image.bytes());
    }
    assert!(same_destination(&root.join("out.bin"), &root.join("alias/../out.bin")).unwrap());
    cli(
        root,
        &[
            "scan",
            "initial.bin",
            "--value",
            "100",
            "--save-session",
            "saved.cescan",
            "--save-workspace",
            "saved.cework",
        ],
        None,
    );
    for (open, save, overwrite, file) in [
        (
            "--resume",
            "--save-session",
            "--overwrite-session",
            "saved.cescan",
        ),
        (
            "--workspace",
            "--save-workspace",
            "--overwrite-workspace",
            "saved.cework",
        ),
    ] {
        cli(
            root,
            &[
                "scan",
                open,
                file,
                "--next",
                "damaged.bin",
                "changed",
                save,
                file,
                overwrite,
            ],
            None,
        );
        cli(root, &["scan", open, file], None);
    }
}

#[test]
fn watch_preview_size_never_bypasses_an_unresolved_type() {
    let dir = tempfile::tempdir().unwrap();
    Demo::new().unwrap().write(dir.path()).unwrap();
    let mut xml = String::from("<CheatTable CheatEngineTableVersion=\"45\"><CheatEntries>");
    for length in [128, 129] {
        xml.push_str(&format!("<CheatEntry><ID>{length}</ID><Address>100001A0</Address>
            <VariableType>String</VariableType><Length>{length}</Length>
            <Unicode>0</Unicode><CodePage>1</CodePage><ZeroTerminate>0</ZeroTerminate></CheatEntry>"));
    }
    xml.push_str("</CheatEntries></CheatTable>");
    fs::write(dir.path().join("unknown.CT"), xml).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ce-cli"))
        .current_dir(dir.path())
        .args([
            "--json",
            "table",
            "watch",
            "initial.bin",
            "unknown.CT",
            "--base",
            "10000000",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let entries = json["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    for entry in entries {
        assert!(entry["error"].as_str().unwrap().contains("代码页"));
        assert!(entry["value"].is_null());
        assert_eq!(entry["value_truncated"], false);
    }
}

#[test]
fn timed_demo_retires_to_a_read_only_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    cli(
        root,
        &[
            "demo",
            "--serve",
            "practice.ce-debug",
            "--serve-for-ms",
            "80",
            "--start-damaged",
        ],
        None,
    );
    let path = root.join("practice.ce-debug");
    let retired = fs::read(&path).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_ce-cli"))
        .current_dir(root)
        .args([
            "--json",
            "live",
            "read",
            "practice.ce-debug",
            "--address",
            "100001A0",
            "--out",
            "saved.bin",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["can_submit"], false);
    assert_eq!(json["writable"], serde_json::json!([]));
    assert_eq!(json["value"], "73");
    assert_eq!(
        fs::read(root.join("saved.bin")).unwrap(),
        Demo::new().unwrap().damaged().bytes()
    );
    cli(
        root,
        &[
            "live",
            "edit",
            "practice.ce-debug",
            "100001A0",
            "1000",
            "--wait-ms",
            "0",
        ],
        Some("主机批准"),
    );
    assert_eq!(fs::read(path).unwrap(), retired);
}
