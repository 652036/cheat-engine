use super::*;
use ce_core::{Alignment, RangeSpec};

#[test]
fn scanner_uses_absolute_ranges_and_hex_address_inputs() -> Result<()> {
    let draft = Draft {
        start: "0x123".into(),
        end: "$ABC".into(),
        alignment: AlignInput::Suffix,
        suffix: "0A".into(),
        ..Draft::default()
    };
    let range = draft.portable().range()?;
    assert_eq!(range.start, Some(0x123));
    assert_eq!(range.end, Some(0xABC));
    assert!(matches!(range.alignment, Alignment::Suffix(ref tail) if tail == "0A"));
    Ok(())
}

#[test]
fn large_values_render_short_previews_without_losing_source_bytes() -> Result<()> {
    let bytes = vec![0xCD; 4096];
    let image = Snapshot::new(1, bytes.clone())?;
    let ty = ValueType::new(Kind::Bytes, bytes.len())?;
    let output = snapshot_value(&image, 1, ty, false);
    assert_eq!(output, "CD CD CD CD CD CD CD CD CD CD CD CD…");
    assert_eq!(image.read(1, bytes.len())?, bytes);
    assert_eq!(theme::preview(&"练习".repeat(2048), 5), "练习练习练…");
    Ok(())
}

#[test]
fn history_can_revisit_and_branch_between_rounds() -> Result<()> {
    let initial = Snapshot::new(0, vec![1, 1, 4, 0])?;
    let changed = Snapshot::new(0, vec![1, 2, 4, 0])?;
    let query = Query {
        kind: Kind::U8,
        value: "1".to_owned(),
        ..Query::default()
    };
    let first = Search::first(
        &initial,
        &query,
        &RangeSpec::default(),
        &Progress::default(),
    )?;
    let next = first.next(
        &changed,
        &Query {
            kind: Kind::U8,
            mode: Mode::Changed,
            ..Query::default()
        },
        None,
        &Progress::default(),
    )?;
    let mut scanner = Scanner::default();
    for (results, mode) in [(first, Mode::Exact), (next.clone(), Mode::Changed)] {
        scanner.page_mut().insert(ScanRecord {
            results,
            mode: Some(mode),
            duration: Some(Duration::ZERO),
            show_hex: false,
        });
    }
    assert_eq!(scanner.result().unwrap().address(0), Some(1));
    scanner.page_mut().set_cursor(0);
    assert_eq!(scanner.result().unwrap().len(), 2);
    scanner.page_mut().insert(ScanRecord {
        results: next,
        mode: Some(Mode::Changed),
        duration: Some(Duration::ZERO),
        show_hex: false,
    });
    assert_eq!(scanner.page().history.len(), 2);
    Ok(())
}

struct Harness {
    ctx: egui::Context,
    size: Vec2,
    time: f64,
    labels: Vec<(String, Rect)>,
}

impl Harness {
    fn new(width: f32, height: f32) -> Self {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        Self {
            ctx,
            size: Vec2::new(width, height),
            time: 0.,
            labels: vec![],
        }
    }

    fn frame(&mut self, app: &mut Studio, events: Vec<egui::Event>) {
        self.time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let output = self.ctx.run(input, |ctx| {
            app.poll_file_job();
            app.poll_scan(ctx);
            app.scan_shortcuts(ctx);
            egui::CentralPanel::default().show(ctx, |ui| app.scanner_view(ui));
        });
        self.labels.clear();
        fn collect(shape: &egui::Shape, clip: Rect, labels: &mut Vec<(String, Rect)>) {
            match shape {
                egui::Shape::Text(text) => {
                    let rect = text.visual_bounding_rect().intersect(clip);
                    if rect.is_positive() {
                        labels.push((text.galley.text().to_owned(), rect));
                    }
                }
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, clip, labels);
                    }
                }
                _ => {}
            }
        }
        for shape in &output.shapes {
            collect(&shape.shape, shape.clip_rect, &mut self.labels);
        }
    }

    fn idle(&mut self, app: &mut Studio) {
        self.frame(app, vec![]);
    }
    fn settle(&mut self, app: &mut Studio) {
        for _ in 0..200 {
            self.idle(app);
            if !app.scanner.running() && app.file_job.is_none() {
                self.idle(app);
                return;
            }
            thread::sleep(Duration::from_millis(2));
        }
        panic!("pending scan task");
    }
    fn click(&mut self, app: &mut Studio, text: &str) {
        self.idle(app);
        let pos = self
            .labels
            .iter()
            .rev()
            .find(|(label, _)| label == text)
            .unwrap_or_else(|| {
                panic!(
                    "could not find {text}: {:?}",
                    self.labels
                        .iter()
                        .map(|(label, _)| label)
                        .collect::<Vec<_>>()
                )
            })
            .1
            .center();
        let event = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(app, vec![egui::Event::PointerMoved(pos), event(true)]);
        self.frame(app, vec![event(false)]);
        self.idle(app);
    }
    fn key(&mut self, app: &mut Studio, key: Key, modifiers: egui::Modifiers) {
        self.frame(
            app,
            vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }],
        );
        self.frame(
            app,
            vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers,
            }],
        );
    }
}

