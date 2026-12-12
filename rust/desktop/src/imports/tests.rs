use super::*;
use crate::Tab;
use ce_core::Editor;
use std::fs;

fn app() -> Result<Studio> {
    Ok(Studio {
        editor: Some(Editor::new(Snapshot::new(0, vec![4, 0, 0, 0, 8, 0, 0, 0])?)),
        ..Studio::default()
    })
}

fn prepare_scan(studio: &mut Studio, dir: &tempfile::TempDir) -> Result<Session> {
    let addresses = dir.path().join("ADDRESSES.FIRST");
    let memory = dir.path().join("MEMORY.FIRST");
    fs::write(&addresses, b"\x06NORMAL\0\0\0\0")?;
    fs::write(&memory, [4, 0, 0, 0])?;
    studio.select_legacy_file(FileTask::ImportLegacyScan, addresses)?;
    assert!(studio.imports_modal_open());
    assert!(studio.imports.current.as_ref().unwrap().plan().is_err());
    studio.select_legacy_file(FileTask::ImportLegacyValues, memory)?;
    let mut session = studio.imports.current.take().unwrap();
    assert!(session.plan().is_err());
    session.width = Some(4);
    assert!(session.plan().is_err());
    let Draft::Scan { kind, .. } = &mut session.draft else {
        panic!()
    };
    *kind = "u32".into();
    Ok(session)
}

fn validate(session: &mut Session) -> Result<()> {
    session.start()?;
    let job = session.job.take().unwrap();
    session.ready = Some(
        job.receiver
            .recv_timeout(Duration::from_secs(10))
            .expect("import worker timeout")?,
    );
    Ok(())
}

#[test]
fn scan_requires_explicit_confirmation_and_guards_both_files() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut studio = app()?;
    let mut session = prepare_scan(&mut studio, &dir)?;
    validate(&mut session)?;
    assert!(studio.scanner.result().is_none());
    session.finish(&mut studio)?;
    assert_eq!(studio.scanner.result().unwrap().address(0), Some(0));
    assert!(studio.has_unsaved_scans());
    for name in ["ADDRESSES.FIRST", "MEMORY.FIRST"] {
        let path = dir.path().join(name);
        assert!(
            studio
                .check_save_destination(FileTask::SaveScanSession, &path, true)
                .is_err()
        );
        assert!(
            studio
                .check_save_destination(FileTask::SaveSnapshot, &path, true)
                .is_err()
        );
    }
    Ok(())
}

#[test]
fn reviewed_snapshot_must_still_be_the_active_capture() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut studio = app()?;
    let mut session = prepare_scan(&mut studio, &dir)?;
    validate(&mut session)?;
    studio.imports.current = Some(session);
    studio.editor = Some(Editor::new(Snapshot::new(0, vec![9; 8])?));
    studio.imports_ui(&egui::Context::default());
    assert!(!studio.imports_modal_open());
    assert!(studio.status.is_error);
    assert!(studio.scanner.result().is_none());
    Ok(())
}

#[test]
fn failed_checks_leave_original_scan_untouched() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut studio = app()?;
    let mut session = prepare_scan(&mut studio, &dir)?;
    validate(&mut session)?;
    session.finish(&mut studio)?;
    let other = tempfile::tempdir()?;
    let mut session = prepare_scan(&mut studio, &other)?;
    session.width = Some(8);
    assert!(validate(&mut session).is_err());
    assert_eq!(studio.scanner.result().unwrap().len(), 1);
    assert!(session.finish(&mut studio).is_err());
    assert_eq!(studio.scanner.result().unwrap().address(0), Some(0));
    Ok(())
}

#[test]
fn pointers_hold_source_guards_and_prompt_on_replacement() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let main = dir.path().join("data.PTR");
    let part = dir.path().join("data.PTR.results.0");
    fs::write(&main, [0xce, 2, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0])?;
    let mut row = [0; 20];
    row[..4].fill(0xff);
    row[12] = 1;
    fs::write(&part, row)?;
    let mut studio = app()?;
    for replacing in [false, true] {
        studio.select_legacy_file(FileTask::ImportLegacyPointers, main.clone())?;
        studio.select_legacy_file(FileTask::ImportLegacyValues, part.clone())?;
        assert!(
            studio
                .select_legacy_file(FileTask::ImportLegacyValues, part.clone())
                .is_err()
        );
        let mut session = studio.imports.current.take().unwrap();
        session.width = Some(4);
        let Draft::Pointers { target, .. } = &mut session.draft else {
            panic!()
        };
        *target = "4".into();
        validate(&mut session)?;
        session.finish(&mut studio)?;
        assert_eq!(studio.tab, Tab::Pointers);
        assert_eq!(studio.has_pointer_modal(), replacing);
        for path in [&main, &part] {
            assert!(
                studio
                    .check_save_destination(FileTask::SavePointers, path, true)
                    .is_err()
            );
        }
    }
    Ok(())
}
