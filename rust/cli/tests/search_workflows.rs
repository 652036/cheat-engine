//! End-to-end subprocess coverage of CLI options and core reader compatibility.
use ce_core::{Kind, LegacyEncoding, PointerSet, Search, SearchFamily};
use serde_json::{Value, json};
use std::{fs, process::Command};

fn run(dir: &tempfile::TempDir, args: &[&str], ok: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_ce-cli"))
        .current_dir(dir)
        .arg("--json")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        output.status.success(),
        ok,
        "{args:?} stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(if ok { &output.stdout } else { &output.stderr }).unwrap()
}

#[test]
fn named_baselines_inverse_filter_csv_and_restore_in_one_process() {
    let dir = tempfile::tempdir().unwrap();
    for (name, bytes) in [
        ("a", [1, 1, 1, 1, 2, 1]),
        ("b", [2, 3, 4, 8, 2, 2]),
        ("c", [1, 4, 6, 9, 2, 2]),
    ] {
        fs::write(dir.path().join(name), bytes).unwrap();
    }
    let values = run(
        &dir,
        &[
            "scan",
            "a",
            "--base",
            "1000",
            "--type",
            "u8",
            "--value",
            "1",
            "--remember",
            "0=初始",
            "--remember",
            "1=受伤",
            "--next",
            "b",
            "changed",
            "--next",
            "c",
            "unchanged",
            "--next-inverse",
            "2",
            "--reference-at",
            "2=@初始",
            "--exclude-rows",
            "2",
            "--rows",
            "1,3",
            "--restore",
            "@初始",
            "--out",
            "restored",
            "--export-csv",
            "out.csv",
            "--save-session",
            "filtered.cescan",
        ],
        true,
    );
    assert_eq!(values["rounds"][2]["count"], 4);
    assert_eq!(values["rounds"][2]["reference"], "@初始");
    assert_eq!(values["selected"], 2);
    assert_eq!(values["count"], 3);
    assert_eq!(values["changed"], true);
    assert_eq!(
        fs::read(dir.path().join("restored")).unwrap(),
        [1, 1, 6, 9, 2, 1]
    );
    assert_eq!(fs::read(dir.path().join("c")).unwrap(), [1, 4, 6, 9, 2, 2]);
    assert_eq!(
        fs::read_to_string(dir.path().join("out.csv"))
            .unwrap()
            .lines()
            .count(),
        3
    );
    let result = Search::load(&dir.path().join("filtered.cescan")).unwrap();
    assert_eq!(result.len(), 3);
    assert_eq!(result.image().bytes(), &[1, 4, 6, 9, 2, 2]);
    let next = run(
        &dir,
        &[
            "scan",
            "--resume",
            "filtered.cescan",
            "--next",
            "a",
            "unchanged",
            "--reference",
            "first",
        ],
        true,
    );
    assert_eq!(next["count"], 3);
}

#[test]
fn byte_bit_and_dual_encoding_sessions_reopen_from_cli() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("raw"), [0b1100_0000, 1, b'Z', b'Z', 0]).unwrap();
    let first = run(
        &dir,
        &[
            "scan",
            "raw",
            "--type",
            "bits",
            "--any-bit",
            "--decimal-bits",
            "--len",
            "3",
            "--value",
            "7",
            "--save-session",
            "bits.cescan",
        ],
        true,
    );
    assert_eq!(first["count"], 1);
    assert_eq!(first["results"][0]["bit_start"], 6);
    let next = run(
        &dir,
        &[
            "scan",
            "--resume",
            "bits.cescan",
            "--next",
            "raw",
            "exact",
            "--next-value",
            "1=111",
            "--rows",
            "1",
            "--batch-value",
            "010",
            "--out",
            "edited",
        ],
        true,
    );
    assert_eq!(next["changed"], true);
    assert_eq!(
        fs::read(dir.path().join("edited")).unwrap(),
        [0b1000_0000, 0, b'Z', b'Z', 0]
    );
    let text = run(
        &dir,
        &[
            "scan",
            "raw",
            "--type",
            "utf8",
            "--value",
            "Z",
            "--both-strings",
            "--save-session",
            "text.cescan",
        ],
        true,
    );
    assert_eq!(text["count"], 3);
    assert_eq!(text["results"][2]["type"], "utf16");
    assert_eq!(
        Search::load(&dir.path().join("text.cescan"))
            .unwrap()
            .family(),
        SearchFamily::TextEncodings
    );
    let aob = run(
        &dir,
        &[
            "scan",
            "raw",
            "--type",
            "bytes",
            "--value",
            "C? ?1 5A",
            "--inverse",
        ],
        true,
    );
    assert_eq!(aob["count"], 2);
}

