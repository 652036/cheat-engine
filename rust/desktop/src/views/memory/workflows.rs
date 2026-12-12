use super::*;
use egui::Key;

fn sample() -> Studio {
    let mut bytes = vec![0; 1536];
    bytes[128..132].copy_from_slice(&100_u32.to_le_bytes());
    bytes[750..754].copy_from_slice(&100_u32.to_le_bytes());
    studio_with(Snapshot::new(0x1000, bytes).unwrap(), Tab::Memory)
}

#[test]
fn search_maintains_an_on_screen_range_after_reflow_and_tracks_overlapping_navigation() {
    let mut studio = sample();
    let mut ui = ViewHarness::new(1280.0, 720.0);
    ui.press(&mut studio, Modifiers::COMMAND, Key::F);
    ui.type_text(&mut studio, "64 00 00 00");
    ui.press(&mut studio, Modifiers::NONE, Key::Enter);
    ui.wait_for(&mut studio, |_, studio| {
        studio.views.memory.selection() == Some((0x1080, 4))
    });
    ui.screen = egui::vec2(920.0, 530.0);
    ui.idle(&mut studio);
    assert!(
        ui.painted.iter().any(|(text, _)| text == "64"),
        "selected bytes scrolled out of view"
    );
    ui.press(&mut studio, Modifiers::NONE, Key::F3);
    ui.wait_for(&mut studio, |_, studio| {
        studio.views.memory.selection() == Some((0x1000 + 750, 4))
    });
    ui.press(&mut studio, Modifiers::SHIFT, Key::F3);
    ui.wait_for(&mut studio, |_, studio| {
        studio.views.memory.selection() == Some((0x1080, 4))
    });
    ui.click(&mut studio, "查看指令");
    assert_eq!(studio.tab, Tab::Analysis);
    assert!(ui.contains("4 字节"));
}

#[test]
fn bookmark_and_relative_navigation_use_only_exact_shortcuts() {
    let mut studio = sample();
    let mut ui = ViewHarness::new(920.0, 640.0);
    ui.press(&mut studio, Modifiers::COMMAND | Modifiers::ALT, Key::B);
    assert!(ui.contains("书签 (0)"));
    ui.press(&mut studio, Modifiers::COMMAND, Key::B);
    assert!(ui.contains("书签 (1)"));
    ui.press(&mut studio, Modifiers::COMMAND, Key::G);
    ui.type_text(&mut studio, "+20");
    ui.press(&mut studio, Modifiers::NONE, Key::Enter);
    assert_eq!(studio.views.memory.selection(), Some((0x1020, 1)));
    ui.press(&mut studio, Modifiers::SHIFT, Key::ArrowRight);
    assert_eq!(studio.views.memory.selection(), Some((0x1020, 2)));
    ui.press(&mut studio, Modifiers::ALT, Key::ArrowLeft);
    assert_eq!(studio.views.memory.selection(), Some((0x1000, 1)));
    ui.press(&mut studio, Modifiers::ALT, Key::ArrowRight);
    assert_eq!(studio.views.memory.selection(), Some((0x1021, 1)));
    studio.views.memory.same_layout_changed();
    ui.idle(&mut studio);
    assert!(ui.contains("书签 (1)"));
    assert_eq!(studio.views.memory.selection(), Some((0x1021, 1)));
    studio.replace_target(Snapshot::new(0x3000, vec![0; 8]).unwrap(), None, false);
    ui.idle(&mut studio);
    assert!(ui.contains("书签 (0)"));
    assert_eq!(studio.views.memory.selection(), Some((0x3000, 1)));
}

