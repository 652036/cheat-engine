//! Each call opens a fresh client. The target is a separate, explicitly started
//! instance of this package's own demo, including on Windows.
use ce_core::debugger::DebugClient;
use serde_json::Value;
use std::{
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const DEBUG: &str = "练习 目标.cedbg";
const DATA: &str = "练习 目标.cedbg.ce-debug";
const TRACE: &str = "步骤.cetrace";

struct Program {
    child: Child,
    dir: tempfile::TempDir,
}

impl Program {
    fn start(options: &[&str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_ce-cli"))
            .args(["--json", "debug", "demo", DEBUG, "--interval-ms", "40"])
            .args(options)
            .current_dir(dir.path())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let mut program = Self { child, dir };
        let path = program.dir.path().join(DEBUG);
        let start = Instant::now();
        loop {
            if let Ok(state) = DebugClient::connect(&path).and_then(|client| client.read())
                && state.latest().is_some()
            {
                return program;
            }
            assert!(program.child.try_wait().unwrap().is_none());
            assert!(start.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn run(&self, arguments: &[&str], ok: bool) -> Value {
        let output = Command::new(env!("CARGO_BIN_EXE_ce-cli"))
            .arg("--json")
            .args(arguments)
            .current_dir(self.dir.path())
            .output()
            .unwrap();
        assert_eq!(
            output.status.success(),
            ok,
            "{arguments:?}\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let bytes = if ok { &output.stdout } else { &output.stderr };
        serde_json::from_slice(bytes)
            .unwrap_or_else(|e| panic!("{arguments:?} - {e} - {}", String::from_utf8_lossy(bytes)))
    }

    fn ok(&self, arguments: &[&str]) -> Value {
        self.run(arguments, true)
    }

    fn reject(&self, arguments: &[&str]) {
        self.run(arguments, false);
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn step_watch_edit_and_replay_across_processes() {
    let p = Program::start(&["--duration-ms", "45000"]);
    let initial = p.ok(&["debug", "status", DEBUG]);
    assert_eq!(initial["latest"]["point"]["label"], "turn");
    assert_eq!(initial["phase"], "paused");
    assert_eq!(initial["data_endpoint"], DATA);
    assert_eq!(
        initial["latest"]["point"]["variables"][0]["value"]["value"],
        100
    );
    assert_eq!(initial["controllable"], true);
    p.reject(&["debug", "step", DEBUG, "out"]);
    p.reject(&[
        "debug",
        "wait",
        DEBUG,
        "--phase",
        "running",
        "--timeout-ms",
        "20",
    ]);
    let inner = p.ok(&["debug", "step", DEBUG]);
    assert_eq!(inner["latest"]["point"]["label"], "damage");
    assert_eq!(inner["latest"]["reason"]["mode"], "into");
    let stack = &inner["latest"]["point"]["frames"];
    assert_eq!(stack.as_array().unwrap().len(), 2);
    assert_eq!(stack[0]["function"], "take_hit");
    assert_eq!(stack[1]["function"], "run");
    p.reject(&[
        "debug",
        "resume",
        DEBUG,
        "--revision",
        &initial["revision"].to_string(),
    ]);
    let watched = p.ok(&[
        "debug",
        "watch",
        DEBUG,
        "health",
        "--condition",
        "health <= 73",
    ]);
    assert_eq!(watched["rules"][0]["id"], 1);
    p.reject(&[
        "debug",
        "watch",
        DEBUG,
        "health",
        "--condition",
        "health <= 73",
    ]);
    p.ok(&["debug", "resume", DEBUG]);
    let hit = p.ok(&["debug", "wait", DEBUG, "--after", "2"]);
    assert_eq!(hit["latest"]["reason"]["id"], 1);
    assert_eq!(hit["latest"]["point"]["label"], "applied");
    assert_eq!(hit["latest"]["point"]["variables"][0]["value"]["value"], 73);
    p.reject(&["live", "edit", DATA, "100001A1", "200", "--type", "u32"]);
    let receipt = p.ok(&["live", "edit", DATA, "100001A0", "1000", "--type", "u32"]);
    assert_eq!(receipt["accepted"], true);
    let updated = p.ok(&["debug", "wait", DEBUG, "--after", "3"]);
    assert_eq!(updated["latest"]["reason"]["event"], "updated");
    assert_eq!(
        updated["latest"]["point"]["variables"][0]["value"]["value"],
        1000
    );
    let outside = p.ok(&["debug", "step", DEBUG, "out"]);
    assert_eq!(outside["latest"]["point"]["label"], "turn_end");
    p.ok(&["debug", "remove", DEBUG, "1"]);
    let trace = p.ok(&["debug", "trace", DEBUG, "--out", TRACE]);
    assert_eq!(trace["events"].as_array().unwrap().len(), 5);
    p.reject(&["debug", "trace", DEBUG, "--out", TRACE]);
    let replay = p.ok(&["debug", "replay", TRACE, "--event", "4"]);
    assert_eq!(replay["events"][0], updated["latest"]);
    p.reject(&["debug", "replay", TRACE, "--event", "6"]);
    p.reject(&["debug", "resume", TRACE]);
    p.ok(&[
        "debug",
        "break",
        DEBUG,
        "--file",
        stack[0]["file"].as_str().unwrap(),
        "--line",
        &stack[0]["line"].to_string(),
        "--condition",
        "turn == 2",
    ]);
    p.ok(&["debug", "resume", DEBUG]);
    let second_turn = p.ok(&["debug", "wait", DEBUG, "--after", "5"]);
    assert_eq!(second_turn["latest"]["point"]["label"], "damage");
    assert_eq!(second_turn["latest"]["reason"]["id"], 2);
    let again = p.ok(&["debug", "step", DEBUG, "over"]);
    assert_eq!(
        again["latest"]["point"]["variables"][0]["value"]["value"],
        973
    );
    p.ok(&["debug", "clear", DEBUG]);
    p.ok(&["debug", "break", DEBUG, "--label", "turn"]);
    p.ok(&["debug", "resume", DEBUG]);
    let third_turn = p.ok(&["debug", "wait", DEBUG, "--after", "8"]);
    assert_eq!(third_turn["latest"]["reason"]["id"], 3);
    assert_eq!(third_turn["latest"]["point"]["label"], "turn");
    p.ok(&["debug", "clear", DEBUG]);
    let over = p.ok(&["debug", "step", DEBUG, "over"]);
    assert_eq!(over["latest"]["point"]["label"], "turn_end");
    let pace = p.ok(&["debug", "interval", DEBUG, "100"]);
    assert_eq!(pace["interval_ms"], 100);
    p.ok(&["debug", "resume", DEBUG]);
    assert_eq!(p.ok(&["debug", "pause", DEBUG])["phase"], "paused");
}

#[test]
fn observe_only_refuses_controls_and_preserves_a_finished_recording() {
    let mut p = Program::start(&["--observe-only", "--duration-ms", "1200"]);
    let status = p.ok(&["debug", "status", DEBUG]);
    assert_eq!(status["controllable"], false);
    assert_eq!(status["phase"], "running");
    p.reject(&["debug", "pause", DEBUG]);
    p.reject(&["debug", "watch", DEBUG, "health"]);
    p.reject(&["live", "edit", DATA, "100001A0", "500", "--type", "u32"]);
    let read = p.ok(&["live", "read", DATA]);
    assert!(read["writable"].as_array().unwrap().is_empty());
    let ended = p.ok(&["debug", "wait", DEBUG, "--phase", "finished"]);
    assert_eq!(ended["controllable"], false);
    assert!(p.child.wait().unwrap().success());
    assert!(ended["events"].as_u64().unwrap() > 1);
    p.ok(&["debug", "trace", DEBUG, "--out", TRACE]);
    assert!(
        p.ok(&["debug", "list", "."])["targets"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn timed_stop_unpublishes_controls_and_revokes_edits() {
    let mut p = Program::start(&["--duration-ms", "900", "--pause-timeout-ms", "250"]);
    let live = p.ok(&["live", "read", DATA]);
    assert_eq!(live["writable"][0]["length"], 4);
    let state = p.ok(&["debug", "wait", DEBUG, "--phase", "finished"]);
    assert!(p.child.wait().unwrap().success());
    assert_eq!(state["phase"], "finished");
    let trace = p.ok(&["debug", "trace", DEBUG]);
    assert_eq!(trace["events"][1]["reason"]["event"], "timeout");
    p.reject(&["debug", "resume", DEBUG]);
    let read = p.ok(&["live", "read", DATA]);
    assert!(read["writable"].as_array().unwrap().is_empty());
    p.reject(&["live", "edit", DATA, "100001A0", "900", "--type", "u32"]);
}

#[test]
fn lost_publisher_expires_without_acknowledging_controls() {
    let mut p = Program::start(&[]);
    p.child.kill().unwrap();
    p.child.wait().unwrap();
    p.reject(&["debug", "resume", DEBUG, "--timeout-ms", "60"]);
    let start = Instant::now();
    loop {
        let state = p.ok(&["debug", "status", DEBUG]);
        if state["stale"] == true {
            assert_eq!(state["phase"], "paused");
            assert_eq!(state["controllable"], false);
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(8));
        thread::sleep(Duration::from_millis(150));
    }
    assert!(
        p.ok(&["debug", "list", "."])["targets"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    p.reject(&["debug", "step", DEBUG]);
    let trace = p.ok(&["debug", "trace", DEBUG, "--out", TRACE]);
    let replay = p.ok(&["debug", "replay", TRACE]);
    assert_eq!(replay["events"], trace["events"]);
}