#[test]
fn legacy_chinese_files_preserve_original_byte_widths() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("汉字.bin"),
        [0xFE, 0xD6, 0xD0, 0xCE, 0xC4, 0xAA],
    )
    .unwrap();
    let result = run(
        &dir,
        &[
            "scan",
            "汉字.bin",
            "--type",
            "cp936",
            "--value",
            "中文",
            "--rows",
            "1",
            "--batch-value",
            "中国",
            "--out",
            "edited",
            "--save-session",
            "gbk.cescan",
        ],
        true,
    );
    assert_eq!(result["results"][0]["value"], "中文");
    assert_eq!(result["results"][0]["width"], 4);
    assert_eq!(
        fs::read(dir.path().join("edited")).unwrap(),
        [0xFE, 0xD6, 0xD0, 0xB9, 0xFA, 0xAA]
    );
    assert_eq!(
        Search::load(&dir.path().join("gbk.cescan"))
            .unwrap()
            .family(),
        SearchFamily::Single(Kind::CodePage(LegacyEncoding::Gbk))
    );
    run(
        &dir,
        &[
            "scan",
            "--resume",
            "gbk.cescan",
            "--rows",
            "1",
            "--batch-value",
            "😀",
            "--out",
            "invalid",
        ],
        false,
    );
    assert!(!dir.path().join("invalid").exists());
}

#[test]
fn invalid_and_overlapping_batches_do_not_change_existing_output() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("raw"), [0; 8]).unwrap();
    fs::write(dir.path().join("guard"), b"unchanged").unwrap();
    for extra in [
        vec!["--rows", "1-2", "--batch-value", "1234", "--overwrite"],
        vec!["--rows", "1", "--batch-value", "42"],
        vec!["--rows", "2,100", "--batch-value", "42", "--overwrite"],
        vec!["--rows", "1", "--restore", "@missing", "--overwrite"],
        vec!["--overwrite"],
    ] {
        let mut args = vec![
            "scan", "raw", "--type", "u16", "--mode", "unknown", "--out", "guard",
        ];
        args.extend(extra);
        run(&dir, &args, false);
        assert_eq!(fs::read(dir.path().join("guard")).unwrap(), b"unchanged");
    }
}

#[test]
fn constrained_paths_save_reload_and_rebase() {
    let dir = tempfile::tempdir().unwrap();
    for (name, base) in [("one", 0x1000u64), ("two", 0x2000)] {
        let mut bytes = [0; 128];
        bytes[0..8].copy_from_slice(&(base + 0x30).to_le_bytes());
        bytes[0x20..0x28].copy_from_slice(&(base + 0x4c).to_le_bytes());
        fs::write(dir.path().join(name), bytes).unwrap();
    }
    let first = run(
        &dir,
        &[
            "pointers",
            "one",
            "1050",
            "--base",
            "1000",
            "--max-depth",
            "2",
            "--min-depth",
            "2",
            "--max-offset",
            "16",
            "--skip-null",
            "--negative-offsets",
            "--root-start",
            "1000",
            "--root-end",
            "1000",
            "--ending-offsets",
            "-10,+4",
            "--save-paths",
            "paths.ceptr",
        ],
        true,
    );
    assert_eq!(first["paths"][0]["offsets"], json!([-16, 4]));
    let loaded = PointerSet::load(&dir.path().join("paths.ceptr")).unwrap();
    assert_eq!(loaded.results.paths.len(), 1);
    let moved = run(
        &dir,
        &[
            "pointers",
            "two",
            "2050",
            "--base",
            "2000",
            "--load-paths",
            "paths.ceptr",
            "--rebase-roots",
            "--recheck",
            "one",
            "--recheck-base",
            "1000",
            "--recheck-target",
            "1050",
        ],
        true,
    );
    assert_eq!(moved["rechecked"], first["paths"]);
}

