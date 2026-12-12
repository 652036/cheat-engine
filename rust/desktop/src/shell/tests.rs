use super::*;
use crate::{Confirmation, FileTask};
use ce_core::{Demo, Patch};
use egui::{Event, Key, Modifiers, Pos2, RawInput, Shape, Vec2};

struct Window {
    ctx: Context,
    size: Vec2,
}

impl Window {
    fn new(width: f32, height: f32) -> Self {
        let ctx = Context::default();
        theme::install(&ctx);
        Self {
            ctx,
            size: egui::vec2(width, height),
        }
    }

    fn render(&self, app: &mut Studio, events: Vec<Event>) -> Vec<String> {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            events,
            ..RawInput::default()
        };
        let output = self.ctx.run(input, |ctx| app.frame(ctx));
        output
            .shapes
            .into_iter()
            .filter_map(|clipped| match clipped.shape {
                Shape::Text(text)
                    if text
                        .visual_bounding_rect()
                        .intersect(clipped.clip_rect)
                        .is_positive() =>
                {
                    Some(text.galley.text().to_owned())
                }
                _ => None,
            })
            .collect()
    }

    fn key(&self, app: &mut Studio, modifiers: Modifiers, key: Key) {
        // Both events are delivered before the frame is painted. Reading only
        // the end-of-frame modifiers would silently miss rapid key chords.
        let chord = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        self.render(app, vec![chord(true), chord(false)]);
    }
}

const CTRL: Modifiers = Modifiers {
    command: true,
    ctrl: true,
    alt: false,
    shift: false,
    mac_cmd: false,
};

#[test]
fn small_logical_windows_keep_the_workbench_reachable_without_overriding_user_zoom() {
    assert_eq!(minimum_window_size(), egui::vec2(690., 480.));
    for logical in [
        minimum_window_size(),
        egui::vec2(1366., 768.) / 1.5,
        egui::vec2(1920., 1080.) / 2.,
        WORKBENCH,
        WORKBENCH * 3.,
    ] {
        let available = logical / zoom_limit(logical);
        assert!(available.x + 0.01 >= WORKBENCH.x);
        assert!(available.y + 0.01 >= WORKBENCH.y);
    }
    assert_eq!(zoom_limit(WORKBENCH), 1.);
    assert_eq!(zoom_limit(WORKBENCH * 3.), 2.);
}

#[test]
fn empty_workspace_has_controls_and_resizes_without_hiding_docked_table() {
    let mut app = Studio::default();
    let mut window = Window::new(1280., 820.);
    for (width, height) in [(1280., 820.), (920., 640.), (1024., 720.)] {
        window.size = egui::vec2(width, height);
        window.render(&mut app, vec![]);
        let text = window.render(&mut app, vec![]);
        for label in ["首次扫描", "手动添加地址", "内存查看", "脚本与扩展"] {
            assert!(
                text.iter().any(|s| s.contains(label)),
                "{width}×{height} missing {label}"
            );
        }
    }
    window.key(&mut app, Modifiers::NONE, Key::F6);
    assert!(!app.settings.show_dock);
    let text = window.render(&mut app, vec![]);
    assert!(!text.iter().any(|s| s.contains("手动添加地址")));
}

#[test]
fn mnemonic_keyboard_and_modal_routing_use_per_event_modifiers() {
    let mut app = Studio::default();
    let window = Window::new(920., 640.);
    window.render(&mut app, vec![]);
    window.key(&mut app, Modifiers::ALT, Key::F);
    window.render(&mut app, vec![]);
    window.render(&mut app, vec![]);
    assert!(egui::Popup::is_any_open(&window.ctx));
    window.key(&mut app, Modifiers::NONE, Key::Enter);
    assert!(app.shell.new_image.is_some());
    window.key(&mut app, CTRL, Key::T);
    assert!(
        app.tutorial.is_none(),
        "modal dialog must consume shortcuts"
    );
    window.key(&mut app, Modifiers::NONE, Key::Escape);
    assert!(!app.modal_open());
    window.key(&mut app, CTRL, Key::T);
    assert!(app.tutorial.is_some());
    window.key(&mut app, CTRL | Modifiers::ALT, Key::Num4);
    assert_eq!(app.tab, Tab::Scan, "record hotkeys cannot switch tabs");
    for (key, tab) in [
        Key::Num2,
        Key::Num3,
        Key::Num4,
        Key::Num5,
        Key::Num6,
        Key::Num7,
        Key::Num1,
    ]
    .into_iter()
    .zip(Tab::ALL.into_iter().cycle().skip(1))
    {
        window.key(&mut app, CTRL, key);
        assert_eq!(app.tab, tab);
    }
    window.key(&mut app, CTRL, Key::Comma);
    assert!(app.shell.preferences.is_some());
    window.key(&mut app, CTRL, Key::O);
    assert!(app.file_dialog.is_none());
}

