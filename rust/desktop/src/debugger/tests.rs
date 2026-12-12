use super::*;
use crate::theme;
use ce_core::{
    Demo, Patch,
    debugger::{Checkpoint, DebugHost, Frame, HostOptions, Reason},
};
use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape};

struct Window {
    context: egui::Context,
    duration: f64,
    screen: Rect,
    text: Vec<(String, Rect)>,
}

impl Window {
    fn new(width: f32, height: f32) -> Self {
        let context = egui::Context::default();
        theme::install(&context);
        Self {
            context,
            duration: 0.,
            screen: Rect::from_min_size(Pos2::ZERO, egui::vec2(width, height)),
            text: vec![],
        }
    }

    fn draw(&mut self, studio: &mut Studio, events: Vec<Event>) {
        self.duration += 0.075;
        let input = RawInput {
            screen_rect: Some(self.screen),
            time: Some(self.duration),
            events,
            ..Default::default()
        };
        let output = self.context.run(input, |ctx| {
            studio.poll_file_job();
            studio.poll_live(ctx);
            studio.poll_debugger(ctx);
            egui::CentralPanel::default().show(ctx, |ui| studio.debugger_view(ui));
        });
        fn collect(shape: &Shape, clip: Rect, text: &mut Vec<(String, Rect)>) {
            match shape {
                Shape::Text(s) => {
                    let rect = s.visual_bounding_rect().intersect(clip);
                    if rect.is_positive() {
                        text.push((s.galley.text().to_owned(), rect));
                    }
                }
                Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, clip, text)),
                _ => (),
            }
        }
        self.text.clear();
        for shape in output.shapes {
            collect(
                &shape.shape,
                shape.clip_rect.intersect(self.screen),
                &mut self.text,
            );
        }
    }

    fn visible(&self, query: &str) -> bool {
        self.text.iter().any(|(label, _)| label.contains(query))
    }

    fn click(&mut self, studio: &mut Studio, label: &str) {
        self.draw(studio, vec![]);
        let pos = self
            .text
            .iter()
            .find(|(text, _)| text == label)
            .map(|(_, bounds)| bounds.center())
            .unwrap_or_else(|| panic!("Missing {label:?} in {:?}", self.text));
        for pressed in [true, false] {
            self.draw(
                studio,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
        self.draw(studio, vec![]);
    }

    fn wait(&mut self, studio: &mut Studio, done: impl Fn(&Self, &Studio) -> bool) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(6) {
            self.draw(studio, vec![]);
            if done(self, studio) {
                return;
            }
            thread::sleep(Duration::from_millis(8));
        }
        panic!(
            "Timeout waiting for UI - {} - {:?}",
            studio.status.message, self.text
        );
    }
}

fn workspace() -> Studio {
    Studio {
        tab: Tab::Debug,
        ..Studio::default()
    }
}

