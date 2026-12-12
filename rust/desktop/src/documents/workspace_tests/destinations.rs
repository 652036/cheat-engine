//! Exercise real file jobs and the two phases of the overwrite prompt. None of
//! these fixtures use a suffix to infer an already open document's ownership.
use super::*;
use FileTask::*;
use std::fs;

fn blocked(app: &mut Studio, task: FileTask, path: &Path, why: &str) -> Result<()> {
    let original = fs::read(path)?;
    let recent = app.settings.recent.clone();
    for overwrite in [false, true] {
        app.save_document(task, path.to_owned(), overwrite);
        assert!(
            app.status.is_error && app.status.message.contains(why),
            "{task:?}, overwrite={overwrite}: {}",
            app.status.message
        );
        assert!(app.file_job.is_none() && !app.structure_job_running());
        assert!(app.confirmation.is_none());
        assert_eq!(app.settings.recent, recent);
        assert_eq!(fs::read(path)?, original);
    }
    Ok(())
}

#[test]
fn lossy_ct_is_protected_even_after_saving_a_separate_table() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let ct = directory.path().join("原件.CT");
    let copy = directory.path().join("副本.CT");
    let xml = Demo::new()?.table()?.to_xml()?.replace(
        "</CheatTable>",
        "<SessionNote>important</SessionNote></CheatTable>",
    );
    fs::write(&ct, &xml)?;
    let mut app = Studio::default();
    app.start_tutorial();
    app.execute_file_task(ImportTable, ct.clone(), 0);
    finish(&mut app);
    assert!(app.show_warnings && !app.warnings.is_empty());
    app.show_warnings = false;
    app.mark_table_dirty();
    blocked(&mut app, SaveSnapshot, &ct, "CT 原件")?;
    blocked(&mut app, ExportTable, &ct, "CT 原件")?;
    assert!(app.table_dirty);
    app.save_document(ExportTable, copy.clone(), false);
    finish(&mut app);
    assert_eq!(app.table_path.as_deref(), Some(copy.as_path()));
    assert!(!app.table_dirty);
    blocked(&mut app, SaveSelection, &ct, "CT 原件")?;
    blocked(&mut app, SaveSnapshot, &copy, "当前地址表")?;
    assert_eq!(fs::read_to_string(&ct)?, xml);
    app.request_change(Confirmation::NewTable);
    assert!(app.check_save_destination(SaveSnapshot, &ct, true).is_ok());
    Ok(())
}

#[test]
fn scanning_a_saved_session_cannot_turn_it_into_a_raw_snapshot() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let session = directory.path().join("original.cescan");
    let next = directory.path().join("renamed.cescan");
    let mut first = Studio::default();
    first.start_tutorial();
    first.start_scan();
    finish(&mut first);
    first.save_document(SaveScanSession, session.clone(), false);
    finish(&mut first);
    blocked(&mut first, SaveSnapshot, &session, "扫描会话")?;
    let mut app = Studio::default();
    app.execute_file_task(OpenScanSession, session.clone(), 0);
    finish(&mut app);
    assert!(app.active_path.is_none());
    assert_eq!(app.scanner.result().map(Search::len), Some(6));
    blocked(&mut app, SaveSnapshot, &session, "扫描会话")?;
    blocked(&mut app, ExportTable, &session, "扫描会话")?;
    assert_eq!(Search::load(&session)?.len(), 6);
    app.save_document(SaveScanSession, next.clone(), false);
    finish(&mut app);
    assert!(
        app.check_save_destination(SaveSnapshot, &session, true)
            .is_ok()
    );
    blocked(&mut app, SaveSnapshot, &next, "扫描会话")?;
    app.request_change(Confirmation::CloseTarget);
    assert!(app.confirmation.is_none());
    assert!(
        app.check_save_destination(SaveSnapshot, &next, true)
            .is_ok()
    );
    Ok(())
}