#[test]
fn minidump_segment_scan_uses_absolute_addresses_and_file_backed_range() {
    let dir = tempfile::tempdir().unwrap();
    let mut bytes = [0; 84];
    bytes[..4].copy_from_slice(b"MDMP");
    for (offset, value) in [
        (4, 0xa793u32),
        (8, 1),
        (12, 32),
        (32, 5),
        (36, 20),
        (40, 48),
        (48, 1),
        (60, 4),
        (64, 80),
    ] {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    bytes[52..60].copy_from_slice(&0x8000_1000u64.to_le_bytes());
    bytes[80..84].copy_from_slice(&[7, 7, 4, 7]);
    fs::write(dir.path().join("dump"), bytes).unwrap();
    let result = run(
        &dir,
        &[
            "scan",
            "dump",
            "--dump-region",
            "0",
            "--dump-offset",
            "1",
            "--dump-len",
            "2",
            "--type",
            "u8",
            "--value",
            "7",
        ],
        true,
    );
    assert_eq!(result["count"], 1);
    assert_eq!(result["results"][0]["address"], 0x8000_1001u64);
}

#[test]
fn portable_workspace_carries_edit_and_multiple_pages_between_invocations() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("initial"), [4, 4, 4, 1]).unwrap();
    fs::write(dir.path().join("next"), [4, 9, 8, 1]).unwrap();
    run(
        &dir,
        &[
            "scan",
            "initial",
            "--base",
            "800",
            "--type",
            "u8",
            "--value",
            "4",
            "--remember",
            "0=原始",
            "--next",
            "next",
            "changed",
            "--remember",
            "1=变化",
            "--rows",
            "1",
            "--batch-value",
            "20",
            "--out",
            "edited",
            "--save-workspace",
            "stage1.cework",
        ],
        true,
    );
    let created = run(
        &dir,
        &[
            "scan",
            "--workspace",
            "stage1.cework",
            "--new-page",
            "第二页",
            "--type",
            "u8",
            "--value",
            "20",
            "--save-workspace",
            "stage2.cework",
        ],
        true,
    );
    assert_eq!(created["count"], 1);
    assert_eq!(created["workspace"]["active"], 2);
    let listing = run(
        &dir,
        &["scan", "--workspace", "stage2.cework", "--list-pages"],
        true,
    );
    assert_eq!(listing["pages"][0]["references"], json!(["原始", "变化"]));
    assert_eq!(listing["pages"][0]["cursor"], 2);
    let reverted = run(
        &dir,
        &[
            "scan",
            "--workspace",
            "stage2.cework",
            "--page",
            "1",
            "--history",
            "1",
            "--save-workspace",
            "saved.cework",
        ],
        true,
    );
    assert_eq!(reverted["count"], 3);
    assert_eq!(reverted["results"][1]["value"], "20");
    let saved = ce_core::ScanWorkspace::load(&dir.path().join("saved.cework")).unwrap();
    assert_eq!(saved.active, 0);
    assert_eq!(saved.image.bytes(), [4, 20, 8, 1]);
    assert_eq!(saved.pages[0].cursor, 0);
    assert_eq!(saved.pages[0].history.len(), 2);
    let branched = run(
        &dir,
        &[
            "scan",
            "--workspace",
            "saved.cework",
            "--next",
            "@current",
            "changed",
            "--reference",
            "@变化",
            "--save-reference",
            "ref.bin",
            "--save-workspace",
            "branch.cework",
        ],
        true,
    );
    assert_eq!(branched["count"], 1);
    assert_eq!(branched["results"][0]["address"], 0x801);
    assert_eq!(fs::read(dir.path().join("ref.bin")).unwrap(), [4, 9, 8, 1]);
    let branch = ce_core::ScanWorkspace::load(&dir.path().join("branch.cework")).unwrap();
    assert_eq!(branch.pages[0].history.len(), 2);
    assert_eq!(branch.pages[1].name, "第二页");
    assert_eq!(branch.pages[1].result().unwrap().len(), 1);
    run(
        &dir,
        &["scan", "--workspace", "saved.cework", "--page", "0"],
        false,
    );
    run(
        &dir,
        &["scan", "--workspace", "saved.cework", "--history", "7"],
        false,
    );
}

