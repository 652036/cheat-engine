use super::*;
use ce_core::{Kind, Patch, Progress, Query, RangeSpec, Search};
use std::{
    fs,
    time::{Duration, Instant},
};

fn finish(app: &mut Studio, ctx: &egui::Context) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.views.analysis.managed.running() {
        app.poll_managed(ctx);
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
}

#[test]
fn managed_report_filters_keep_the_right_member_list() {
    let mut report = Report::new(inspect_managed(&fixtures::pe(false)).unwrap());
    assert_eq!(report.selected, Some(1));
    assert_eq!(report.shown, [(false, 0), (true, 0)]);
    report.member = "Get".into();
    report.filter_types();
    assert_eq!(report.selected, Some(2));
    assert_eq!(report.shown, [(true, 0)]);
    report.filter = "elsewhere".into();
    report.filter_types();
    assert!(report.selected.is_none());
    assert!(report.shown.is_empty());
}

#[test]
fn opening_cancelling_and_read_errors_preserve_the_scan_and_last_good_file() {
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let dir = tempfile::tempdir().unwrap();
    let mut app = Studio::default();
    let image = Snapshot::new(17, vec![1, 2, 1, 4]).unwrap();
    app.replace_target(image.clone(), None, false);
    let results = Search::first(
        &image,
        &Query {
            kind: Kind::U8,
            value: "1".into(),
            ..Query::default()
        },
        &RangeSpec::default(),
        &Progress::default(),
    )
    .unwrap();
    app.install_imported_scan(results, Vec::new()).unwrap();
    let pe = dir.path().join("demo.dll");
    fs::write(&pe, fixtures::pe(true)).unwrap();
    app.execute_file_task(FileTask::OpenManaged, pe.clone(), 0);
    finish(&mut app, &ctx);
    assert!(matches!(app.views.analysis.tab, AnalysisTab::Managed));
    assert_eq!(app.managed_source_path(), Some(pe.as_path()));
    assert_eq!(app.settings.recent[0].task(), FileTask::OpenManaged);
    assert_eq!(app.views.analysis.managed.report.as_ref().unwrap().count, 3);
    assert!(
        app.check_save_destination(FileTask::SaveSnapshot, &pe, true)
            .is_err()
    );

    app.open_file_dialog(FileTask::OpenManaged);
    assert!(app.file_dialog.is_some());
    for escape in [false, false, true] {
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(920., 640.),
            )),
            ..Default::default()
        };
        if escape {
            raw.events.push(egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
        }
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.analysis_view(ui));
            app.file_dialog_ui(ctx);
        });
    }
    assert!(app.file_dialog.is_none());
    assert_eq!(app.managed_source_path(), Some(pe.as_path()));
    let invalid = dir.path().join("bad.class");
    fs::write(&invalid, b"not a class").unwrap();
    app.execute_file_task(FileTask::OpenManaged, invalid, 0);
    finish(&mut app, &ctx);
    assert!(app.views.analysis.managed.error.is_some());
    assert_eq!(app.managed_source_path(), Some(pe.as_path()));
    assert_eq!(app.settings.recent[0].path, pe);
    assert!(
        app.check_save_destination(FileTask::ExportTable, &pe, false)
            .is_err()
    );
    assert_eq!(app.scanner.result().unwrap().len(), 2);
    assert!(std::ptr::eq(app.snapshot().unwrap().bytes(), image.bytes()));
    assert!(app.confirmation.is_none());
}

#[test]
fn editing_or_switching_snapshot_discards_pending_and_displayed_results() {
    let ctx = egui::Context::default();
    let mut app = Studio::default();
    let image = Snapshot::new(0, fixtures::java()).unwrap();
    app.replace_target(image.clone(), None, false);
    app.views
        .analysis
        .managed
        .start(Source::Image(image.clone()));
    finish(&mut app, &ctx);
    assert!(app.views.analysis.managed.report.is_some());
    app.apply_patches(vec![Patch {
        address: 0,
        bytes: vec![0],
    }])
    .unwrap();
    app.poll_managed(&ctx);
    assert!(app.views.analysis.managed.report.is_none());

    app.replace_target(image.clone(), None, false);
    app.views.analysis.managed.start(Source::Image(image));
    app.replace_target(Snapshot::new(0, fixtures::java()).unwrap(), None, false);
    finish(&mut app, &ctx);
    assert!(app.views.analysis.managed.report.is_none());
    assert!(app.managed_source_path().is_none());
}