fn basic_app() -> Result<Studio> {
    let mut app = Studio {
        tab: Tab::Scan,
        editor: Some(ce_core::Editor::new(Snapshot::new(
            0x1000,
            vec![5, 5, 0, 5, 5],
        )?)),
        ..Default::default()
    };
    app.scanner.page_mut().draft.query = Query {
        kind: Kind::U8,
        value: "5".into(),
        ..Default::default()
    };
    Ok(app)
}

#[test]
fn rendered_scan_tabs_hotkeys_selection_and_result_history() -> Result<()> {
    let mut app = basic_app()?;
    let mut ui = Harness::new(920., 295.);
    ui.click(&mut app, "首次扫描");
    ui.settle(&mut app);
    assert_eq!(app.scanner.result().unwrap().len(), 4);
    ui.click(&mut app, "00001000");
    assert!(
        app.table.entries.is_empty(),
        "a click on another widget just before row selection must not count as a double-click"
    );
    ui.key(&mut app, Key::A, egui::Modifiers::COMMAND);
    assert_eq!(app.scanner.page().selection.len(), 4);
    ui.click(&mut app, "＋ 加入地址表");
    assert_eq!(app.table.entries.len(), 4);
    assert_eq!(app.tab, Tab::Scan);
    ui.key(
        &mut app,
        Key::N,
        egui::Modifiers::COMMAND | egui::Modifiers::ALT,
    );
    assert_eq!(app.scanner.pages.len(), 1);
    ui.key(&mut app, Key::N, egui::Modifiers::COMMAND);
    assert_eq!(app.scanner.pages.len(), 2);
    assert!(app.scanner.result().is_none());
    ui.key(&mut app, Key::W, egui::Modifiers::COMMAND);
    assert_eq!(app.scanner.pages.len(), 1);
    assert_eq!(app.scanner.page().selection.len(), 4);
    ui.click(&mut app, "00001001");
    ui.key(&mut app, Key::ArrowDown, egui::Modifiers::SHIFT);
    assert_eq!(app.scanner.page().selection.len(), 2);
    ui.key(&mut app, Key::Delete, egui::Modifiers::NONE);
    ui.settle(&mut app);
    assert_eq!(app.scanner.result().unwrap().len(), 2);
    ui.click(&mut app, "← 撤销");
    assert_eq!(app.scanner.result().unwrap().len(), 4);
    ui.click(&mut app, "重做 →");
    assert_eq!(app.scanner.result().unwrap().len(), 2);
    ui.click(&mut app, "列");
    ui.click(&mut app, "首次");
    assert!(!app.scanner.page().columns.first);
    ui.key(&mut app, Key::Escape, egui::Modifiers::NONE);
    Ok(())
}

