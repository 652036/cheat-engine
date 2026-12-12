use ce_core::debugger::*;
use ce_core::{Demo, LiveClient, Patch};
use std::{
    fs,
    io::{Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

fn point(name: &str, value: i64, line: u32, depth: usize) -> Checkpoint {
    let mut point =
        Checkpoint::new(name, Frame::at("tick", "loop.rs", line)).variable("health", value);
    for _ in 1..depth {
        point = point.caller(Frame::here("caller"));
    }
    point
}

fn publish(options: HostOptions) -> (tempfile::TempDir, PathBuf, DebugHost, DebugClient) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("我的目标.cedbg");
    let host = DebugHost::publish(&path, options, None).unwrap();
    let client = DebugClient::connect(&path).unwrap();
    (directory, path, host, client)
}

fn control(host: &mut DebugHost, client: &DebugClient, command: DebugCommand) -> DebugState {
    let revision = client.read().unwrap().control_revision;
    let id = client.submit(revision, command).unwrap();
    host.poll().unwrap();
    let state = client.read().unwrap();
    let receipt = state.receipts.back().unwrap();
    assert_eq!(id, receipt.request);
    assert_eq!(receipt.rejection, None);
    state
}

#[test]
fn reports_frames_and_steps_by_published_depth() {
    let mut options = HostOptions::new("source");
    options.pause_on_entry = true;
    let (_directory, _path, mut host, client) = publish(options);
    assert_eq!(
        host.checkpoint(point("a", 100, 1, 1)).unwrap(),
        Phase::Paused
    );
    assert!(host.checkpoint(point("b", 73, 2, 2)).is_err());
    let revision = host.state().control_revision;
    client
        .submit(
            revision,
            DebugCommand::Step {
                mode: StepMode::Out,
            },
        )
        .unwrap();
    host.poll().unwrap();
    assert!(host.state().receipts.back().unwrap().rejection.is_some());
    assert_eq!(revision, host.state().control_revision);
    control(
        &mut host,
        &client,
        DebugCommand::Step {
            mode: StepMode::Into,
        },
    );
    assert_eq!(
        host.checkpoint(point("b", 100, 2, 2)).unwrap(),
        Phase::Paused
    );
    control(
        &mut host,
        &client,
        DebugCommand::Step {
            mode: StepMode::Over,
        },
    );
    assert_eq!(
        host.checkpoint(point("c", 100, 10, 3)).unwrap(),
        Phase::Running
    );
    assert_eq!(
        host.checkpoint(point("d", 100, 11, 4)).unwrap(),
        Phase::Running
    );
    assert_eq!(
        host.checkpoint(point("e", 73, 3, 2)).unwrap(),
        Phase::Paused
    );
    let state = client.read().unwrap();
    assert_eq!(
        state.latest().unwrap().reason,
        Reason::Step {
            mode: StepMode::Over
        }
    );
    assert_eq!(state.latest().unwrap().point.frames.len(), 2);
    control(
        &mut host,
        &client,
        DebugCommand::Step {
            mode: StepMode::Out,
        },
    );
    assert_eq!(
        host.checkpoint(point("f", 73, 4, 2)).unwrap(),
        Phase::Running
    );
    assert_eq!(
        host.checkpoint(point("g", 73, 5, 1)).unwrap(),
        Phase::Paused
    );
    assert_eq!(host.state().latest().unwrap().point.label, "g");
    control(&mut host, &client, DebugCommand::Resume);
    assert_eq!(
        control(&mut host, &client, DebugCommand::Pause).phase,
        Phase::Paused
    );
    assert_eq!(host.state().latest().unwrap().reason, Reason::Paused);
}

#[test]
fn breakpoint_filters_and_watchpoints_use_current_and_previous_points() {
    let (_directory, _path, mut host, client) = publish(HostOptions::new("游戏"));
    host.checkpoint(point("start", 100, 1, 1)).unwrap();
    let line = Breakpoint {
        trigger: Trigger::Line {
            file: "loop.rs".into(),
            line: 8,
        },
        condition: Some("health <= 73".parse().unwrap()),
    };
    let watch = Breakpoint {
        trigger: Trigger::Change {
            variable: "health".into(),
        },
        condition: Some("health > 500".parse().unwrap()),
    };
    for breakpoint in [line, watch] {
        control(&mut host, &client, DebugCommand::Add { breakpoint });
    }
    host.checkpoint(point("false", 99, 8, 1)).unwrap();
    host.checkpoint(point("false", 72, 7, 1)).unwrap();
    assert_eq!(
        host.checkpoint(point("true", 73, 8, 1)).unwrap(),
        Phase::Paused
    );
    assert_eq!(
        host.state().latest().unwrap().reason,
        Reason::Breakpoint { id: 1 }
    );
    control(&mut host, &client, DebugCommand::Remove { id: 1 });
    control(&mut host, &client, DebugCommand::Resume);
    assert_eq!(
        host.checkpoint(point("same", 73, 8, 1)).unwrap(),
        Phase::Running
    );
    assert_eq!(
        host.checkpoint(point("high", 1000, 8, 1)).unwrap(),
        Phase::Paused
    );
    assert_eq!(
        host.state().latest().unwrap().reason,
        Reason::Breakpoint { id: 2 }
    );
    assert!(
        control(&mut host, &client, DebugCommand::Clear)
            .rules
            .is_empty()
    );
}

#[test]
fn typed_comparison_is_exact_and_conditions_cannot_evaluate_code() {
    let point = point("check", 1, 1, 1)
        .variable("unsigned", u64::MAX)
        .variable("amt", 9_007_199_254_740_993_u64)
        .variable("float", 3.5_f64)
        .variable("neg", -3.25_f64)
        .variable("text", "a==b")
        .variable("ready", true);
    for expression in [
        "unsigned > -1",
        "unsigned == 18446744073709551615",
        "amt > 9007199254740992.0",
        "float > 3",
        "neg < -3",
        r#"text == "a==b""#,
        "ready == true",
    ] {
        assert!(
            expression.parse::<Condition>().unwrap().matches(&point),
            "{expression}"
        );
    }
    for expression in [
        "unsigned == -1",
        "amt == 9007199254740992.0",
        "float > 4",
        "negative != 12",
        "text != 1",
        "ready == false",
    ] {
        assert!(
            !expression.parse::<Condition>().unwrap().matches(&point),
            "{expression}"
        );
    }
    for expression in [
        "",
        "health < hello()",
        "a==1 || b==2",
        "x = 1",
        "n > 999999999999999999999",
        "n <= 1e500",
        "f == -inf",
        "f == NaN",
        "f == 123 + 1",
        "v[1]==7",
        "a == true;",
    ] {
        assert!(expression.parse::<Condition>().is_err(), "{expression}");
    }
}

#[test]
fn concurrent_clients_cannot_replace_pending_or_reuse_stale_revision() {
    let (_directory, path, mut host, client) = publish(HostOptions::new("shared"));
    let second = DebugClient::connect(&path).unwrap();
    host.checkpoint(point("a", 2, 8, 1)).unwrap();
    let revision = client.read().unwrap().control_revision;
    let first_id = client.submit(revision, DebugCommand::Pause).unwrap();
    assert!(second.submit(revision, DebugCommand::Clear).is_err());
    assert_eq!(host.poll().unwrap(), Phase::Paused);
    assert!(second.submit(revision, DebugCommand::Resume).is_err());
    let state = control(&mut host, &second, DebugCommand::Resume);
    assert_eq!(state.receipts.front().unwrap().request, first_id);
    assert_eq!(state.receipts.back().unwrap().request, first_id + 1);
    let current = state.control_revision;
    let result = client.command(current, DebugCommand::Pause, Duration::ZERO);
    assert!(result.is_err());
    assert_eq!(host.poll().unwrap(), Phase::Running);
    assert!(
        client
            .read()
            .unwrap()
            .receipts
            .back()
            .unwrap()
            .rejection
            .is_some()
    );
}

#[test]
fn stale_rule_change_cannot_arm_after_a_stop() {
    let (_directory, _path, mut host, client) = publish(HostOptions::new("race"));
    host.checkpoint(point("first", 1, 1, 1)).unwrap();
    let bp = Breakpoint {
        trigger: Trigger::Label {
            label: "stop".into(),
        },
        condition: None,
    };
    control(&mut host, &client, DebugCommand::Add { breakpoint: bp });
    client
        .submit(host.state().control_revision, DebugCommand::Clear)
        .unwrap();
    host.checkpoint(point("stop", 1, 2, 1)).unwrap();
    assert_eq!(host.poll().unwrap(), Phase::Paused);
    assert!(host.state().receipts.back().unwrap().rejection.is_some());
    assert_eq!(host.state().rules.len(), 1);
}

#[test]
fn bounded_pause_auto_resumes_and_disarms_on_disconnection() {
    let mut options = HostOptions::new("disconnect");
    options.pause_timeout_ms = 120;
    let (_directory, _path, mut host, client) = publish(options);
    host.checkpoint(point("start", 100, 1, 1)).unwrap();
    let bp = Breakpoint {
        trigger: Trigger::Label {
            label: "always".into(),
        },
        condition: None,
    };
    control(&mut host, &client, DebugCommand::Add { breakpoint: bp });
    assert_eq!(
        host.checkpoint(point("always", 100, 1, 1)).unwrap(),
        Phase::Paused
    );
    drop(client);
    thread::sleep(Duration::from_millis(145));
    assert_eq!(host.poll().unwrap(), Phase::Running);
    assert_eq!(host.state().latest().unwrap().reason, Reason::Timeout);
    assert!(host.state().rules.is_empty());
    assert_eq!(
        host.checkpoint(point("always", 100, 1, 1)).unwrap(),
        Phase::Running
    );
}

#[test]
fn non_control_policy_limits_and_graceful_shutdown() {
    let mut options = HostOptions::new("sample");
    options.allow_control = false;
    let (dir, path, mut host, client) = publish(options);
    assert!(DebugHost::publish(&path, HostOptions::new("another"), None).is_err());
    host.checkpoint(point("a", 0, 1, 1)).unwrap();
    assert!(client.submit(1, DebugCommand::Pause).is_err());
    assert!(host.checkpoint(point("a", 0, 0, 1)).is_err());
    assert!(host.checkpoint(point("a", 0, 1, 33)).is_err());
    assert!(
        host.checkpoint(point("a", 0, 1, 1).variable("health", 1))
            .is_err()
    );
    assert!(
        host.checkpoint(point("a", 0, 1, 1).variable("temperature", f64::NAN))
            .is_err()
    );
    assert!(
        host.checkpoint(point("a", 0, 1, 1).variable("secret", "x".repeat(1025)))
            .is_err()
    );
    let mut large = point("large", 0, 1, 1);
    for i in 0..10 {
        large = large.variable(format!("v{i}"), "t".repeat(1000));
    }
    assert!(host.checkpoint(large).is_err());
    assert_eq!(host.state().trace.events.len(), 1);
    fs::write(dir.path().join("bad.cedbg"), b"not a debug file").unwrap();
    fs::write(dir.path().join("ignored.dat"), b"ignored").unwrap();
    let listing = list_targets(dir.path()).unwrap();
    assert_eq!(listing.targets.len(), 1);
    assert_eq!(listing.skipped, 1);
    assert!(!listing.targets[0].allow_control);
    drop(host);
    assert_eq!(client.read().unwrap().phase, Phase::Finished);
    assert!(list_targets(dir.path()).unwrap().targets.is_empty());
}

#[test]
fn malformed_and_replaced_endpoints_cannot_redirect_commands() {
    let (dir, path, mut host, client) = publish(HostOptions::new("original"));
    host.checkpoint(point("observe", 1, 4, 1)).unwrap();
    let original = dir.path().join("renamed.cedbg");
    fs::rename(&path, &original).unwrap();
    let other = DebugHost::publish(&path, HostOptions::new("replacement"), None).unwrap();
    client.submit(1, DebugCommand::Pause).unwrap();
    assert_eq!(host.poll().unwrap(), Phase::Paused);
    assert_eq!(other.state().phase, Phase::Running);
    assert_eq!(client.read().unwrap().trace.target, "original");
    let mut file = fs::OpenOptions::new().write(true).open(original).unwrap();
    file.seek(SeekFrom::Start(8)).unwrap();
    file.write_all(&[0; 16]).unwrap();
    assert!(client.read().is_err());
    assert!(host.poll().is_err());
}

#[cfg(unix)]
#[test]
fn rejects_overexposed_or_linked_debug_endpoints() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let (dir, path, _host, client) = publish(HostOptions::new("private"));
    let link = dir.path().join("alias.cedbg");
    symlink(&path, &link).unwrap();
    assert!(DebugClient::connect(&link).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(client.read().is_err());
    assert!(DebugClient::connect(&path).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::hard_link(&path, dir.path().join("second.cedbg")).unwrap();
    assert!(client.read().is_err());
}

fn write_trace(path: &Path, trace: &Trace) {
    let payload = serde_json::to_vec(trace).unwrap();
    let mut data = b"CETRCE01".to_vec();
    data.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    data.extend_from_slice(&crc32fast::hash(&payload).to_le_bytes());
    data.extend(payload);
    fs::write(path, data).unwrap();
}

#[test]
fn recording_is_bounded_portable_and_strict_even_with_valid_checksum() {
    let (dir, _path, mut host, client) = publish(HostOptions::new("history"));
    for seq in 1..=MAX_EVENTS + 4 {
        host.checkpoint(point("tick", seq as i64, 1, 1)).unwrap();
    }
    let trace = client.read().unwrap().trace;
    assert!(trace.truncated());
    assert_eq!(trace.events.len(), MAX_EVENTS);
    assert_eq!(trace.events.front().unwrap().sequence, 5);
    let path = dir.path().join("断点记录.cetrace");
    trace.save(&path, false).unwrap();
    assert!(trace.save(&path, false).is_err());
    drop(host);
    drop(client);
    let saved = Trace::load(&path).unwrap();
    assert_eq!(trace, saved);
    let mut original = fs::read(&path).unwrap();
    original[17] ^= 0xff;
    fs::write(&path, &original).unwrap();
    assert!(Trace::load(&path).is_err());
    fs::write(&path, &original[..15]).unwrap();
    assert!(Trace::load(&path).is_err());
    for damage in 0..5 {
        let mut tampered = saved.clone();
        match damage {
            0 => tampered.events[1].sequence = 1,
            1 => tampered.events[1].point.frames.clear(),
            2 => tampered.events[1].point.frames[0].line = 0,
            3 => tampered.events[1].point.variables[0].name = "a()".into(),
            _ => tampered.events[1].point.statement = "x".repeat(1025),
        }
        write_trace(&path, &tampered);
        assert!(Trace::load(&path).is_err(), "malformed trace {damage}");
    }
}

#[test]
fn local_demo_pins_its_private_link_and_removes_owned_files() {
    let example = LocalDemo::start().unwrap();
    let path = example.path().to_owned();
    let linked = linked_buffer_path(&path);
    let client = DebugClient::connect(&path).unwrap();
    let (buffer, snapshot) = LiveClient::connect_snapshot(&linked).unwrap();
    assert_eq!(snapshot.writable.len(), 1);
    let state = client.read().unwrap();
    assert_eq!(state.linked_buffer, Some(buffer.endpoint_id()));
    assert_eq!(state.phase, Phase::Paused);
    assert!(
        buffer
            .submit(
                1,
                &[Patch {
                    address: Demo::HIDDEN,
                    bytes: vec![0]
                }]
            )
            .is_err()
    );
    drop(client);
    drop(buffer);
    example.stop().unwrap();
    assert!(!path.exists());
    assert!(!linked.exists());
}

#[test]
fn source_is_supplied_by_the_caller_and_is_bounded_on_wire_and_on_replay() {
    let program = "never shared\n  let old = hp;\n\thp -= 27;\n  show(hp);\nprivate after";
    let frame = Frame::at("tick", "missing.rs", 3)
        .with_source(program, 1, 1)
        .unwrap();
    let excerpt = frame.source.as_ref().unwrap();
    assert_eq!(excerpt.first_line, 2);
    assert_eq!(excerpt.lines.len(), 3);
    assert_eq!(excerpt.line(3), Some("    hp -= 27;"));
    assert_eq!(excerpt.line(1), None);
    assert_eq!(excerpt.line(5), None);
    for (line, before, after) in [(0, 1, 1), (8, 1, 0), (3, 14, 11), (u32::MAX, 1, 1)] {
        assert!(
            Frame::at("tick", "a.rs", line)
                .with_source(program, before, after)
                .is_err()
        );
    }
    for text in [
        "a".repeat(513),
        "a\u{1b}b".into(),
        "\t".repeat(512),
        ("a".repeat(450) + "\n").repeat(5),
    ] {
        assert!(
            Frame::at("tick", "a.rs", 1)
                .with_source(&text, 0, 5)
                .is_err()
        );
    }
    let (directory, _, mut host, client) = publish(HostOptions::new("SDK"));
    let point = Checkpoint::new("tick", frame.clone());
    host.checkpoint(point.clone()).unwrap();
    let state = client.read().unwrap();
    assert_eq!(state.latest().unwrap().point, point);
    let recording = directory.path().join("excerpt.cetrace");
    state.trace.save(&recording, false).unwrap();
    let contents = String::from_utf8_lossy(&fs::read(&recording).unwrap()).into_owned();
    assert!(!contents.contains("never shared"));
    assert!(!contents.contains("private after"));
    assert_eq!(Trace::load(&recording).unwrap(), state.trace);
    for first in [0, 4, u32::MAX] {
        let mut bad = state.trace.clone();
        bad.events[0].point.frames[0]
            .source
            .as_mut()
            .unwrap()
            .first_line = first;
        write_trace(&recording, &bad);
        assert!(Trace::load(&recording).is_err());
        assert!(host.checkpoint(bad.events[0].point.clone()).is_err());
    }
}

#[test]
fn caller_line_hits_on_entry_once_per_call() {
    let (_directory, _, mut host, client) = publish(HostOptions::new("calls"));
    let caller = Frame::at("main", "main.rs", 25);
    let callee = |name: &str, line| {
        Checkpoint::new(name, Frame::at("nested", "child.rs", line)).caller(caller.clone())
    };
    host.checkpoint(point("start", 0, 1, 1)).unwrap();
    let breakpoint = Breakpoint {
        trigger: Trigger::Line {
            file: "main.rs".into(),
            line: 25,
        },
        condition: None,
    };
    control(&mut host, &client, DebugCommand::Add { breakpoint });
    assert_eq!(host.checkpoint(callee("inside", 1)).unwrap(), Phase::Paused);
    control(&mut host, &client, DebugCommand::Resume);
    assert_eq!(
        host.checkpoint(callee("still_inside", 2)).unwrap(),
        Phase::Running
    );
    assert_eq!(
        host.checkpoint(point("after", 0, 2, 1)).unwrap(),
        Phase::Running
    );
    assert_eq!(host.checkpoint(callee("inside", 1)).unwrap(), Phase::Paused);
}

#[test]
fn demo_includes_the_real_checkpoint_source_and_keeps_the_last_unpolled_frame() {
    let example = LocalDemo::start().unwrap();
    let client = DebugClient::connect(example.path()).unwrap();
    let first = client.read().unwrap();
    let initial = &first.latest().unwrap().point.frames[0];
    assert_eq!(initial.file, "game.rs");
    assert!(
        initial
            .source
            .as_ref()
            .unwrap()
            .line(initial.line)
            .unwrap()
            .contains("self.report(\"turn\"")
    );
    let revision = client
        .command(
            first.control_revision,
            DebugCommand::Interval { milliseconds: 10 },
            Duration::from_secs(2),
        )
        .unwrap()
        .control_revision;
    client
        .command(
            revision,
            DebugCommand::Step {
                mode: StepMode::Into,
            },
            Duration::from_secs(2),
        )
        .unwrap();
    let start = std::time::Instant::now();
    while client.read().unwrap().phase != Phase::Paused {
        assert!(start.elapsed() < Duration::from_secs(2));
        thread::sleep(Duration::from_millis(10));
    }
    drop(client);
    let trace = example.finish_recording().unwrap();
    assert_eq!(trace.events.len(), 2);
    let inner = &trace.events[1].point;
    assert_eq!(inner.label, "damage");
    for (frame, text) in inner
        .frames
        .iter()
        .zip(["self.report(\"damage\"", "self.take_hit("])
    {
        assert!(
            frame
                .source
                .as_ref()
                .unwrap()
                .line(frame.line)
                .unwrap()
                .contains(text)
        );
    }
}