#[test]
fn active_inputs_survive_cross_format_exports_and_same_format_cancel_or_failure() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    Demo::new()?.write(root)?;
    let raw = root.join("initial.bin");
    let reference = root.join("damaged.bin");
    let ct = root.join("tutorial.CT");
    let lua = root.join("script.lua");
    let layout = root.join("layout.CSX");
    fs::write(&lua, "return 1")?;
    fs::write(
        &layout,
        r#"<Structures><Structure Name="S"><Elements><Element
        Description="A" Offset="0" Vartype="Byte" Bytesize="1"/></Elements></Structure></Structures>"#,
    )?;
    let mut app = Studio::default();
    for (task, path) in [
        (OpenSnapshot, &raw),
        (ImportTable, &ct),
        (OpenScript, &lua),
        (ImportStructure, &layout),
        (CompareSnapshot, &reference),
    ] {
        app.execute_file_task(task, path.clone(), Demo::BASE);
        finish(&mut app);
        assert!(!app.status.is_error, "{}", app.status.message);
    }
    for (task, path, label) in [
        (ExportTable, &raw, "当前快照"),
        (SaveScript, &raw, "当前快照"),
        (SaveScanWorkspace, &raw, "当前快照"),
        (SaveSelection, &raw, "当前快照"),
        (SaveSnapshot, &ct, "当前地址表"),
        (SaveSnapshot, &lua, "当前 Lua 脚本"),
        (SaveSnapshot, &layout, "当前结构布局"),
        (SaveSnapshot, &reference, "内存对比"),
    ] {
        blocked(&mut app, task, path, label)?;
    }
    for (task, path) in [
        (SaveSnapshot, &raw),
        (SaveScript, &lua),
        (ExportStructure, &layout),
        (ExportTable, &ct),
    ] {
        app.save_document(task, path.clone(), false);
        finish(&mut app);
        assert!(
            matches!(app.confirmation.take(), Some(Confirmation::Overwrite(k, ref dest)) if k == task && dest == path),
            "{}",
            app.status.message
        );
    }
    app.apply_patches(vec![Patch {
        address: Demo::HEALTH,
        bytes: 999_u32.to_le_bytes().to_vec(),
    }])?;
    app.save_document(SaveSnapshot, root.join("absent/output.bin"), false);
    finish(&mut app);
    assert!(app.status.is_error && app.snapshot_dirty());
    assert_eq!(app.active_path.as_deref(), Some(raw.as_path()));
    app.save_document(SaveSnapshot, raw.clone(), false);
    finish(&mut app);
    let confirmed = app
        .confirmation
        .take()
        .expect("explicit same-type overwrite");
    app.apply_change(confirmed);
    finish(&mut app);
    assert!(!app.snapshot_dirty());
    assert_eq!(
        Snapshot::load(&raw, Demo::BASE)?.read(Demo::HEALTH, 4)?,
        999_u32.to_le_bytes()
    );
    let new_path = root.join("copy.bin");
    app.save_document(SaveSnapshot, new_path.clone(), false);
    finish(&mut app);
    assert!(app.check_save_destination(ExportTable, &raw, true).is_ok());
    blocked(&mut app, ExportTable, &new_path, "当前快照")?;
    app.request_change(Confirmation::CloseTarget);
    assert!(app.memory_reference_path().is_none());
    assert!(
        app.check_save_destination(ExportTable, &new_path, true)
            .is_ok()
    );
    blocked(&mut app, SaveSnapshot, &ct, "当前地址表")?;
    Ok(())
}

#[test]
fn a_moved_source_directory_does_not_block_rescue_to_a_new_file() -> Result<()> {
    let root = tempfile::tempdir()?;
    let input = root.path().join("source");
    let rescue = root.path().join("rescue.bin");
    Demo::new()?.write(&input)?;
    let mut app = Studio::default();
    app.start_tutorial();
    app.execute_file_task(ImportTable, input.join("tutorial.CT"), 0);
    finish(&mut app);
    fs::rename(&input, root.path().join("moved"))?;
    app.save_document(SaveSnapshot, rescue.clone(), false);
    finish(&mut app);
    assert!(!app.status.is_error, "{}", app.status.message);
    assert_eq!(app.snapshot().unwrap().bytes(), fs::read(rescue)?);
    Ok(())
}

#[cfg(unix)]
#[test]
fn aliases_are_checked_again_after_the_user_approves_an_overwrite() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    Demo::new()?.write(root)?;
    let ct = root.join("tutorial.CT");
    let alias = root.join("alias.bin");
    let destination = root.join("output.bin");
    let bytes = fs::read(&ct)?;
    std::os::unix::fs::symlink(&ct, &alias)?;
    fs::write(&destination, [1, 2, 3])?;
    let mut app = Studio::default();
    app.start_tutorial();
    app.execute_file_task(ImportTable, ct.clone(), 0);
    finish(&mut app);
    blocked(&mut app, SaveSnapshot, &alias, "当前地址表")?;
    app.save_document(SaveSnapshot, destination.clone(), false);
    finish(&mut app);
    let approved = app.confirmation.take().expect("unrelated path initially");
    fs::rename(&destination, root.join("old.bin"))?;
    fs::hard_link(&ct, &destination)?;
    app.apply_change(approved);
    assert!(app.status.is_error && app.status.message.contains("当前地址表"));
    assert!(app.file_job.is_none() && app.confirmation.is_none());
    assert_eq!(fs::read(&destination)?, bytes);
    assert_eq!(fs::read(ct)?, bytes);
    Ok(())
}