#[test]
fn named_reference_modal_scan_and_offline_restore_are_undoable() -> Result<()> {
    let mut app = basic_app()?;
    let mut ui = Harness::new(1140., 560.);
    ui.key(&mut app, Key::F5, egui::Modifiers::NONE);
    ui.settle(&mut app);
    ui.click(&mut app, "保存参照…");
    assert!(app.has_scan_modal());
    ui.click(&mut app, "确定");
    assert!(!app.has_scan_modal());
    assert_eq!(app.scanner.page().saved.len(), 1);
    assert_eq!(app.scanner.page().draft.reference, Reference::Saved(0));
    app.apply_patches(vec![ce_core::Patch {
        address: 0x1000,
        bytes: vec![8, 10],
    }])?;
    app.scanner.page_mut().draft.query.mode = Mode::Changed;
    ui.click(&mut app, "再次扫描");
    ui.settle(&mut app);
    assert_eq!(app.scanner.result().unwrap().len(), 2);
    ui.click(&mut app, "00001000");
    assert!(
        app.table.entries.is_empty(),
        "a click on another widget just before row selection must not count as a double-click"
    );
    ui.key(&mut app, Key::A, egui::Modifiers::COMMAND);
    ui.click(&mut app, "选区");
    ui.click(&mut app, "还原值…");
    assert!(app.has_scan_modal());
    ui.click(&mut app, "应用修改");
    assert!(!app.has_scan_modal());
    assert_eq!(app.snapshot().unwrap().bytes(), &[5, 5, 0, 5, 5]);
    assert!(app.editor.as_mut().unwrap().undo());
    assert_eq!(app.snapshot().unwrap().bytes(), &[8, 10, 0, 5, 5]);
    app.reset_scan_tab();
    ui.click(&mut app, "重置");
    assert!(app.scanner.result().is_none());
    assert_eq!(app.scanner.page().saved.len(), 1);
    app.scanner.clear();
    assert!(app.scanner.page().saved.is_empty());
    assert!(!app.has_unsaved_scans());
    Ok(())
}

#[test]
fn imported_reference_uses_current_base_and_rejects_layout_mismatch() -> Result<()> {
    let mut app = basic_app()?;
    let mut ui = Harness::new(960., 460.);
    app.start_scan();
    ui.settle(&mut app);
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("基准.bin");
    std::fs::write(&file, [1, 2, 0, 4, 5])?;
    app.open_scan_reference(file.clone());
    ui.settle(&mut app);
    ui.click(&mut app, "确定");
    let saved = app.scanner.reference_image().unwrap();
    assert_eq!(saved.base(), 0x1000);
    assert_eq!(saved.bytes(), &[1, 2, 0, 4, 5]);
    std::fs::write(&file, [1, 2])?;
    app.open_scan_reference(file);
    ui.settle(&mut app);
    assert!(app.status.is_error);
    assert!(!app.has_scan_modal());
    assert_eq!(app.scanner.page().saved.len(), 1);
    let csv = dir.path().join("selection.csv");
    app.scanner.page_mut().selection = ResultRows::from(1..3);
    app.export_scan_results(csv.clone(), false);
    ui.settle(&mut app);
    assert_eq!(std::fs::read_to_string(csv)?.lines().count(), 3);
    Ok(())
}

#[test]
fn traditional_chinese_and_grouped_results_add_typed_subfields() -> Result<()> {
    let mut app = Studio {
        tab: Tab::Scan,
        editor: Some(ce_core::Editor::new(Snapshot::new(
            0x2000,
            vec![1, 0xD6, 0xD0, 0xCE, 0xC4],
        )?)),
        ..Default::default()
    };
    app.scanner.page_mut().draft.query = Query {
        kind: Kind::Group,
        value: "1:1 gbkp:'中文'".into(),
        ..Default::default()
    };
    let mut ui = Harness::new(960., 420.);
    ui.click(&mut app, "首次扫描");
    ui.settle(&mut app);
    ui.click(&mut app, "00002000");
    ui.click(&mut app, "＋ 加入地址表");
    let item = &app.table.entries[0];
    assert_eq!(
        item.value_type,
        Some(ValueType::new(
            Kind::CodePage(ce_core::LegacyEncoding::Gbk),
            4
        )?)
    );
    assert_eq!(
        app.table.resolve(
            item.id,
            app.snapshot().unwrap(),
            8,
            &ce_core::ModuleMap::new()
        )?,
        0x2001
    );
    Ok(())
}

