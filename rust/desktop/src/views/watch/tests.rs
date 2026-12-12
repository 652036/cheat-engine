//! Real egui input frames exercise focus and modal guards; table actions go
//! through the same dispatcher used by toolbar buttons and keyboard events.
use super::*;
use ce_core::{Editor, SearchHit};
use egui::{Event, Key, Modifiers, RawInput};

fn app() -> Studio {
    let mut app = Studio {
        tab: Tab::Table,
        editor: Some(Editor::new(
            Snapshot::new(0x1000, vec![3, 5, 7, 9]).unwrap(),
        )),
        ..Default::default()
    };
    let ty = ValueType::new(Kind::U8, 1).unwrap();
    app.add_scan_hits(
        &[
            SearchHit {
                address: 0x1000,
                ty,
            },
            SearchHit {
                address: 0x1001,
                ty,
            },
        ],
        false,
    )
    .unwrap();
    app
}

fn key_event(key: Key, modifiers: Modifiers, repeat: bool) -> Event {
    Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat,
        modifiers,
    }
}

fn frame(ctx: &egui::Context, app: &mut Studio, focused: bool, events: Vec<Event>) {
    let input = RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(920.0, 640.0),
        )),
        focused,
        events,
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| {
        app.record_shortcuts(ctx);
        egui::CentralPanel::default().show(ctx, |ui| app.table_view(ui));
    });
}

#[test]
fn imported_hotkeys_require_individual_authorization_focus_and_no_repeat() {
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let mut app = app();
    let key = RecordHotkey {
        id: Some(1),
        action: RecordAction::Increase,
        keys: vec![17, 18, 72],
        value: "2".into(),
        description: "演示".into(),
        enabled_in_file: true,
        only_while_down: false,
    };
    for row in &mut app.table.entries {
        row.metadata.hotkeys.push(key.clone());
    }
    app.table = Table::parse(&app.table.to_xml().unwrap()).unwrap().table;
    app.table_changed();
    let ctrl_alt = Modifiers {
        ctrl: true,
        alt: true,
        command: true,
        ..Default::default()
    };
    let trigger = key_event(Key::H, ctrl_alt, false);
    frame(&ctx, &mut app, true, vec![trigger.clone()]);
    assert_eq!(app.snapshot().unwrap().bytes(), [3, 5, 7, 9]);
    app.record_action(&ctx, Action::Arm(0, key.clone()));
    app.record_action(&ctx, Action::Arm(1, key.clone()));
    assert_eq!(app.views.table.armed[&'H'].0, 0);
    assert!(app.status.is_error);
    let release = Event::Key {
        key: Key::H,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: ctrl_alt,
    };
    frame(
        &ctx,
        &mut app,
        false,
        vec![trigger.clone(), release.clone()],
    );
    frame(
        &ctx,
        &mut app,
        true,
        vec![
            key_event(
                Key::H,
                Modifiers {
                    shift: true,
                    ..ctrl_alt
                },
                false,
            ),
            release.clone(),
        ],
    );
    assert_eq!(app.snapshot().unwrap().bytes(), [3, 5, 7, 9]);
    frame(&ctx, &mut app, true, vec![trigger.clone()]);
    assert_eq!(app.snapshot().unwrap().bytes(), [5, 5, 7, 9]);
    // egui derives repeat from its key-down set. The release must follow
    // the repeated keydown to model an actual held key.
    frame(
        &ctx,
        &mut app,
        true,
        vec![key_event(Key::H, ctrl_alt, true), release.clone()],
    );

    assert_eq!(app.snapshot().unwrap().bytes(), [5, 5, 7, 9]);
    let editing = egui::Id::new("focused-entry-editor");
    let _ = ctx.run(RawInput::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let mut text = String::new();
            ui.add(egui::TextEdit::singleline(&mut text).id(editing))
                .request_focus();
        });
    });
    assert!(ctx.wants_keyboard_input());
    frame(&ctx, &mut app, true, vec![trigger.clone(), release.clone()]);
    assert_eq!(app.snapshot().unwrap().bytes(), [5, 5, 7, 9]);
    ctx.memory_mut(|memory| memory.surrender_focus(editing));
    app.record_action(&ctx, Action::Settings);
    frame(&ctx, &mut app, true, vec![trigger.clone(), release.clone()]);
    assert_eq!(app.snapshot().unwrap().bytes(), [5, 5, 7, 9]);
    app.record_action(&ctx, Action::Dismiss);
    app.views.table.modules.insert("base".into(), 0x1000);
    app.views.table.select(0, false);
    app.record_action(&ctx, Action::Capture);
    app.record_action(&ctx, Action::Freeze(Ids::from([0]), FreezeMode::Exact));
    assert!(app.has_table_freezes());
    app.views.table.same_layout_changed();
    assert!(!app.has_table_freezes());
    assert!(app.views.table.armed.is_empty());
    assert!(app.views.table.checkpoint.is_empty());
    assert_eq!(app.views.table.modules["base"], 0x1000);
    frame(&ctx, &mut app, true, vec![trigger, release]);
    assert_eq!(app.snapshot().unwrap().bytes(), [5, 5, 7, 9]);
    app.views.table.target_changed();
    assert!(app.views.table.modules.is_empty());
    app.record_action(&ctx, Action::Arm(0, key));
    assert_eq!(app.views.table.armed.len(), 1);
    app.table_changed();
    assert!(app.views.table.armed.is_empty());
}

