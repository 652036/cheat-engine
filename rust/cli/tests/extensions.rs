//! Exercise the shipped executable and its data files, not internal CLI helpers.
use ce_core::Demo;
use serde_json::Value;
use std::{fs, path::Path, process::Command};
use tempfile::TempDir;

struct Session(TempDir);
impl Session {
    fn new() -> Self {
        let here = Self(tempfile::tempdir().unwrap());
        for name in [
            "tutorial.lua",
            "overview.lua",
            "pattern.lua",
            "codepages.lua",
            "records.lua",
            "tutorial.json",
            "histogram.json",
            "q16.json",
        ] {
            let source = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../examples/extensions")
                .join(name);
            fs::copy(source, here.0.path().join(name)).unwrap();
        }
        here.run(&["demo", "--out", "演示 快照"]);
        here
    }
    fn execute(&self, args: &[&str], success: bool) -> Value {
        let output = Command::new(env!("CARGO_BIN_EXE_ce-cli"))
            .arg("--json")
            .args(args)
            .current_dir(self.0.path())
            .output()
            .unwrap();
        assert_eq!(
            output.status.success(),
            success,
            "{args:?}\nstdout {}\nstderr {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        if success {
            serde_json::from_slice(&output.stdout).unwrap()
        } else {
            assert!(output.stdout.is_empty());
            let error: Value = serde_json::from_slice(&output.stderr).unwrap();
            assert!(error["error"].is_string());
            error
        }
    }
    fn run(&self, args: &[&str]) -> Value {
        self.execute(args, true)
    }
    fn reject(&self, args: &[&str]) -> Value {
        self.execute(args, false)
    }
    fn plugin(&self, args: &[&str], ok: bool) -> Value {
        let mut command = vec!["plugin", "--dir", "本地 插件"];
        command.extend_from_slice(args);
        self.execute(&command, ok)
    }
    fn save(&self, name: &str, text: &str) {
        fs::write(self.0.path().join(name), text).unwrap();
    }
    fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.0.path().join(name)).unwrap()
    }
}

const IMAGE: &str = "演示 快照/damaged.bin";

#[test]
fn all_sample_scripts_run_and_only_explicit_exports_create_files() {
    let test = Session::new();
    let original = test.read(IMAGE);
    for script in [
        "overview.lua",
        "pattern.lua",
        "codepages.lua",
        "records.lua",
    ] {
        let out = test.run(&[
            "lua",
            script,
            IMAGE,
            "--base",
            "10000000",
            "--read-only",
            "--table",
            "演示 快照/tutorial.CT",
        ]);
        assert_eq!(out["access"], "inspect");
        assert!(out["changes"].as_array().unwrap().is_empty());
        assert!(!out["rows"].as_array().unwrap().is_empty());
        if script == "records.lua" {
            assert_eq!(out["rows"][1]["address"], Demo::HEALTH);
            assert_eq!(out["rows"][1]["value"], "73");
        }
    }
    let base = ["lua", "tutorial.lua", IMAGE, "--base", "10000000"];
    let out = test.run(&base);
    assert_eq!(out["changes"].as_array().unwrap().len(), 2);
    assert!(out["output"].is_null());
    assert_eq!(out["changes"][0]["address"], Demo::HEALTH);
    assert_eq!(out["changes"][0]["before"], "49 00 00 00");
    assert_eq!(out["changes"][0]["after"], "E8 03 00 00");
    assert_eq!(test.read(IMAGE), original);
    let export = |path: &str| {
        let mut args = base.to_vec();
        args.extend(["--out", path]);
        test.execute(
            &args,
            path == "已编辑.bin" && !test.0.path().join(path).exists(),
        )
    };
    export("已编辑.bin");
    let edited = test.read("已编辑.bin");
    assert_eq!(&edited[0x1a0..0x1a4], 1000u32.to_le_bytes());
    assert_eq!(&edited[0x2b0..0x2b4], 42.5f32.to_le_bytes());
    export(IMAGE);
    export("已编辑.bin");
    assert_eq!(test.read(IMAGE), original);
    assert_eq!(test.read("已编辑.bin"), edited);
    test.reject(&[
        "lua",
        "tutorial.lua",
        IMAGE,
        "--base",
        "10000000",
        "--read-only",
    ]);
}