#[test]
fn workspace_replays_unexecuted_desktop_criteria_without_implicit_changes() {
    use ce_core::{
        Query, ScanWorkspace, SearchOptions, Snapshot, WorkspaceAlignment, WorkspaceDraft,
        WorkspacePage,
    };
    let dir = tempfile::tempdir().unwrap();
    let image = Snapshot::new(
        0x1000,
        [123i32, 124, 100]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect(),
    )
    .unwrap();
    let doc = ScanWorkspace {
        image,
        active: 0,
        pages: vec![WorkspacePage {
            name: "定点草稿".into(),
            draft: WorkspaceDraft {
                query: Query {
                    kind: "i32le:2".parse().unwrap(),
                    value: "1.24".into(),
                    ..Default::default()
                },
                alignment: WorkspaceAlignment::Multiple,
                start: "$1004".into(),
                end: "100B".into(),
                options: SearchOptions {
                    inverse: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        }],
    };
    let source = dir.path().join("draft.cework");
    doc.save(&source, false).unwrap();
    let before = fs::read(&source).unwrap();
    let pages = run(
        &dir,
        &["scan", "--workspace", "draft.cework", "--list-pages"],
        true,
    );
    assert_eq!(pages["pages"][0]["history"], 0);
    let first = run(
        &dir,
        &[
            "scan",
            "--workspace",
            "draft.cework",
            "--run-draft",
            "--rows",
            "1",
            "--batch-value",
            "1.24",
            "--out",
            "edited",
            "--save-workspace",
            "first.cework",
        ],
        true,
    );
    assert_eq!(first["count"], 1);
    assert_eq!(first["results"][0]["address"], 0x1008);
    assert_eq!(first["results"][0]["value"], "1.00");
    assert_eq!(first["results"][0]["type"], "i32le:2");
    assert_eq!(fs::read(source).unwrap(), before);
    let refined = run(
        &dir,
        &[
            "scan",
            "--workspace",
            "first.cework",
            "--run-draft",
            "--save-workspace",
            "refined.cework",
        ],
        true,
    );
    assert_eq!(refined["count"], 0);
    assert_eq!(refined["workspace"]["pages"][0]["history"], 2);
    let reopened = ScanWorkspace::load(&dir.path().join("refined.cework")).unwrap();
    assert_eq!(reopened.pages[0].draft, doc.pages[0].draft);
    assert_eq!(reopened.pages[0].cursor, 1);
}

#[test]
fn workspace_keeps_comparison_bytes_distinct_from_history_and_protects_output_paths() {
    let dir = tempfile::tempdir().unwrap();
    for (path, bytes) in [
        ("initial", [2, 7, 7]),
        ("changed", [3, 7, 8]),
        ("other", [9, 7, 8]),
    ] {
        fs::write(dir.path().join(path), bytes).unwrap();
    }
    let step = run(
        &dir,
        &[
            "scan",
            "initial",
            "--type",
            "u8",
            "--mode",
            "unknown",
            "--next",
            "changed",
            "changed",
            "--reference",
            "other",
            "--save-workspace",
            "doc.cework",
            "--save-session",
            "last.cescan",
        ],
        true,
    );
    assert_eq!(step["count"], 1);
    fs::remove_file(dir.path().join("other")).unwrap();
    let repeated = run(
        &dir,
        &["scan", "--workspace", "doc.cework", "--run-draft"],
        true,
    );
    assert_eq!(
        repeated["count"], 1,
        "replay must use actual comparison even when the source is gone"
    );
    for (reference, expected) in [
        ("previous", [2, 7, 7]),
        ("compared", [9, 7, 8]),
        ("last", [3, 7, 8]),
    ] {
        let name = format!("{reference}.bin");
        run(
            &dir,
            &[
                "scan",
                "--workspace",
                "doc.cework",
                "--save-reference",
                &name,
                "--export-reference",
                reference,
            ],
            true,
        );
        assert_eq!(fs::read(dir.path().join(name)).unwrap(), expected);
    }
    let file = dir.path().join("doc.cework");
    let before = fs::read(&file).unwrap();
    let session = dir.path().join("last.cescan");
    let before_session = fs::read(&session).unwrap();
    for args in [
        vec![
            "scan",
            "--workspace",
            "doc.cework",
            "--export-csv",
            "./doc.cework",
            "--overwrite-csv",
        ],
        vec![
            "scan",
            "--resume",
            "last.cescan",
            "--save-workspace",
            "./last.cescan",
            "--overwrite-workspace",
        ],
        vec![
            "scan",
            "--workspace",
            "doc.cework",
            "--save-workspace",
            "doc.cework",
            "--overwrite-workspace",
            "--export-reference",
            "@未知",
            "--save-reference",
            "new.bin",
        ],
        vec![
            "scan",
            "--workspace",
            "doc.cework",
            "--export-csv",
            "combined",
            "--save-session",
            "./combined",
            "--overwrite-session",
        ],
    ] {
        run(&dir, &args, false);
        assert_eq!(fs::read(&file).unwrap(), before);
        assert_eq!(fs::read(&session).unwrap(), before_session);
        assert!(!dir.path().join("combined").exists());
        assert!(!dir.path().join("new.bin").exists());
    }
}
