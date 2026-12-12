use super::*;
use ce_core::{Demo, LiveHost, LiveRange, Patch, extensions::Registry};
use std::{fs, time::Instant};

fn studio() -> Studio {
    let mut app = Studio::default();
    app.start_tutorial();
    app.tab = Tab::Extensions;
    app.replace_draft(Draft {
        source: TUTORIAL.to_owned(),
        preview: true,
        path: None,
    });
    app
}

fn hp(app: &Studio) -> u32 {
    u32::from_le_bytes(
        app.snapshot()
            .unwrap()
            .read(Demo::HEALTH, 4)
            .unwrap()
            .try_into()
            .unwrap(),
    )
}

fn wait_for_script(app: &mut Studio) {
    let ctx = egui::Context::default();
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.extensions.worker.is_some() {
        app.poll_extensions(&ctx);
        assert!(Instant::now() < deadline, "script worker did not finish");
        thread::yield_now();
    }
}

fn preview(app: &mut Studio) {
    app.start_script().unwrap();
    wait_for_script(app);
    assert!(app.extensions.error.is_none(), "{:?}", app.extensions.error);
    let batch = app.extensions.review.as_ref().unwrap();
    assert_eq!(batch.report.changes().len(), 2);
    assert_eq!(hp(app), 100);
    assert!(!app.snapshot_dirty());
}

#[test]
fn explicit_confirmation_groups_edits_in_the_native_history() -> Result<()> {
    let mut app = studio();
    preview(&mut app);
    app.extensions.prompt = Some(Prompt::Apply);
    assert!(app.has_extension_modal());
    let prompt = app.extensions.prompt.take().unwrap();
    assert_eq!(hp(&app), 100);
    app.confirm_extension(prompt)?;
    assert_eq!(hp(&app), 1000);
    assert_eq!(
        app.snapshot().unwrap().read(Demo::FLOAT, 4)?,
        42.5f32.to_le_bytes()
    );
    assert!(app.snapshot_dirty());
    app.edit_history(false);
    assert_eq!(hp(&app), 100);
    assert_eq!(
        app.snapshot().unwrap().read(Demo::FLOAT, 4)?,
        37.5f32.to_le_bytes()
    );
    assert!(!app.snapshot_dirty());
    app.edit_history(true);
    assert_eq!(hp(&app), 1000);
    assert!(app.apply_script().is_err());
    Ok(())
}

#[test]
fn changing_image_source_permissions_table_or_script_invalidates_the_batch() -> Result<()> {
    let mut app = studio();
    preview(&mut app);
    app.extensions.prompt = Some(Prompt::Apply);
    app.replace_target(Demo::new()?.initial().clone(), None, false);
    assert!(!app.has_extension_modal());
    assert!(app.extensions.review.is_none());
    assert!(app.apply_script().is_err());
    preview(&mut app);
    app.table.comments = "a different table".into();
    assert!(app.apply_script().is_err());
    preview(&mut app);
    app.extensions.draft.source.push('\n');
    assert!(app.apply_script().is_err());
    preview(&mut app);
    app.extensions.draft.preview = false;
    assert!(app.apply_script().is_err());
    app.extensions.draft.preview = true;
    preview(&mut app);
    app.apply_patches(vec![Patch {
        address: Demo::HEALTH,
        bytes: 99u32.to_le_bytes().to_vec(),
    }])?;
    assert!(app.apply_script().is_err());
    assert_eq!(hp(&app), 99);
    Ok(())
}

#[test]
fn the_worker_cannot_publish_after_cancellation_or_a_switch() -> Result<()> {
    let mut app = studio();
    app.start_script()?;
    app.extensions.worker.as_ref().unwrap().control.cancel();
    wait_for_script(&mut app);
    assert!(app.extensions.review.is_none());
    assert_eq!(hp(&app), 100);
    app.start_script()?;
    app.replace_target(Demo::new()?.damaged().clone(), None, false);
    assert!(app.extensions.worker.is_none());
    assert!(app.extensions.review.is_none());
    assert_eq!(hp(&app), 73);
    Ok(())
}

#[test]
fn a_writable_cooperative_session_still_excludes_scripts() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("isolated.cebuf");
    let mut app = studio();
    preview(&mut app);
    let _host = LiveHost::create(
        &path,
        Demo::new()?.initial().clone(),
        vec![LiveRange {
            address: Demo::HEALTH,
            len: 4,
        }],
    )?;
    app.connect_live(path);
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.file_job.is_some() {
        app.poll_file_job();
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    assert!(app.live.is_some());
    assert!(app.can_write_range(Demo::HEALTH, 4));
    assert!(app.extensions.review.is_none());
    assert!(app.start_script().is_err());
    assert!(app.apply_script().is_err());
    assert!(!app.live.as_ref().unwrap().pending());
    assert_eq!(hp(&app), 100);
    Ok(())
}