#[test]
fn shortcuts_route_new_documents_without_erasing_edits() -> ce_core::Result<()> {
    let mut app = Studio::default();
    let window = Window::new(1280., 820.);
    app.start_tutorial();
    app.apply_patches(vec![Patch {
        address: Demo::HEALTH,
        bytes: 1000u32.to_le_bytes().to_vec(),
    }])?;
    window.render(&mut app, vec![]);
    app.request_change(Confirmation::CloseTarget);
    assert!(app.confirmation.is_some());
    window.render(&mut app, vec![]);
    window.key(&mut app, Modifiers::NONE, Key::Escape);
    assert!(!app.modal_open());
    assert_eq!(
        app.snapshot().unwrap().read(Demo::HEALTH, 4)?,
        1000u32.to_le_bytes()
    );
    window.key(&mut app, CTRL, Key::Z);
    assert_eq!(
        app.snapshot().unwrap().read(Demo::HEALTH, 4)?,
        100u32.to_le_bytes()
    );
    window.key(&mut app, CTRL, Key::Y);
    assert!(app.snapshot_dirty());
    window.key(&mut app, CTRL, Key::S);
    assert!(app.file_dialog.is_some());
    window.key(&mut app, CTRL, Key::Num6);
    assert_eq!(app.tab, Tab::Scan);
    Ok(())
}

#[test]
fn raw_dropped_files_require_a_base_and_ignore_ambiguous_batches() -> ce_core::Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("bytes.bin");
    std::fs::write(&path, [0, 1, 2, 3])?;
    let ctx = Context::default();
    let mut app = Studio::default();
    let file = egui::DroppedFile {
        path: Some(path.clone()),
        ..Default::default()
    };
    let mut drop_files = |files| {
        let _ = ctx.run(
            RawInput {
                dropped_files: files,
                ..Default::default()
            },
            |ctx| app.accept_drop(ctx),
        );
        (app.file_dialog.is_some(), app.status.is_error)
    };
    assert_eq!(drop_files(vec![file.clone(), file.clone()]), (false, true));
    assert!(drop_files(vec![file]).0);
    assert!(app.file_job.is_none());
    assert!(app.snapshot().is_none());
    assert_eq!(FileTask::for_path(&path), FileTask::OpenSnapshot);
    Ok(())
}

#[test]
fn divider_respects_small_windows_without_overwriting_user_size() {
    let bounds = Rect::from_min_size(Pos2::ZERO, egui::vec2(920., 456.));
    assert_eq!(clamp_dock(340., bounds), 183.);
    assert_eq!(clamp_dock(-1., bounds), MIN_DOCK_HEIGHT);
    assert_eq!(clamp_dock(180., bounds), 180.);
}

#[test]
fn same_layout_samples_preserve_bookmarks_but_a_fresh_open_starts_over() -> ce_core::Result<()> {
    let mut app = Studio::default();
    let window = Window::new(1280., 820.);
    let demo = Demo::new()?;
    app.start_tutorial();
    app.open_memory_at(Demo::HEALTH);
    window.render(&mut app, vec![]);
    window.key(&mut app, CTRL, Key::B);
    let labels = window.render(&mut app, vec![]);
    assert!(labels.iter().any(|x| x.contains("书签 (1)")));
    app.replace_target(demo.damaged().clone(), Some("damaged.bin".into()), true);
    let labels = window.render(&mut app, vec![]);
    assert!(labels.iter().any(|x| x.contains("书签 (1)")));
    assert!(labels.iter().any(|x| x.contains("00000000100001A0")));
    app.replace_target(demo.initial().clone(), Some("initial.bin".into()), false);
    let labels = window.render(&mut app, vec![]);
    assert!(labels.iter().any(|x| x.contains("书签 (0)")));
    Ok(())
}