#[test]
fn scan_to_dock_undo_redo_and_clipboard_review_preserve_tree_order() {
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let mut app = app();
    app.tab = Tab::Scan;
    app.settings.show_dock = false;
    let ty = ValueType::bits(3, 2).unwrap();
    let ids = app
        .add_scan_hits(
            &[
                SearchHit {
                    address: 0x1003,
                    ty,
                },
                SearchHit {
                    address: 0x1002,
                    ty,
                },
            ],
            true,
        )
        .unwrap();
    assert_eq!(ids, 2);
    assert!(app.tab == Tab::Scan && app.settings.show_dock);
    assert_eq!(app.views.table.multi, Ids::from([2, 3]));
    assert_eq!(app.table.entry(2).unwrap().value_type, Some(ty));
    app.record_action(&ctx, Action::Undo);
    assert_eq!(app.table.iter().count(), 2);
    app.record_action(&ctx, Action::Redo);
    assert_eq!(app.table.iter().count(), 4);
    assert_eq!(
        app.table.entry(3).unwrap().address,
        Some(Address::absolute(0x1002))
    );
    app.views.table.filter = "#3".into();
    app.views.table.select_all(&app.table);
    assert_eq!(app.views.table.multi, Ids::from([3]));
    app.record_action(&ctx, Action::Copy);
    let copy = app.views.table.clipboard.clone().unwrap().replace(
        "</CheatTable>",
        "<LuaScript>discard-me</LuaScript></CheatTable>",
    );
    app.record_action(&ctx, Action::Paste(Some(copy)));
    assert_eq!(app.table.iter().count(), 4);
    let Some(Dialog::Paste(import, _)) = app.views.table.dialog.as_deref() else {
        panic!("paste must be reviewed")
    };
    assert!(!import.warnings.is_empty());
    assert!(!import.table.to_xml().unwrap().contains("discard-me"));
    let table = import.table.clone();
    app.record_action(&ctx, Action::Insert(Box::new(table), Some(0)));
    assert_eq!(app.table.entry(0).unwrap().children[0].id, 4);
    app.record_action(&ctx, Action::Undo);
    assert!(app.table.entry(4).is_none());
}