#[test]
fn changing_pattern_after_an_invalid_fill_writes_one_undoable_selection() {
    let mut studio = studio_with(
        Snapshot::new(0x10, vec![1, 2, 3, 4, 5, 6]).unwrap(),
        Tab::Memory,
    );
    let mut ui = ViewHarness::new(1100.0, 740.0);
    ui.press(&mut studio, Modifiers::COMMAND, Key::A);
    assert_eq!(studio.views.memory.selection(), Some((0x10, 6)));
    ui.click(&mut studio, "例如 64 00 00 00");
    ui.type_text(&mut studio, "AA BB CC DD");
    ui.click(&mut studio, "循环填充选区");
    assert!(ui.contains("不能截断"));
    assert!(!studio.snapshot_dirty());
    ui.click(&mut studio, "AA BB CC DD");
    ui.press(&mut studio, Modifiers::COMMAND, Key::A);
    ui.type_text(&mut studio, "AB C1");
    ui.click(&mut studio, "循环填充选区");
    assert_eq!(
        studio.snapshot().unwrap().bytes(),
        [0xAB, 0xC1, 0xAB, 0xC1, 0xAB, 0xC1]
    );
    assert!(studio.editor.as_mut().unwrap().undo());
    assert_eq!(studio.snapshot().unwrap().bytes(), [1, 2, 3, 4, 5, 6]);
}

#[test]
fn compare_and_export_a_difference_preserve_existing_files_until_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let reference = dir.path().join("reference.bin");
    let export = dir.path().join("selection.bin");
    std::fs::write(&reference, [0_u8; 7]).unwrap();
    std::fs::write(&export, b"keep").unwrap();
    let mut studio = studio_with(
        Snapshot::new(0x10, vec![0, 8, 7, 0, 6, 0, 0]).unwrap(),
        Tab::Memory,
    );
    let mut ui = ViewHarness::new(1140.0, 770.0);
    studio.compare_snapshot_file(reference);
    ui.wait_for(&mut studio, |ui, _| ui.contains("下个差异"));
    ui.click(&mut studio, "下个差异");
    ui.wait_for(&mut studio, |_, studio| {
        studio.views.memory.selection() == Some((0x11, 2))
    });
    ui.click(&mut studio, "下个差异");
    ui.wait_for(&mut studio, |_, studio| {
        studio.views.memory.selection() == Some((0x14, 1))
    });
    ui.click(&mut studio, "上个差异");
    ui.wait_for(&mut studio, |_, studio| {
        studio.views.memory.selection() == Some((0x11, 2))
    });
    studio.save_selected_bytes(export.clone(), false);
    ui.wait_for(&mut studio, |_, studio| studio.confirmation.is_some());
    assert_eq!(std::fs::read(&export).unwrap(), b"keep");
    // A modal must prevent selection shortcuts from redirecting the export.
    ui.press(&mut studio, Modifiers::COMMAND, Key::A);
    assert_eq!(studio.views.memory.selection(), Some((0x11, 2)));
    let confirm = studio.confirmation.take().unwrap();
    studio.apply_change(confirm);
    ui.wait_for(&mut studio, |_, studio| !studio.structure_job_running());
    assert_eq!(std::fs::read(export).unwrap(), [8, 7]);
}

#[test]
fn quick_edit_stages_values_before_an_explicit_commit_and_respects_selection_bounds() {
    let mut studio = studio_with(Snapshot::new(0x1234, b"ABC".to_vec()).unwrap(), Tab::Memory);
    let mut ui = ViewHarness::new(920.0, 550.0);
    ui.press(&mut studio, Modifiers::SHIFT, Key::ArrowRight);
    ui.press(&mut studio, Modifiers::NONE, Key::F2);
    ui.type_text(&mut studio, "11 22 33");
    assert_eq!(studio.snapshot().unwrap().bytes(), b"ABC");
    ui.press(&mut studio, Modifiers::NONE, Key::Enter);
    assert!(ui.contains("超过选区"));
    assert_eq!(studio.snapshot().unwrap().bytes(), b"ABC");
    ui.press(&mut studio, Modifiers::NONE, Key::F2);
    ui.type_text(&mut studio, "11 22");
    ui.press(&mut studio, Modifiers::NONE, Key::Enter);
    assert_eq!(studio.snapshot().unwrap().bytes(), [0x11, 0x22, 0x43]);
}