#[test]
fn two_named_baselines_cursor_branch_and_dirty_pages_survive_explicit_workspace_save() -> Result<()>
{
    let mut app = basic_app()?;
    let mut ui = Harness::new(1120., 560.);
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("教学.cework");
    ui.click(&mut app, "首次扫描");
    ui.settle(&mut app);
    ui.click(&mut app, "保存参照…");
    ui.click(&mut app, "确定");
    app.apply_patches(vec![ce_core::Patch {
        address: 0x1000,
        bytes: vec![9, 7],
    }])?;
    ui.click(&mut app, "保存参照…");
    ui.click(&mut app, "确定");
    app.apply_patches(vec![ce_core::Patch {
        address: 0x1001,
        bytes: vec![6],
    }])?;
    ui.click(&mut app, "参照 2");
    ui.click(&mut app, "参照 1");
    ui.click(&mut app, "精确值");
    ui.click(&mut app, "已改变");
    ui.click(&mut app, "再次扫描");
    ui.settle(&mut app);
    assert_eq!(app.scanner.result().unwrap().len(), 2);
    ui.click(&mut app, "参照 1");
    ui.click(&mut app, "参照 2");
    ui.click(&mut app, "再次扫描");
    ui.settle(&mut app);
    assert_eq!(app.scanner.result().unwrap().address(0), Some(0x1001));
    assert_eq!(app.scanner.result().unwrap().len(), 1);
    ui.click(&mut app, "00001001");
    ui.click(&mut app, "选区");
    ui.click(&mut app, "还原值…");
    ui.click(&mut app, "应用修改");
    assert_eq!(app.snapshot().unwrap().bytes(), &[9, 7, 0, 5, 5]);
    let reference = dir.path().join("second.bin");
    app.save_scan_reference(reference.clone(), false);
    ui.settle(&mut app);
    assert_eq!(std::fs::read(reference)?, [9, 7, 0, 5, 5]);
    ui.click(&mut app, "← 撤销");
    assert_eq!(app.scanner.page().cursor, 1);
    ui.key(&mut app, Key::N, egui::Modifiers::COMMAND);
    app.scanner.page_mut().draft.query = Query {
        kind: Kind::U8,
        value: "9".into(),
        ..Default::default()
    };
    ui.key(&mut app, Key::F5, egui::Modifiers::NONE);
    ui.settle(&mut app);
    assert_eq!(app.scanner.result().unwrap().len(), 1);
    assert!(app.has_unsaved_scans());
    app.save_scan_workspace(file.clone(), false);
    ui.settle(&mut app);
    assert!(!app.has_unsaved_scans(), "{}", app.status.message);
    assert!(!app.snapshot_dirty());
    assert_eq!(app.workspace_path.as_ref(), Some(&file));

    let mut reopened = Studio::default();
    reopened.execute_file_task(FileTask::OpenScanWorkspace, file.clone(), 0);
    ui.settle(&mut reopened);
    assert!(!reopened.status.is_error, "{}", reopened.status.message);
    assert_eq!(reopened.scanner.active, 1);
    assert_eq!(reopened.scanner.pages.len(), 2);
    assert_eq!(reopened.snapshot().unwrap().bytes(), &[9, 7, 0, 5, 5]);
    assert!(reopened.live.is_none());
    assert!(!reopened.has_unsaved_scans());
    assert!(!reopened.snapshot_dirty());
    assert!(reopened.active_path.is_none());
    ui.click(&mut reopened, "扫描 1");
    assert!(
        !reopened.has_unsaved_scans(),
        "switching tabs should not prompt on exit"
    );
    assert_eq!(reopened.scanner.page().cursor, 1);
    assert_eq!(reopened.scanner.page().saved.len(), 2);
    assert_eq!(reopened.scanner.page().draft.reference, Reference::Saved(1));
    assert_eq!(reopened.scanner.page().history.len(), 3);
    ui.click(&mut reopened, "重做 →");
    assert_eq!(reopened.scanner.result().unwrap().len(), 1);
    assert!(reopened.has_unsaved_scans());
    ui.key(&mut reopened, Key::W, egui::Modifiers::COMMAND);
    assert!(reopened.has_scan_modal());
    ui.click(&mut reopened, "取消");
    assert_eq!(reopened.scanner.pages.len(), 2);
    ui.click(&mut reopened, "← 撤销");
    assert!(!reopened.has_unsaved_scans());
    ui.click(&mut reopened, "再次扫描");
    ui.settle(&mut reopened);
    assert_eq!(reopened.scanner.result().unwrap().len(), 0);
    assert!(
        reopened.has_unsaved_scans(),
        "same-length branch must still be dirty"
    );
    ui.click(&mut reopened, "重置");
    ui.click(&mut reopened, "取消");
    assert!(reopened.scanner.result().is_some());
    ui.click(&mut reopened, "重置");
    ui.click(&mut reopened, "重置");
    assert!(reopened.scanner.result().is_none());
    assert_eq!(reopened.scanner.page().saved.len(), 2);
    assert_eq!(reopened.scanner.pages[1].result().unwrap().len(), 1);
    ui.key(&mut reopened, Key::W, egui::Modifiers::COMMAND);
    ui.click(&mut reopened, "关闭此页");
    assert_eq!(reopened.scanner.pages.len(), 1);
    assert_eq!(reopened.scanner.result().unwrap().address(0), Some(0x1000));
    assert!(
        reopened.has_unsaved_scans(),
        "closing a saved workspace page changes the document"
    );
    Ok(())
}