#[test]
fn current_value_dialog_refuses_stale_data_and_escape_prompts_only_on_dirty_drafts() {
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let mut app = app();
    app.record_action(&ctx, Action::EditValue(0));
    assert!(!app.has_record_draft());
    frame(&ctx, &mut app, true, vec![]);
    frame(&ctx, &mut app, true, vec![]);
    let Some(Dialog::Value { value, .. }) = app.views.table.dialog.as_deref_mut() else {
        panic!("expected value dialog")
    };
    *value = "42".into();
    assert!(app.has_record_draft());
    frame(
        &ctx,
        &mut app,
        true,
        vec![key_event(Key::Escape, Modifiers::NONE, false)],
    );
    assert!(app.views.table.confirm_discard && app.has_record_modal());
    app.apply_patches(vec![ce_core::Patch {
        address: 0x1000,
        bytes: vec![9],
    }])
    .unwrap();
    app.record_action(&ctx, Action::ApplyValue(0, 0x1000, "3".into(), "42".into()));
    assert!(app.status.is_error);
    assert_eq!(app.snapshot().unwrap().bytes()[0], 9);
    app.record_action(&ctx, Action::Dismiss);
    app.record_action(&ctx, Action::Edit(0));
    assert!(!app.has_record_draft());
    frame(&ctx, &mut app, true, vec![]);
    frame(&ctx, &mut app, true, vec![]);
    frame(
        &ctx,
        &mut app,
        true,
        vec![key_event(Key::Escape, Modifiers::NONE, false)],
    );
    assert!(!app.has_record_modal());
}

#[test]
fn batch_capture_restore_and_alias_conflict_are_atomic() {
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let mut app = app();
    app.record_action(&ctx, Action::Capture);
    app.views.table.value_input = "12".into();
    app.record_action(&ctx, Action::Write);
    assert_eq!(app.snapshot().unwrap().bytes(), [12, 12, 7, 9]);
    app.record_action(&ctx, Action::Restore);
    assert_eq!(app.snapshot().unwrap().bytes(), [3, 5, 7, 9]);
    app.add_scan_entry(0x1000, ValueType::new(Kind::U8, 1).unwrap(), false);
    app.record_action(&ctx, Action::Freeze(Ids::from([0]), FreezeMode::Exact));
    app.views.table.value_input = "22".into();
    app.record_action(&ctx, Action::Write);
    assert!(app.status.is_error);
    assert_eq!(app.snapshot().unwrap().bytes(), [3, 5, 7, 9]);
    app.views.table.select(0, false);
    app.views.table.value_input = "17".into();
    app.record_action(&ctx, Action::Write);
    assert_eq!(app.snapshot().unwrap().bytes(), [17, 5, 7, 9]);
    assert!(!app.has_table_freezes());
}