#[test]
fn partial_errors_and_noop_runs_do_not_export_and_module_aliases_are_rejected() {
    let test = Session::new();
    for code in [
        "writeBytes(0,42) error('abort preview')",
        "writeBytes(0,1) writeBytes(0,2)",
        "writeInteger(0,1) while true do end",
        "print('no changes')",
        "io.open('anything')",
    ] {
        test.save("故障.lua", code);
        test.reject(&["lua", "故障.lua", IMAGE, "--out", "must-not-exist.bin"]);
        assert!(!test.0.path().join("must-not-exist.bin").exists());
    }
    test.save(
        "模块.lua",
        r#"assert(pointerSize()==4) return readInteger('"demo.bin"+1A0')"#,
    );
    let out = test.run(&[
        "lua",
        "模块.lua",
        IMAGE,
        "--base",
        "10000000",
        "--pointer-width",
        "4",
        "--module",
        "demo.bin=10000000",
    ]);
    assert_eq!(out["rows"][0]["value"], "73");
    test.reject(&["lua", "模块.lua", IMAGE, "--pointer-width", "16"]);
    let duplicate = test.reject(&[
        "lua",
        "模块.lua",
        IMAGE,
        "--module",
        "demo=0",
        "--module",
        "DeMo=0",
    ]);
    assert!(duplicate["error"].as_str().unwrap().contains("重复"));
}

#[test]
fn packaged_plugins_are_inert_until_selected_and_enabled() {
    let test = Session::new();
    let list = test.plugin(&["list"], true);
    assert_eq!(list["plugins"].as_array().unwrap().len(), 0);
    assert!(!test.0.path().join("本地 插件").exists());
    for (name, id, rows) in [
        ("q16.json", "samples.q16", 16),
        ("histogram.json", "samples.histogram", 16),
        ("tutorial.json", "samples.tutorial", 2),
    ] {
        let check = test.plugin(&["check", name], true);
        assert_eq!(check["manifest"]["id"], id);
        let item = test.plugin(&["install", name], true);
        assert_eq!(item["enabled"], false);
        assert_eq!(item["status"], "installed");
        let run = ["run", id, IMAGE, "--base", "10000000"];
        test.plugin(&run, false);
        assert_eq!(
            test.plugin(&["show", id], true)["manifest"],
            check["manifest"]
        );
        test.plugin(&["enable", id], true);
        let again = test.plugin(&["install", name], true);
        assert_eq!(again["status"], "unchanged");
        assert_eq!(again["enabled"], true);
        let report = test.plugin(&run, true);
        assert_eq!(report["plugin"], id);
        assert_eq!(report["rows"].as_array().unwrap().len(), rows);
        let mut output = run.to_vec();
        output.extend(["--out", "已修改.bin"]);
        let allow = id == "samples.tutorial";
        test.plugin(&output, allow);
        assert_eq!(test.0.path().join("已修改.bin").exists(), allow);
        test.plugin(&["disable", id], true);
        test.plugin(&run, false);
        test.plugin(&["remove", id], true);
        test.plugin(&["show", id], false);
        assert!(test.0.path().join(name).exists());
    }
}

#[test]
fn pack_and_replace_always_require_a_new_decision_even_at_same_version() {
    let test = Session::new();
    test.save("local.lua", "error('runs only on request')");
    let pack = [
        "pack",
        "local.lua",
        "--id",
        "app.reader",
        "--name",
        "离线检查",
        "--description",
        "演示检查",
    ];
    let mut command = pack.to_vec();
    command.extend(["--out", "reader.json"]);
    test.plugin(&command, true);
    test.plugin(&command, false);
    test.plugin(&["install", "reader.json"], true);
    test.plugin(&["enable", "app.reader"], true);
    test.save("local.lua", "writeInteger(0,42)");
    let old = test.plugin(&["run", "app.reader", IMAGE], false);
    assert!(
        old["error"]
            .as_str()
            .unwrap()
            .contains("runs only on request")
    );
    let mut command = pack.to_vec();
    command.extend(["--preview", "--out", "writer.json"]);
    test.plugin(&command, true);
    test.plugin(&["install", "writer.json"], false);
    let new = test.plugin(&["install", "writer.json", "--replace"], true);
    assert_eq!(new["status"], "replaced");
    assert_eq!(new["enabled"], false);
    test.plugin(&["run", "app.reader", IMAGE], false);
    test.plugin(&["enable", "app.reader"], true);
    let out = test.plugin(&["run", "app.reader", IMAGE], true);
    assert_eq!(out["changes"][0]["after"], "2A 00 00 00");
    assert!(out["output"].is_null());
}