#[test]
fn rejecting_workspace_replacement_or_invalid_files_preserves_the_live_document() -> Result<()> {
    let mut app = basic_app()?;
    let mut ui = Harness::new(1110., 460.);
    app.start_scan();
    ui.settle(&mut app);
    let dir = tempfile::tempdir()?;
    let old = dir.path().join("old.cework");
    app.save_scan_workspace(old.clone(), false);
    ui.settle(&mut app);
    app.apply_patches(vec![ce_core::Patch {
        address: 0x1000,
        bytes: vec![88],
    }])?;
    app.new_scan_tab();
    app.scanner.page_mut().draft.query.value = "88".into();
    app.execute_file_task(FileTask::OpenScanWorkspace, old.clone(), 0);
    ui.settle(&mut app);
    assert!(app.confirmation.is_some());
    app.confirmation = None; // Same cancellation path as the outer shell.
    assert_eq!(app.scanner.pages.len(), 2);
    assert_eq!(app.snapshot().unwrap().bytes()[0], 88);
    let bad = dir.path().join("corrupt.cework");
    std::fs::write(&bad, b"invalid workspace data")?;
    app.execute_file_task(FileTask::OpenScanWorkspace, bad, 0);
    ui.settle(&mut app);
    assert!(app.status.is_error);
    assert_eq!(app.scanner.active, 1);
    assert_eq!(app.scanner.page().draft.query.value, "88");
    assert_eq!(app.snapshot().unwrap().bytes()[0], 88);
    assert_eq!(app.workspace_path.as_ref(), Some(&old));
    Ok(())
}

#[test]
fn typed_drafts_and_multiple_rounds_cannot_be_lost_by_saving_a_single_session() -> Result<()> {
    let mut app = basic_app()?;
    let mut ui = Harness::new(1100., 540.);
    assert!(app.has_unsaved_scans());
    ui.key(&mut app, Key::W, egui::Modifiers::COMMAND);
    assert!(app.has_scan_modal());
    ui.click(&mut app, "取消");
    assert_eq!(app.scanner.page().draft.query.value, "5");
    app.start_scan();
    ui.settle(&mut app);
    app.scanner.mark_saved();
    assert!(!app.has_unsaved_scans());
    app.scanner.page_mut().draft.query.value = "7".into();
    assert!(app.has_unsaved_scans());
    app.scanner.mark_saved();
    assert!(
        app.has_unsaved_scans(),
        "an unexecuted draft is absent from .cescan"
    );
    app.scanner.page_mut().draft.query.value = "5".into();
    assert!(!app.has_unsaved_scans());
    app.start_scan();
    ui.settle(&mut app);
    app.scanner.mark_saved();
    assert!(
        app.has_unsaved_scans(),
        "an additional history entry is absent from .cescan"
    );
    app.mark_workspace_saved();
    assert!(!app.has_unsaved_scans());
    app.new_scan_tab();
    app.scanner.page_mut().draft.query.value = "73".into();
    ui.key(&mut app, Key::W, egui::Modifiers::COMMAND);
    assert!(app.has_scan_modal());
    ui.click(&mut app, "取消");
    assert_eq!(app.scanner.page().draft.query.value, "73");
    Ok(())
}