#[test]
fn unbound_custom_types_cannot_arm_hotkeys_and_rebinding_keeps_exact_deltas() {
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let mut app = app();
    app.table = Table::parse(
        r#"<CheatTable CheatEngineTableVersion="45"><CheatEntries>
        <CheatEntry><ID>0</ID><VariableType>Custom</VariableType><CustomType>i32be:2</CustomType>
        <Address>1000</Address><Hotkeys><Hotkey><Action>Increase Value</Action>
        <Keys><Key>17</Key><Key>18</Key><Key>72</Key></Keys><Value>0.01</Value>
        </Hotkey></Hotkeys></CheatEntry></CheatEntries></CheatTable>"#,
    )
    .unwrap()
    .table;
    app.table_changed();
    let key = app.table.entry(0).unwrap().metadata.hotkeys[0].clone();
    app.record_action(&ctx, Action::Arm(0, key.clone()));
    assert!(app.status.is_error);
    assert!(app.views.table.armed.is_empty());
    app.record_action(&ctx, Action::Freeze(Ids::from([0]), FreezeMode::Exact));
    assert!(app.views.table.frozen.is_empty());
    let mut entry = app.table.entry(0).unwrap().clone();
    entry.value_type = Some(ValueType::new("i32be:2".parse().unwrap(), 0).unwrap());
    app.table.replace_record(0, entry).unwrap();
    app.table_changed();
    assert!(app.views.table.armed.is_empty());
    app.record_action(&ctx, Action::Arm(0, key));
    assert_eq!(app.views.table.armed[&'H'].0, 0);
    let modifiers = Modifiers {
        ctrl: true,
        alt: true,
        command: true,
        ..Default::default()
    };
    frame(
        &ctx,
        &mut app,
        true,
        vec![key_event(Key::H, modifiers, false)],
    );
    assert_eq!(app.snapshot().unwrap().bytes(), [3, 5, 7, 10]);
    app.table_changed();
    assert!(app.views.table.armed.is_empty());
}
#[test]
fn mixed_selection_rejects_unbound_custom_and_unspecified_codepage_before_commit() {
    let ctx = egui::Context::default();
    let mut studio = app();
    let xml = r#"<CheatTable CheatEngineTableVersion="45"><CheatEntries>
    <CheatEntry><ID>1</ID><VariableType>Byte</VariableType><Address>1000</Address></CheatEntry>
    <CheatEntry><ID>2</ID><VariableType>String</VariableType><Address>1001</Address><Length>3</Length><CodePage>1</CodePage></CheatEntry>
    <CheatEntry><ID>3</ID><VariableType>Custom</VariableType><CustomType>i32be</CustomType><Address>1000</Address></CheatEntry>
    </CheatEntries></CheatTable>"#;
    let import = Table::parse(xml).unwrap();
    studio.use_table(import, None);
    studio.show_warnings = false;
    let initial = studio.snapshot().unwrap().bytes().to_vec();
    for id in [2, 3] {
        for ids in [Ids::from([id]), Ids::from([1, id])] {
            studio.views.table.select_many(ids.clone(), Some(id), true);
            studio.views.table.value_input = "77".into();
            studio.record_action(&ctx, Action::Write);
            assert!(studio.status.is_error);
            assert_eq!(studio.snapshot().unwrap().bytes(), initial);
            assert!(!studio.snapshot_dirty());
            studio.record_action(&ctx, Action::Freeze(ids, FreezeMode::Exact));
            assert!(!studio.has_table_freezes());
            assert!(studio.status.is_error);
            studio.record_action(&ctx, Action::Capture);
            assert!(studio.status.is_error);
            assert!(studio.views.table.checkpoint.is_empty());
            studio.record_action(&ctx, Action::EditValue(id));
            assert!(studio.views.table.dialog.is_none());
            studio.record_action(&ctx, Action::Read);
            assert!(studio.status.is_error);
        }
    }
}

fn patch(address: u64, bytes: &[u8]) -> ce_core::Patch {
    ce_core::Patch {
        address,
        bytes: bytes.to_vec(),
    }
}

#[test]
fn a_clean_empty_table_is_disabled_but_deleting_the_last_record_can_be_saved() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let output = directory.path().join("empty.CT");
    let ctx = egui::Context::default();
    let mut studio = Studio::default();
    assert!(!studio.can_export_table());
    studio.add_scan_entry(0x1000, ValueType::new(Kind::U8, 1)?, false);
    assert!(studio.can_export_table());
    studio.record_action(&ctx, Action::Remove);
    assert!(studio.table.is_empty() && studio.table_dirty);
    assert!(studio.can_export_table());
    studio.save_document(FileTask::ExportTable, output.clone(), false);
    let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while studio.file_job.is_some() {
        studio.poll_file_job();
        assert!(std::time::Instant::now() < end, "CT save did not finish");
        std::thread::sleep(std::time::Duration::from_millis(4));
    }
    assert!(!studio.table_dirty);
    assert!(!studio.can_export_table());
    assert!(Table::load(&output)?.table.is_empty());
    studio.record_action(&ctx, Action::Undo);
    assert_eq!(studio.table.iter().count(), 1);
    assert!(studio.can_export_table());
    Ok(())
}