#[test]
fn desktop_launch_watch_edit_stop_save_and_replay() {
    let mut ui = Window::new(920., 510.);
    let mut app = workspace();
    ui.click(&mut app, "启动调试示例");
    ui.wait(&mut app, |ui, _| ui.visible("health = 100"));
    let path = app.debugger.target().unwrap().path.clone();
    let data = linked_buffer_path(&path);
    for file in [&path, &data] {
        assert!(
            app.check_save_destination(FileTask::SaveSnapshot, file, true)
                .is_err()
        );
    }
    assert!(app.has_unsaved_debugger());
    ui.click(&mut app, "关闭记录");
    assert!(app.has_debugger_modal());
    ui.click(&mut app, "保留记录");
    assert!(!app.has_debugger_modal());
    ui.click(&mut app, "观察");
    ui.wait(&mut app, |_, app| {
        app.debugger.target().unwrap().state.rules.len() == 1
    });
    ui.click(&mut app, "继续");
    ui.wait(&mut app, |ui, _| {
        ui.visible("health = 100 → 73") && ui.visible("命中断点 1")
    });
    assert_eq!(app.debugger.target().unwrap().state.phase, Phase::Paused);
    assert!(ui.visible("take_hit"));
    ui.click(&mut app, "打开关联数据");
    ui.wait(&mut app, |_, app| app.live.is_some());
    assert_eq!(app.tab, Tab::Scan);
    assert!(!app.can_write_range(Demo::HIDDEN, 4));
    assert!(app.can_write_range(Demo::HEALTH, 4));
    app.submit_live(&[Patch {
        address: Demo::HEALTH,
        bytes: 1000_u32.to_le_bytes().to_vec(),
    }])
    .unwrap();
    app.stop_debug_demo();
    assert!(app.debugger.target().is_some());
    ui.wait(&mut app, |_, app| !app.live.as_ref().unwrap().pending());
    app.tab = Tab::Debug;
    ui.wait(&mut app, |ui, _| ui.visible("health = 73 → 1000"));
    ui.click(&mut app, "跳出");
    ui.wait(&mut app, |ui, app| {
        ui.visible("turn_end") && app.debugger.target().unwrap().state.phase == Phase::Paused
    });
    ui.click(&mut app, "上一个");
    assert!(ui.visible("目标更新"));
    assert!(ui.visible("正在查看历史"));
    let revision = app.debugger.target().unwrap().state.control_revision;
    ui.click(&mut app, "继续");
    assert_eq!(
        app.debugger
            .target()
            .unwrap()
            .client
            .read()
            .unwrap()
            .control_revision,
        revision
    );
    ui.click(&mut app, "跟随最新");
    ui.click(&mut app, "停止示例");
    assert!(app.live.is_none());
    assert!(ui.visible("离线回放"));
    assert!(!path.exists() && !data.exists());
    assert_eq!(app.debugger.trace().unwrap().events.len(), 5);
    let output = tempfile::tempdir().unwrap();
    let recording = output.path().join("steps.cetrace");
    app.save_debug_trace(recording.clone(), false);
    ui.wait(&mut app, |_, app| !app.has_unsaved_debugger());
    assert_eq!(app.trace_source_path(), Some(recording.as_path()));
    assert!(
        app.check_save_destination(FileTask::SaveSnapshot, &recording, false)
            .is_err()
    );
    assert!(
        app.check_save_destination(FileTask::SaveTrace, &recording, true)
            .is_ok()
    );
    assert_eq!(
        Trace::load(&recording).unwrap(),
        *app.debugger.trace().unwrap()
    );
    ui.click(&mut app, "关闭记录");
    assert!(app.debugger.source.is_none());
    app.open_debugger(recording.clone());
    ui.wait(&mut app, |ui, _| ui.visible("health = 100"));
    assert_eq!(app.debugger.chosen(), Some(0));
    ui.click(&mut app, "播放");
    ui.wait(&mut app, |_, app| app.debugger.chosen() == Some(4));
    assert!(ui.visible("health = 1000"));
    assert!(app.debugger.replay_at.is_none());
    assert!(app.debugger.target().is_none());
    app.save_debug_trace(recording, false);
    ui.wait(&mut app, |_, app| app.confirmation.is_some());
}

#[test]
fn listing_selects_a_volunteered_target_without_starting_a_worker() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("example.cedbg");
    let mut host = DebugHost::publish(
        &path,
        HostOptions {
            allow_control: false,
            ..HostOptions::new("只读练习")
        },
        None,
    )
    .unwrap();
    host.checkpoint(Checkpoint::new("tick", Frame::here("update")).variable("turn", 17))
        .unwrap();
    let mut app = workspace();
    app.file_directory = directory.path().to_owned();
    let mut ui = Window::new(1180., 680.);
    ui.click(&mut app, "列出目标");
    ui.wait(&mut app, |ui, _| ui.visible("只读练习"));
    ui.click(&mut app, "连接");
    ui.wait(&mut app, |ui, _| ui.visible("turn = 17"));
    assert!(!app.has_unsaved_debugger());
    assert!(ui.visible("只读"));
    ui.click(&mut app, "暂停");
    host.poll().unwrap();
    assert!(host.state().receipts.is_empty());
    let trace = &host.state().trace;
    assert_eq!(trace.events[0].reason, Reason::Checkpoint);
    host.finish().unwrap();
    ui.wait(&mut app, |ui, _| ui.visible("已结束"));
    ui.click(&mut app, "关闭记录");
    assert!(app.debugger.source.is_none());
    assert!(path.exists());
}