#[test]
fn validated_imports_keep_other_pages_and_confirm_pointer_replacement() -> Result<()> {
    use ce_core::{PointerResults, PointerSet};
    let mut app = basic_app()?;
    let image = app.snapshot().unwrap().clone();
    let ty = ValueType::new(Kind::U8, 0)?;
    let imported =
        Search::from_addresses(image.clone(), ty, &[0x1001, 0x1003], &Progress::default())?;
    app.install_imported_scan(imported, vec!["ADDRESSES.TMP".into(), "MEMORY.TMP".into()])?;
    assert_eq!(app.scanner.pages.len(), 2);
    assert_eq!(app.scanner.pages[0].draft.query.value, "5");
    assert_eq!(app.scanner.result().unwrap().len(), 2);
    assert!(app.has_unsaved_scans());
    let stale = Search::from_addresses(
        Snapshot::new(0x1000, vec![0; 5])?,
        ty,
        &[0x1001],
        &Progress::default(),
    )?;
    assert!(app.install_imported_scan(stale, vec![]).is_err());
    assert_eq!(app.scanner.pages.len(), 2);
    let first = PointerSet::new(&image, 0x1004, 4, PointerResults::default())?;
    app.install_imported_pointers(
        first.clone(),
        vec!["original.ptr".into(), "original.ptr.results.0".into()],
    )?;
    assert_eq!(app.tab, Tab::Pointers);
    assert!(app.has_unsaved_pointers());
    assert!(!app.has_pointer_modal());
    app.install_imported_pointers(first, vec!["replace.ptr".into()])?;
    assert!(app.has_pointer_modal());
    let paths = app.scan_protected_files();
    assert_eq!(paths.len(), 4);
    assert!(paths.contains(&(
        FileTask::ImportLegacyScan,
        std::path::Path::new("MEMORY.TMP")
    )));
    assert!(paths.contains(&(
        FileTask::ImportLegacyPointers,
        std::path::Path::new("original.ptr")
    )));
    Ok(())
}

#[test]
fn scan_sources_are_guarded_while_in_use_and_not_stored_in_portable_files() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let source = folder.path().join("source-name.bin");
    let session = folder.path().join("session-name.cescan");
    let reference = folder.path().join("reference-name.bin");
    let workspace = folder.path().join("transfer.cework");
    let mut app = basic_app()?;
    let mut ui = Harness::new(1140., 560.);
    app.snapshot().unwrap().save(&source, false)?;
    app.active_path = Some(source.clone());
    app.start_scan();
    ui.settle(&mut app);
    app.save_document(FileTask::SaveScanSession, session.clone(), false);
    ui.settle(&mut app);
    let bytes = std::fs::read(&session)?;
    assert!(
        app.check_save_destination(FileTask::SaveScanSession, &session, true)
            .is_ok()
    );
    app.open_scan_reference(session.clone());
    ui.settle(&mut app);
    ui.click(&mut app, "确定");
    assert!(
        app.check_save_destination(FileTask::SaveScanSession, &session, true)
            .is_err()
    );
    app.save_document(FileTask::SaveScanReference, reference.clone(), false);
    ui.settle(&mut app);
    assert!(
        app.check_save_destination(FileTask::SaveScanWorkspace, &reference, true)
            .is_err()
    );
    app.scanner.page_mut().draft.query.mode = Mode::Unchanged;
    app.start_scan();
    ui.settle(&mut app);
    ui.click(&mut app, "删除");
    ui.click(&mut app, "删除参照");
    assert!(app.scanner.page().saved.is_empty());
    // A historical comparison still owns these snapshots after the name is gone.
    let active = app.scan_protected_files();
    assert!(active.contains(&(FileTask::SaveSnapshot, source.as_path())));
    assert!(active.contains(&(FileTask::OpenScanReference, session.as_path())));
    assert!(active.contains(&(FileTask::SaveScanReference, reference.as_path())));
    app.save_document(FileTask::SaveScanWorkspace, workspace.clone(), false);
    ui.settle(&mut app);
    let stored = std::fs::read(&workspace)?;
    for path in [&source, &session, &reference] {
        let filename = path.file_name().unwrap().as_encoded_bytes();
        assert!(!stored.windows(filename.len()).any(|part| part == filename));
    }
    assert_eq!(std::fs::read(&session)?, bytes);
    app.reset_scan_tab();
    assert!(app.scan_protected_files().is_empty());
    Ok(())
}