#[test]
fn manual_memory_or_scan_patch_conflicts_are_rejected_before_any_bytes_or_history_change() {
    let ctx = egui::Context::default();
    let mut studio = app();
    studio.record_action(&ctx, Action::Freeze(Ids::from([0]), FreezeMode::Exact));
    let attempted = vec![patch(0x1002, &[17, 18]), patch(0x1000, &[78])];
    let error = studio.apply_patches(attempted).unwrap_err().to_string();
    assert!(error.contains("1000") && error.contains("#0") && error.contains("解冻"));
    assert_eq!(studio.snapshot().unwrap().bytes(), [3, 5, 7, 9]);
    assert!(!studio.snapshot_dirty());
    assert!(studio.has_table_freezes());
    assert!(!studio.editor.as_ref().unwrap().can_undo());
    studio.refresh_table_freezes();
    studio.edit_history(false);
    assert!(!studio.snapshot_dirty());
    // Unchanged bytes in an otherwise useful raw patch do not conflict.
    assert!(studio.apply_patches(vec![patch(0x1000, &[3, 44])]).unwrap());
    studio.refresh_table_freezes();
    assert_eq!(studio.snapshot().unwrap().bytes(), [3, 44, 7, 9]);
    studio.edit_history(false);
    assert_eq!(studio.snapshot().unwrap().bytes(), [3, 5, 7, 9]);
    assert!(studio.has_table_freezes());
}

#[test]
fn undo_and_redo_conflicts_never_pop_the_request_and_can_retry_after_thaw() {
    let ctx = egui::Context::default();
    let mut studio = app();
    studio
        .apply_patches(vec![patch(0x1000, &[44]), patch(0x1002, &[88])])
        .unwrap();
    studio.record_action(&ctx, Action::Freeze(Ids::from([0, 1]), FreezeMode::Exact));
    let before = studio
        .editor
        .as_ref()
        .unwrap()
        .history_patches(false)
        .unwrap()
        .to_vec();
    for _ in 0..2 {
        studio.edit_history(false);
        studio.refresh_table_freezes();
        assert!(studio.status.is_error && studio.status.message.contains("撤销"));
        assert_eq!(studio.snapshot().unwrap().bytes(), [44, 5, 88, 9]);
        let editor = studio.editor.as_ref().unwrap();
        assert_eq!(editor.history_patches(false).unwrap(), before);
        assert!(!editor.can_redo());
        assert_eq!(studio.views.table.frozen.len(), 2);
    }
    studio.record_action(&ctx, Action::Thaw(Ids::from([0])));
    studio.edit_history(false);
    assert_eq!(studio.snapshot().unwrap().bytes(), [3, 5, 7, 9]);
    assert!(!studio.snapshot_dirty());
    studio.record_action(
        &ctx,
        Action::Freeze(Ids::from([0]), FreezeMode::AllowIncrease),
    );
    studio.edit_history(true);
    assert!(studio.status.is_error && studio.status.message.contains("重做"));
    assert_eq!(studio.snapshot().unwrap().bytes(), [3, 5, 7, 9]);
    let editor = studio.editor.as_ref().unwrap();
    assert!(editor.can_redo() && !editor.can_undo());
    assert!(!studio.snapshot_dirty());
    studio.record_action(&ctx, Action::Thaw(Ids::from([0])));
    studio.edit_history(true);
    assert_eq!(studio.snapshot().unwrap().bytes(), [44, 5, 88, 9]);
    assert!(studio.snapshot_dirty());
    assert_eq!(studio.views.table.frozen.mode(1), Some(FreezeMode::Exact));
}

#[test]
fn raw_and_typed_writes_respect_disjoint_bits_on_the_same_byte() {
    let ctx = egui::Context::default();
    let mut studio = app();
    studio.table.entries[0].value_type = Some(ValueType::bits(0, 2).unwrap());
    studio.table.entries[1].value_type = Some(ValueType::bits(3, 2).unwrap());
    studio.table.entries[1].address = Some(Address::absolute(0x1000));
    studio.record_action(&ctx, Action::Freeze(Ids::from([0]), FreezeMode::Exact));
    assert!(
        studio
            .apply_patches(vec![patch(0x1000, &[0b10000011])])
            .unwrap()
    );
    assert!(
        studio
            .apply_patches(vec![patch(0x1000, &[0b10000001])])
            .is_err()
    );
    studio.edit_history(false);
    assert_eq!(studio.snapshot().unwrap().bytes()[0], 3);
    studio.edit_history(true);
    assert_eq!(studio.snapshot().unwrap().bytes()[0], 0b10000011);
    studio.views.table.select(1, false);
    studio.views.table.value_input = "2".into();
    studio.record_action(&ctx, Action::Write);
    studio.refresh_table_freezes();
    assert_eq!(studio.snapshot().unwrap().bytes()[0], 0b10010011);
    assert_eq!(studio.views.table.frozen.mode(0), Some(FreezeMode::Exact));
    studio.views.table.select(0, false);
    studio.views.table.value_input = "0".into();
    studio.record_action(&ctx, Action::Write);
    assert_eq!(studio.snapshot().unwrap().bytes()[0], 0b10010000);
    assert!(!studio.has_table_freezes());
}