#[test]
fn installation_enablement_execution_and_application_are_distinct_decisions() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut app = studio();
    let registry = Registry::new(temp.path().join("plugins"));
    app.extensions.library.registry = Some(registry.clone());
    let manifest = Manifest::parse(include_str!("../../../examples/extensions/tutorial.json"))?;
    let path = temp.path().join("sample.json");
    manifest.save(&path, false)?;
    app.extension_file(FileTask::ImportPlugin, path.clone(), false);
    assert!(registry.list()?.is_empty());
    let prompt = app.extensions.prompt.take().unwrap();
    // Swapping the original import file does not replace the reviewed copy.
    fs::write(&path, b"invalid")?;
    app.confirm_extension(prompt)?;
    let item = app.extensions.selected_plugin().unwrap().clone();
    assert!(!item.enabled);
    assert_eq!(item.manifest, manifest);
    assert!(app.start_script().is_err());
    assert!(
        app.confirm_extension(Prompt::Enable {
            item: item.clone(),
            allow_preview: false
        })
        .is_err()
    );
    assert!(!registry.resolve(&manifest.id)?.enabled);
    app.confirm_extension(Prompt::Enable {
        item,
        allow_preview: true,
    })?;
    assert!(app.extensions.worker.is_none());
    assert!(app.extensions.review.is_none());
    assert!(registry.resolve(&manifest.id)?.enabled);
    preview(&mut app);
    registry.set_enabled(&manifest.id, false)?;
    assert!(app.apply_script().is_err());
    registry.set_enabled(&manifest.id, true)?;
    preview(&mut app);
    let mut altered = manifest.clone();
    altered.source.push_str("\n-- altered");
    registry.install(altered, true)?;
    registry.set_enabled(&manifest.id, true)?;
    assert!(app.apply_script().is_err());
    assert!(app.start_script().is_err());
    assert_eq!(hp(&app), 100);
    app.refresh_library();
    preview(&mut app);
    app.confirm_extension(Prompt::Apply)?;
    assert_eq!(hp(&app), 1000);
    Ok(())
}

#[test]
fn open_and_save_never_run_code_or_discard_a_modified_script() -> Result<()> {
    let mut app = studio();
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("脚本.lua");
    let other = temp.path().join("第二个.lua");
    app.save_lua(path.clone(), false)?;
    assert_eq!(fs::read_to_string(&path)?, TUTORIAL);
    app.extensions.draft.source.push_str("\n-- preserved");
    assert!(app.has_unsaved_extensions());
    fs::write(&other, "error('do not run on open')")?;
    app.extension_file(FileTask::OpenScript, other.clone(), false);
    assert!(app.has_extension_modal());
    assert!(app.has_unsaved_extensions());
    assert!(app.extensions.draft.source.ends_with("-- preserved"));
    let prompt = app.extensions.prompt.take().unwrap();
    app.confirm_extension(prompt)?;
    assert_eq!(app.extensions.draft.source, "error('do not run on open')");
    assert!(!app.extensions.draft.preview);
    assert!(!app.has_unsaved_extensions());
    assert!(app.extensions.error.is_none());
    assert!(app.extensions.worker.is_none());
    app.active_path = Some(path.clone());
    assert!(app.save_lua(path.clone(), true).is_err());
    assert_eq!(fs::read_to_string(&path)?, TUTORIAL);
    assert!(
        app.save_lua(temp.path().join("snapshot.bin"), true)
            .is_err()
    );
    Ok(())
}

#[test]
fn library_export_preserves_the_open_editor_but_the_editor_can_save_its_own_file() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut app = studio();
    let path = temp.path().join("editor.lua");
    let original = "return 321";
    fs::write(&path, original)?;
    app.extension_file(FileTask::OpenScript, path.clone(), false);
    app.extensions.library.registry = Some(Registry::new(temp.path().join("plugins")));
    let manifest = Manifest::parse(include_str!("../../../examples/extensions/tutorial.json"))?;
    let plugin = temp.path().join("plugin.json");
    manifest.save(&plugin, false)?;
    app.extension_file(FileTask::ImportPlugin, plugin, false);
    let install = app.extensions.prompt.take().expect("plugin review");
    app.confirm_extension(install)?;
    assert!(app.extensions.page == Page::Library);
    assert_eq!(app.extensions.selected_plugin().unwrap().manifest, manifest);

    for overwrite in [false, true] {
        app.extension_file(FileTask::SaveScript, path.clone(), overwrite);
        assert!(app.status.is_error && app.status.message.contains("当前 Lua 脚本"));
        assert!(app.confirmation.is_none());
        assert_eq!(fs::read_to_string(&path)?, original);
    }
    #[cfg(unix)]
    {
        let alias = temp.path().join("alias.lua");
        std::os::unix::fs::symlink(&path, &alias)?;
        app.save_document(FileTask::SaveScript, alias.clone(), true);
        assert!(app.status.is_error);
        assert_eq!(fs::read_to_string(alias)?, original);
    }
    let copy = temp.path().join("plugin-copy.lua");
    app.save_document(FileTask::SaveScript, copy.clone(), false);
    assert_eq!(fs::read_to_string(copy)?, manifest.source);
    assert_eq!(app.script_source_path(), Some(path.as_path()));
    assert_eq!(app.extensions.draft.source, original);
    assert!(!app.has_unsaved_extensions());

    app.extensions.page = Page::Editor;
    app.extensions.draft.source.push_str("\n-- revision");
    app.save_document(FileTask::SaveScript, path.clone(), false);
    let confirmed = app
        .confirmation
        .take()
        .expect("editor overwrite requires consent");
    assert!(app.has_unsaved_extensions());
    assert_eq!(fs::read_to_string(&path)?, original);
    app.apply_change(confirmed);
    assert_eq!(fs::read_to_string(&path)?, app.extensions.draft.source);
    assert!(!app.has_unsaved_extensions());
    Ok(())
}