#[test]
fn confirmed_session_overwrite_transfers_ownership_and_protects_displaced_page() -> Result<()> {
    use crate::Confirmation;
    let folder = tempfile::tempdir()?;
    let session = folder.path().join("共享.cescan");
    let child = folder.path().join("child");
    std::fs::create_dir(&child)?;
    let alias = child.join("../共享.cescan");
    let mut app = Studio::default();
    let mut ui = Harness::new(1140., 560.);
    let task = FileTask::SaveScanSession;
    app.start_tutorial();
    app.start_scan();
    ui.settle(&mut app);
    app.save_document(task, session.clone(), false);
    ui.settle(&mut app);
    assert_eq!(Search::load(&session)?.len(), 6);

    // Confirming a rewrite of this page's own session keeps it saved.
    app.save_document(task, session.clone(), false);
    ui.settle(&mut app);
    let request = app.confirmation.take().expect("same page overwrite");
    app.apply_change(request);
    ui.settle(&mut app);
    assert!(!app.has_unsaved_scans());

    app.new_scan_tab();
    app.scanner.tutorial_setup(Kind::U32, Mode::Exact, "0")?;
    app.start_scan();
    ui.settle(&mut app);
    assert_eq!(app.scanner.result().unwrap().len(), 7);
    app.save_document(task, alias.clone(), false);
    ui.settle(&mut app);
    assert!(matches!(
        app.confirmation.take(),
        Some(Confirmation::Overwrite(..))
    ));
    assert_eq!(Search::load(&session)?.len(), 6);
    assert!(!app.scanner.pages[0].has_unsaved());
    assert!(app.scanner.pages[1].has_unsaved());

    // Failure after confirmation must not invalidate the existing owner.
    app.save_document(task, alias.clone(), false);
    ui.settle(&mut app);
    let request = app.confirmation.take().expect("overwrite via alias");
    let backup = folder.path().join("backup.cescan");
    std::fs::rename(&session, &backup)?;
    std::fs::create_dir(&session)?;
    app.apply_change(request);
    ui.settle(&mut app);
    assert!(app.status.is_error);
    assert_eq!(app.scanner.pages[0].session_path.as_ref(), Some(&session));
    assert!(!app.scanner.pages[0].has_unsaved());
    assert!(app.scanner.pages[1].has_unsaved());
    std::fs::remove_dir(&session)?;
    std::fs::rename(&backup, &session)?;

    app.save_document(task, alias.clone(), false);
    ui.settle(&mut app);
    let request = app.confirmation.take().expect("retry via alias");
    app.apply_change(request);
    ui.settle(&mut app);
    assert_eq!(Search::load(&session)?.len(), 7);
    assert!(app.scanner.pages[0].session_path.is_none());
    assert!(app.scanner.pages[0].has_unsaved());
    assert_eq!(app.scanner.pages[0].result().unwrap().len(), 6);
    assert_eq!(app.scanner.pages[1].session_path.as_ref(), Some(&alias));
    assert!(!app.scanner.pages[1].has_unsaved());
    assert!(app.has_unsaved_scans());
    app.request_change(Confirmation::CloseTarget);
    assert!(matches!(
        app.confirmation.take(),
        Some(Confirmation::CloseTarget)
    ));
    Ok(())
}

#[test]
fn displaced_session_still_covered_by_saved_workspace() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let session = folder.path().join("shared.cescan");
    let workspace = folder.path().join("both.cework");
    let mut app = Studio::default();
    let mut ui = Harness::new(1140., 560.);
    app.start_tutorial();
    app.start_scan();
    ui.settle(&mut app);
    app.save_document(FileTask::SaveScanSession, session.clone(), false);
    ui.settle(&mut app);
    app.new_scan_tab();
    app.scanner.tutorial_setup(Kind::U32, Mode::Exact, "0")?;
    app.start_scan();
    ui.settle(&mut app);
    app.save_document(FileTask::SaveScanWorkspace, workspace, false);
    ui.settle(&mut app);
    assert!(!app.has_unsaved_scans());
    app.save_document(FileTask::SaveScanSession, session.clone(), true);
    ui.settle(&mut app);
    assert_eq!(Search::load(&session)?.len(), 7);
    assert!(app.scanner.pages[0].session_path.is_none());
    assert!(app.scanner.pages[0].saved_cursor.is_none());
    assert!(app.scanner.pages[0].workspace_stamp.is_some());
    assert!(!app.has_unsaved_scans());
    Ok(())
}