#[test]
fn pointer_document_before_compatible_source_stays_available_for_rechecking() -> ce_core::Result<()>
{
    use ce_core::{Address, PointerResults, PointerSet};
    use std::time::{Duration, Instant};

    let demo = Demo::new()?;
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("paths.ceptr");
    let mut address = Address::absolute(Demo::POINTER_ROOT);
    address.offsets = Demo::POINTER_OFFSETS.to_vec();
    PointerSet::new(
        demo.initial(),
        Demo::HEALTH,
        8,
        PointerResults {
            paths: vec![address],
            truncated: false,
        },
    )?
    .save(&file, false)?;

    let mut app = Studio::default();
    let window = Window::new(1280., 820.);
    app.execute_file_task(FileTask::OpenPointers, file, 0);
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.has_unsaved_pointers() {
        assert!(
            Instant::now() < deadline,
            "pointer document did not finish loading"
        );
        window.render(&mut app, vec![]);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(
        app.classify_change(demo.initial(), true, false),
        crate::TargetChange::AttachPointerResults
    );
    let unrelated = ce_core::Snapshot::new(0, vec![0; demo.initial().len()])?;
    assert_eq!(
        app.classify_change(&unrelated, true, false),
        crate::TargetChange::Replace
    );
    app.replace_target(
        demo.initial().clone(),
        Some(folder.path().join("first.bin")),
        false,
    );
    let labels = window.render(&mut app, vec![]);
    assert!(labels.iter().any(|x| x.contains("1 条路径")));
    app.replace_target(
        demo.damaged().clone(),
        Some(folder.path().join("second.bin")),
        true,
    );
    let labels = window.render(&mut app, vec![]);
    assert!(labels.iter().any(|x| x.contains("1 条路径")));
    app.replace_target(unrelated, None, false);
    let labels = window.render(&mut app, vec![]);
    assert!(!labels.iter().any(|x| x.contains("1 条路径")));
    Ok(())
}

#[test]
fn close_request_is_cancelled_until_dirty_work_is_acknowledged() {
    let mut app = Studio::default();
    let window = Window::new(920., 640.);
    app.mark_table_dirty();
    let mut input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, window.size)),
        ..RawInput::default()
    };
    input
        .viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .events
        .push(egui::ViewportEvent::Close);
    let result = window.ctx.run(input, |ctx| app.frame(ctx));
    assert!(
        result.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .contains(&egui::ViewportCommand::CancelClose)
    );
    assert!(matches!(app.confirmation, Some(Confirmation::Close)));
    window.key(&mut app, Modifiers::NONE, Key::Escape);
    assert!(app.table_dirty);
    assert!(!app.modal_open());
    assert!(!app.allow_close);
}

#[test]
fn cancelling_save_across_tabs_preserves_every_dirty_document() -> ce_core::Result<()> {
    let window = Window::new(920., 640.);
    let folder = tempfile::tempdir()?;
    let mut app = Studio {
        file_directory: folder.path().to_owned(),
        ..Studio::default()
    };
    app.start_tutorial();
    app.apply_patches(vec![Patch {
        address: Demo::HEALTH,
        bytes: 1u32.to_le_bytes().to_vec(),
    }])?;
    app.add_scan_entry(
        Demo::HEALTH,
        ce_core::ValueType::new(ce_core::Kind::U32, 4)?,
        false,
    );
    window.render(&mut app, vec![]);
    window.key(&mut app, CTRL, Key::Num7);
    // Focus the editor, then type without running anything.
    let pos = egui::pos2(170., 220.);
    let click = |pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    window.render(&mut app, vec![Event::PointerMoved(pos), click(true)]);
    window.render(&mut app, vec![click(false)]);
    window.render(&mut app, vec![Event::Text(" -- draft".into())]);
    assert!(app.has_unsaved_extensions());

    for (key, modifiers, target) in [
        (Key::Num7, CTRL, FileTask::SaveScript),
        (Key::Num1, CTRL, FileTask::SaveSnapshot),
        (Key::Num3, CTRL, FileTask::ExportTable),
        (Key::Num5, CTRL, FileTask::SaveSnapshot),
        (Key::Num1, CTRL | Modifiers::SHIFT, FileTask::ExportTable),
    ] {
        window.key(&mut app, CTRL, key);
        window.key(&mut app, modifiers, Key::S);
        assert!(app.file_dialog.is_some());
        let labels = window.render(&mut app, vec![]);
        assert!(labels.iter().any(|s| s == target.title()), "{target:?}");
        window.key(&mut app, Modifiers::NONE, Key::Escape);
        assert!(app.file_dialog.is_none());
        assert!(app.snapshot_dirty() && app.table_dirty && app.has_unsaved_extensions());
    }
    app.request_change(Confirmation::Close);
    let (_, losses, _) = app
        .confirmation
        .as_ref()
        .expect("exit warning")
        .prompt(&app);
    for document in ["快照", "地址表", "脚本"] {
        assert!(losses.contains(document), "{losses}");
    }
    window.render(&mut app, vec![]);
    window.key(&mut app, Modifiers::NONE, Key::Escape);
    assert!(app.confirmation.is_none());
    assert!(app.snapshot_dirty() && app.table_dirty && app.has_unsaved_extensions());
    Ok(())
}
