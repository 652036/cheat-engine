//! Round-trip checks for the document manager. The scanner has independent
//! coverage for the serialization of individual filters, pages and histories.
mod destinations;

use super::*;
use ce_core::{Demo, Patch};
use std::time::{Duration, Instant};

fn finish(studio: &mut Studio) {
    let deadline = Instant::now() + Duration::from_secs(8);
    let ctx = crate::egui::Context::default();
    while studio.file_job.is_some() || studio.scanner.running() || studio.structure_job_running() {
        assert!(Instant::now() < deadline, "desktop document job timed out");
        studio.poll_file_job();
        studio.poll_structure_job(&ctx);
        studio.poll_scan(&ctx);
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn a_first_source_accepts_conditions_entered_before_opening_it() -> Result<()> {
    let mut app = Studio::default();
    app.scanner
        .tutorial_setup(ce_core::Kind::U32, ce_core::Mode::Exact, "100")?;
    app.request_snapshot(Demo::new()?.initial().clone(), None, "练习".into());
    assert!(app.confirmation.is_none());
    app.start_scan();
    finish(&mut app);
    assert_eq!(app.scanner.result().map(Search::len), Some(6));
    Ok(())
}

#[test]
fn workspace_keeps_edited_image_separate_from_the_scanned_image_and_reopens_offline() -> Result<()>
{
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("练习.cework");
    let mut app = Studio::default();
    app.start_tutorial();
    app.start_scan();
    finish(&mut app);
    assert_eq!(app.scanner.result().unwrap().len(), 6);
    app.apply_patches(vec![Patch {
        address: Demo::HEALTH,
        bytes: 1000u32.to_le_bytes().to_vec(),
    }])?;
    app.new_scan_tab();
    app.save_document(FileTask::SaveScanWorkspace, path.clone(), false);
    finish(&mut app);
    assert!(!app.status.is_error, "{}", app.status.message);
    assert!(!app.snapshot_dirty());
    assert!(!app.has_unsaved_scans());
    let workspace = ScanWorkspace::load(&path)?;
    assert_eq!(workspace.pages.len(), 2);
    assert_eq!(
        workspace.image.read(Demo::HEALTH, 4)?,
        1000u32.to_le_bytes()
    );
    let scanned = workspace.pages[0].result().unwrap().image();
    assert_eq!(scanned.read(Demo::HEALTH, 4)?, 100u32.to_le_bytes());
    let original = std::fs::read(&path)?;
    for task in [
        FileTask::SaveSnapshot,
        FileTask::SaveSelection,
        FileTask::SaveScanReference,
        FileTask::SaveScanSession,
        FileTask::ExportTable,
    ] {
        app.save_document(task, path.clone(), true);
        assert!(app.status.is_error && app.status.message.contains("当前扫描工作区"));
        assert!(app.file_job.is_none());
        assert_eq!(std::fs::read(&path)?, original);
    }
    app.request_change(Confirmation::CloseTarget);
    assert!(app.snapshot().is_none());
    app.execute_file_task(FileTask::OpenScanWorkspace, path.clone(), 0);
    finish(&mut app);
    assert!(!app.status.is_error, "{}", app.status.message);
    assert_eq!(app.workspace_path, Some(path));
    assert_eq!(
        app.snapshot().unwrap().read(Demo::HEALTH, 4)?,
        1000u32.to_le_bytes()
    );
    assert!(app.live.is_none() && app.tutorial.is_none() && !app.has_table_freezes());
    assert!(!app.has_unsaved_scans());
    assert_eq!(app.settings.recent[0].task(), FileTask::OpenScanWorkspace);
    Ok(())
}

#[test]
fn malformed_or_cancelled_workspace_never_replaces_the_open_editor() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let valid = folder.path().join("valid.cework");
    let corrupt = folder.path().join("corrupt.cework");
    std::fs::write(&corrupt, [1, 2, 3])?;
    let mut studio = Studio::default();
    studio.start_tutorial();
    studio.save_document(FileTask::SaveScanWorkspace, valid.clone(), false);
    finish(&mut studio);
    assert!(valid.exists(), "{}", studio.status.message);
    studio.apply_patches(vec![Patch {
        address: Demo::HEALTH,
        bytes: 73u32.to_le_bytes().to_vec(),
    }])?;
    studio.execute_file_task(FileTask::OpenScanWorkspace, corrupt, 0);
    finish(&mut studio);
    assert!(studio.status.is_error);
    assert!(studio.confirmation.is_none());
    assert!(studio.snapshot_dirty());
    studio.execute_file_task(FileTask::OpenScanWorkspace, valid, 0);
    finish(&mut studio);
    assert!(matches!(
        studio.confirmation.take(),
        Some(Confirmation::ReplaceWorkspace(..))
    ));
    assert_eq!(
        studio.snapshot().unwrap().read(Demo::HEALTH, 4)?,
        73u32.to_le_bytes()
    );
    assert!(studio.tutorial.is_some());
    Ok(())
}

#[test]
fn nested_custom_layout_survives_ct_round_trip_and_failed_append() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let csx = dir.path().join("引用.CSX");
    let ct = dir.path().join("CT 布局.CT");
    let xml = r#"<Structures StructVersion="2">
        <Structure Name="起点"><Elements>
            <Element Description="子项" Offset="0" Vartype="Pointer" Bytesize="4" ChildStruct="节点一" ChildStructStart="4"/>
        </Elements></Structure>
        <Structure Name="节点一"><Elements>
            <Element Description="包含内联字段" Offset="4" Vartype="Pointer" Bytesize="4" Nested="1">
                <Structure Name="细节 &amp; 值"><Elements>
                    <Element Offset="2" Vartype="Custom" Customtype="自定" RustNumericFormat="i32be:2" Bytesize="4" Description="金额"/>
                </Elements></Structure>
            </Element>
        </Elements></Structure></Structures>"#;
    std::fs::write(&csx, xml)?;
    let layouts = ce_core::StructureLayout::load(&csx)?;
    assert!(layouts.warnings.is_empty(), "{:?}", layouts.warnings);
    let mut app = Studio::default();
    app.append_structure_layouts(layouts.layouts.clone())?;
    assert!(app.table_dirty);
    app.save_document(FileTask::ExportTable, ct.clone(), false);
    finish(&mut app);
    assert!(!app.status.is_error, "{}", app.status.message);
    assert!(!app.table_dirty);
    let loaded = Table::load(&ct)?;
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    assert_eq!(loaded.table.structures, layouts.layouts);
    let mut bytes = vec![0; 128];
    bytes[0..4].copy_from_slice(&0x2024u32.to_le_bytes());
    bytes[38..42].copy_from_slice(&1234i32.to_be_bytes());
    let image = Snapshot::new(0x2000, bytes)?;
    let bound =
        ce_core::resolve_structure(&loaded.table.structures, 0, &image, &[0x2000], &[0, 0])?;
    let vals = bound.layout.compare(&image, &bound.bases)?;
    assert_eq!(vals[0].samples[0].value.as_deref(), Some("12.34"));
    let old = app.table.clone();
    let mut conflicting = layouts.layouts.clone();
    conflicting[0].name = "新结构".into();
    conflicting[1].fields[0].offset = 99;
    assert!(app.append_structure_layouts(conflicting).is_err());
    assert_eq!(app.table, old);
    assert!(!app.table_dirty);
    Ok(())
}