#[test]
fn checkpoint_restore_never_releases_a_selected_lock_when_an_alias_conflicts() {
    let ctx = egui::Context::default();
    let mut studio = app();
    studio.add_scan_entry(0x1001, ValueType::new(Kind::U8, 1).unwrap(), false);
    studio
        .views
        .table
        .select_many(Ids::from([0, 1]), Some(0), false);
    studio.record_action(&ctx, Action::Capture);
    studio.apply_patches(vec![patch(0x1000, &[9, 10])]).unwrap();
    studio.record_action(&ctx, Action::Freeze(Ids::from([0, 2]), FreezeMode::Exact));
    studio.record_action(&ctx, Action::Restore);
    assert!(studio.status.is_error && studio.status.message.contains("#2"));
    assert_eq!(studio.views.table.frozen.len(), 2);
    assert_eq!(studio.snapshot().unwrap().bytes(), [9, 10, 7, 9]);
    studio.record_action(&ctx, Action::Thaw(Ids::from([2])));
    studio.record_action(&ctx, Action::Restore);
    assert_eq!(studio.snapshot().unwrap().bytes(), [3, 5, 7, 9]);
    assert!(!studio.has_table_freezes());
}

#[test]
fn remote_publication_can_change_a_lock_and_only_the_freeze_plan_may_correct_it() -> Result<()> {
    use std::{
        io, thread,
        time::{Duration, Instant},
    };
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("records.cebuf");
    let mut host = ce_core::LiveHost::create(
        &path,
        Snapshot::new(0x1000, vec![3, 5])?,
        vec![ce_core::LiveRange {
            address: 0x1000,
            len: 2,
        }],
    )?;
    let ctx = egui::Context::default();
    let mut studio = Studio::default();
    let deadline = Instant::now() + Duration::from_secs(5);
    studio.connect_live(path);
    while studio.file_job.is_some() {
        studio.poll_file_job();
        assert!(Instant::now() < deadline, "connection timed out");
        thread::sleep(Duration::from_millis(4));
    }
    studio.add_scan_entry(0x1000, ValueType::new(Kind::U8, 1)?, false);
    studio.record_action(&ctx, Action::Freeze(Ids::from([0]), FreezeMode::Exact));
    assert!(
        studio
            .apply_patches(vec![patch(0x1000, &[66, 77])])
            .is_err()
    );
    assert!(!studio.live.as_ref().unwrap().pending());
    assert!(host.poll()?.is_none());
    host.publish(Snapshot::new(0x1000, vec![66, 77])?)?;
    while studio.snapshot().unwrap().bytes() != [66, 77] {
        studio.poll_live(&ctx);
        assert!(Instant::now() < deadline, "host update timed out");
        thread::sleep(Duration::from_millis(8));
    }
    assert!(studio.has_table_freezes());
    studio.refresh_table_freezes();
    assert!(studio.live.as_ref().unwrap().pending());
    while studio.live.as_ref().unwrap().pending() {
        studio.poll_live(&ctx);
        match host.poll() {
            Ok(_) => {}
            Err(Error::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error),
        }
        assert!(Instant::now() < deadline, "host acknowledgement timed out");
        thread::sleep(Duration::from_millis(8));
    }
    assert_eq!(host.state().snapshot.bytes(), [3, 77]);
    assert_eq!(studio.snapshot().unwrap().bytes(), [3, 77]);
    assert!(studio.has_table_freezes());
    assert!(!studio.snapshot_dirty());
    Ok(())
}