#[test]
fn imported_pointer_parts_and_current_result_are_distinct_document_owners() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let header = directory.path().join("layout.PTR");
    let part = directory.path().join("layout.PTR.results.0");
    let result = directory.path().join("layout.ceptr");
    fs::write(&header, b"header")?;
    fs::write(&part, b"part")?;
    let mut app = Studio::default();
    app.start_tutorial();
    let mut address = ce_core::Address::absolute(Demo::POINTER_ROOT);
    address.offsets = Demo::POINTER_OFFSETS.to_vec();
    let set = ce_core::PointerSet::new(
        app.snapshot().unwrap(),
        Demo::HEALTH,
        8,
        ce_core::PointerResults {
            paths: vec![address],
            truncated: false,
        },
    )?;
    app.install_imported_pointers(set, vec![header.clone(), part.clone()])?;
    blocked(&mut app, SavePointers, &header, "原版 CE 数据")?;
    blocked(&mut app, SaveSnapshot, &part, "原版 CE 数据")?;
    app.save_document(SavePointers, result.clone(), false);
    finish(&mut app);
    assert_eq!(ce_core::PointerSet::load(&result)?.results.paths.len(), 1);
    blocked(&mut app, SaveSnapshot, &result, "当前指针结果")?;
    assert!(
        app.check_save_destination(SavePointers, &result, true)
            .is_ok()
    );
    app.request_change(Confirmation::CloseTarget);
    assert!(
        app.check_save_destination(SaveSnapshot, &result, true)
            .is_ok()
    );
    assert!(
        app.check_save_destination(SaveSnapshot, &part, true)
            .is_ok()
    );
    Ok(())
}

#[test]
fn inspected_files_stay_protected_on_failure_and_release_only_after_successful_replacement()
-> Result<()> {
    let directory = tempfile::tempdir()?;
    let original = directory.path().join("sample.core");
    let newer = directory.path().join("second.core");
    let binary = directory.path().join("sample.elf");
    let invalid = directory.path().join("bad.core");
    // Minimal 32-bit ELF core with a 4-byte, file-backed PT_LOAD at 0x2000.
    let mut bytes = [0u8; 100];
    bytes[..7].copy_from_slice(b"\x7fELF\x01\x01\x01");
    for (offset, value) in [(16, 4u16), (18, 3), (40, 52), (42, 32), (44, 1)] {
        bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }
    for (offset, value) in [
        (20, 1u32),
        (28, 64),
        (64, 1),
        (68, 96),
        (72, 0x2000),
        (80, 4),
        (84, 4),
        (88, 6),
    ] {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    fs::write(&original, bytes)?;
    fs::write(&newer, bytes)?;
    fs::write(&binary, bytes)?;
    fs::write(&invalid, [1])?;
    let mut app = Studio::default();
    app.start_tutorial();
    app.execute_file_task(OpenDump, original.clone(), 0);
    finish(&mut app);
    assert_eq!(
        app.dump_source_path(),
        Some(original.as_path()),
        "{}",
        app.status.message
    );
    app.execute_file_task(OpenAnalysis, binary.clone(), 0);
    finish(&mut app);
    assert_eq!(
        app.binary_source_path(),
        Some(binary.as_path()),
        "{}",
        app.status.message
    );
    blocked(&mut app, SaveSnapshot, &binary, "二进制文件")?;
    app.execute_file_task(OpenDump, invalid, 0);
    finish(&mut app);
    assert!(app.status.is_error);
    blocked(&mut app, SaveSnapshot, &original, "转储原件")?;
    app.execute_file_task(OpenDump, newer.clone(), 0);
    finish(&mut app);
    blocked(&mut app, SaveSelection, &newer, "转储原件")?;
    assert!(
        app.check_save_destination(SaveSnapshot, &original, true)
            .is_ok()
    );
    Ok(())
}
