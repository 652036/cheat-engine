use ce_core::{
    Address, AddressBase, DropDown, Editor, FreezeBook, FreezeMode, Kind, ModuleMap, RecordAction,
    RecordHotkey, RecordMove, RecordOffset, Snapshot, StructureField, StructureLayout, Table,
    TableEntry, ValueType,
};
use std::collections::{BTreeMap, BTreeSet};

fn row(id: u64, address: &str, kind: Kind) -> TableEntry {
    TableEntry {
        id,
        description: format!("条目{id}"),
        value_type: Some(ValueType::new(kind, 1).unwrap()),
        address: Some(Address::parse(address).unwrap()),
        ..Default::default()
    }
}

fn document(entries: Vec<TableEntry>) -> Table {
    Table {
        entries,
        ..Default::default()
    }
}
fn ids(ids: &[u64]) -> BTreeSet<u64> {
    ids.iter().copied().collect()
}
fn byte_list() -> DropDown {
    let mut list = DropDown::parse("0:关闭\nA:开启\n*:其他").unwrap();
    list.read_only = true;
    list.description_only = true;
    list.display_as_item = true;
    list
}

#[test]
fn nested_expressions_accept_hex_and_explicit_decimal_without_wrapping() {
    let mut data = vec![0; 128];
    data[8..16].copy_from_slice(&0x1020u64.to_le_bytes());
    data[0x28..0x30].copy_from_slice(&0x1040u64.to_le_bytes());
    let image = Snapshot::new(0x1000, data).unwrap();
    let modules = ModuleMap::from([("example-app.exe".into(), 0x1000)]);
    let mut table = Table::default();
    table.symbols.insert(
        "anchor".into(),
        Address::parse("\"example-app.exe\"+#8").unwrap(),
    );
    table
        .symbols
        .insert("link".into(), Address::parse("[anchor]+10-#8").unwrap());
    for expr in [
        "[[\"example-app.exe\"+8]+#8]-4",
        "[[anchor]+8]-4",
        "[LiNk]-#4",
    ] {
        let parsed = Address::parse(expr).unwrap();
        assert_eq!(Address::parse(&parsed.expression()).unwrap(), parsed);
        assert_eq!(
            table.resolve_expression(expr, &image, 8, &modules).unwrap(),
            0x103C
        );
    }
    for expr in [
        "",
        "[]",
        "[foo]+#",
        "foo+1-",
        "[x]+[y]",
        "0-1",
        "0xGG",
        "FFFFFFFFFFFFFFFF+1",
        "#18446744073709551616",
        "1+7FFFFFFFFFFFFFFF+1",
        "run()",
    ] {
        assert!(Address::parse(expr).is_err(), "{expr}");
    }
    assert!(Address::parse(&format!("{}0{}", "[".repeat(65), "]".repeat(65))).is_err());
    table
        .symbols
        .insert("anchor".into(), Address::parse("link+8").unwrap());
    assert!(
        table
            .resolve_expression("link", &image, 8, &modules)
            .is_err()
    );
    assert_eq!(
        table
            .resolve_expression("link", &image, 8, &ModuleMap::from([("LINK".into(), 3)]))
            .unwrap(),
        3
    );
    assert_eq!(
        Address::parse("+10-#2").unwrap().base,
        AddressBase::Parent(14)
    );
}

#[test]
fn ce_xml_round_trip_preserves_safe_metadata_and_inert_hotkey_definitions() {
    let xml = r#"<CheatTable CheatEngineTableVersion="45"><CheatEntries>
        <CheatEntry><ID>1</ID><Description>"等级&amp;第1组"</Description><GroupHeader>1</GroupHeader>
        <Options moHideChildren="1" moManualExpandCollapse="1" moBindActivation="1" moRecursiveSetValue="1"/>
        <Color>0088FF</Color><Address>anchor</Address>
        <CheatEntries><CheatEntry><ID>2</ID><Description>"状态"</Description>
        <VariableType>Byte</VariableType><ShowAsHex>1</ShowAsHex><Address>+1</Address>
        <DropDownList ReadOnly="1" DescriptionOnly="1" DisplayValueAsItem="1">0:关闭
A:开启
*:其他</DropDownList>
        <Hotkeys><Hotkey><Action>Increase Value</Action><Keys><Key>17</Key><Key>18</Key><Key>69</Key></Keys><Value>2</Value>
        <Description>增加 &amp; 检查</Description><ID>9</ID></Hotkey>
        <Hotkey Active="0" OnlyWhileDown="1"><Action>Toggle Activation Allow Decrease</Action><Keys><Key>112</Key></Keys></Hotkey></Hotkeys>
        </CheatEntry></CheatEntries></CheatEntry>
        <CheatEntry><ID>3</ID><DropDownListLink>状态</DropDownListLink><Address>1002</Address><ShowAsHex>1</ShowAsHex><VariableType>Byte</VariableType></CheatEntry>
        </CheatEntries><UserdefinedSymbols><SymbolEntry><Name>anchor</Name><Address>1000</Address></SymbolEntry></UserdefinedSymbols>
        <Comments>备注&lt;A&gt;&amp;B</Comments></CheatTable>"#;
    let import = Table::parse(xml).unwrap();
    assert!(import.warnings.is_empty(), "{:?}", import.warnings);
    let mut table = import.table;
    assert_eq!(table.entry(1).unwrap().metadata.color, Some(0x0088FF));
    let opts = &table.entry(1).unwrap().metadata.options;
    assert!(
        opts.activate_children
            && opts.deactivate_children
            && opts.recursive_set_value
            && opts.manual_expand
            && opts.hide_children
    );
    assert_eq!(table.comments, "备注<A>&B");
    let keys = &table.entry(2).unwrap().metadata.hotkeys;
    assert_eq!(keys[0].binding(), Some('E'));
    assert_eq!(keys[1].binding(), None);
    assert_eq!(keys[1].action, RecordAction::AllowDecrease);
    table.structures.push(StructureLayout {
        name: "布局".into(),
        fields: vec![StructureField {
            reference: None,
            custom_name: None,
            name: "状态".into(),
            offset: 1,
            value_type: ValueType::new(Kind::U8, 1).unwrap(),
            show_hex: true,
        }],
    });
    let result = Table::parse(&table.to_xml().unwrap()).unwrap();
    assert!(result.warnings.is_empty(), "{:?}", result.warnings);
    assert_eq!(result.table, table);
    let image = Snapshot::new(0x1000, vec![5, 10, 7]).unwrap();
    let m = ModuleMap::new();
    assert_eq!(table.read_display(2, &image, 8, &m).unwrap(), "开启");
    assert_eq!(table.read_display(3, &image, 8, &m).unwrap(), "其他");
    assert_eq!(
        table.edit_patch(3, &image, 8, &m, "开启").unwrap().bytes,
        [10]
    );
    assert_eq!(
        table.edit_patch(3, &image, 8, &m, "000a").unwrap().bytes,
        [10]
    );
    for value in ["7", "*", "其他", "未定义"] {
        assert!(table.edit_patch(3, &image, 8, &m, value).is_err());
    }
    assert!(
        FreezeBook::default()
            .arm(
                table.bind(&image, 8, &m),
                &ids(&[3]),
                FreezeMode::Exact,
                |_, _| true
            )
            .is_err()
    );
}

#[test]
fn inactive_hotkeys_preserve_codes_but_never_claim_arbitrary_bindings() {
    let mut key = RecordHotkey {
        id: Some(0),
        action: RecordAction::Set,
        keys: vec![65, 17, 18],
        value: "20".into(),
        description: String::new(),
        enabled_in_file: true,
        only_while_down: false,
    };
    assert_eq!(key.binding(), Some('A'));
    key.keys = vec![17, 18, 57];
    assert_eq!(key.binding(), Some('9'));
    key.only_while_down = true;
    assert_eq!(key.binding(), None);
    key.only_while_down = false;
    key.enabled_in_file = false;
    assert_eq!(key.binding(), None);
    key.enabled_in_file = true;
    key.keys = vec![17, 18, 112];
    assert_eq!(key.binding(), None);
    key.keys = vec![17, 18, 18];
    assert!(key.validate().is_err());
    let mut item = row(1, "10", Kind::U8);
    assert!(item.adjusted_value(&[255], "1", true).is_err());
    assert!(item.adjusted_value(&[0], "1", false).is_err());
    item.show_hex = true;
    assert_eq!(item.adjusted_value(&[9], "1", true).unwrap(), "0A");
    item.value_type = Some(item.signed(true).unwrap());
    assert_eq!(item.value_type.unwrap().kind(), Kind::I8);
    assert!(item.adjusted_value(&[128], "1", false).is_err());
    let float = row(2, "10", Kind::F32);
    assert!(
        float
            .adjusted_value(&1f32.to_le_bytes(), "1e40", true)
            .is_err()
    );
}

#[test]
fn executable_or_unknown_data_protects_the_source_even_after_edits() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("source.CT");
    let xml = r#"<CheatTable CheatEngineTableVersion="45"><CheatEntries>
        <CheatEntry><ID>9</ID><VariableType>Auto Assembler Script</VariableType><AssemblerScript>payload-marker</AssemblerScript></CheatEntry>
        <CheatEntry><ID>3</ID><VariableType>Byte</VariableType><Address>1000</Address><LastState Activated="1" Value="99"/>
        <Hotkeys><Hotkey><Action>BadAction</Action></Hotkey></Hotkeys>
        </CheatEntry></CheatEntries><LuaScript>payload-marker</LuaScript></CheatTable>"#;
    std::fs::write(&path, xml).unwrap();
    let import = Table::load(&path).unwrap();
    assert!(import.warnings.len() >= 4);
    let mut table = import.table;
    assert_eq!(table.entries.len(), 1);
    assert!(table.entry(3).unwrap().metadata.hotkeys.is_empty());
    table
        .relocate_records(&ids(&[3]), 1, RecordOffset::Base)
        .unwrap();
    assert!(table.save(&path, true).is_err());
    assert!(
        table
            .save(&directory.path().join("./source.CT"), true)
            .is_err()
    );
    #[cfg(unix)]
    {
        let link = directory.path().join("alias.CT");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(table.save(&link, true).is_err());
    }
    assert_eq!(std::fs::read_to_string(&path).unwrap(), xml);
    let exported = directory.path().join("clean.CT");
    table.save(&exported, false).unwrap();
    let text = std::fs::read_to_string(&exported).unwrap();
    for forbidden in [
        "LastState",
        "AssemblerScript",
        "LuaScript",
        "payload-marker",
        "BadAction",
    ] {
        assert!(!text.contains(forbidden));
    }
    assert!(Table::load(&exported).unwrap().warnings.is_empty());
}

#[test]
fn non_terminating_writes_keep_trailing_bytes_and_utf16_units() {
    let mut table = document(vec![
        row(1, "1000", Kind::Utf8),
        row(2, "1004", Kind::Utf16),
    ]);
    for (item, kind) in table.entries.iter_mut().zip([Kind::Utf8, Kind::Utf16]) {
        item.value_type = Some(ValueType::new(kind, 4).unwrap());
        item.metadata.zero_terminate = false;
    }
    let image = Snapshot::new(0x1000, b"abcdA\0B\0C\0D\0".to_vec()).unwrap();
    let modules = ModuleMap::new();
    assert_eq!(
        table.edit_patch(1, &image, 8, &modules, "x").unwrap().bytes,
        b"xbcd"
    );
    assert_eq!(
        table.edit_patch(1, &image, 8, &modules, "").unwrap().bytes,
        b"abcd"
    );
    assert_eq!(
        table
            .edit_patch(2, &image, 8, &modules, "猫")
            .unwrap()
            .bytes,
        [0x2b, 0x73, b'B', 0, b'C', 0, b'D', 0]
    );
    assert!(table.edit_patch(2, &image, 8, &modules, "12345").is_err());
    let xml = table.to_xml().unwrap();
    assert_eq!(xml.matches("<ZeroTerminate>0").count(), 2);
    assert_eq!(Table::parse(&xml).unwrap().table, table);
}

#[test]
fn overlapping_bytes_fail_atomically_and_independent_bit_edits_merge() {
    let mut table = document(vec![
        row(1, "1000", Kind::U8),
        row(2, "1000", Kind::U8),
        row(3, "1000", Kind::U8),
    ]);
    table.entries[0].value_type = Some(ValueType::bits(0, 3).unwrap());
    table.entries[1].value_type = Some(ValueType::bits(5, 3).unwrap());
    let modules = ModuleMap::new();
    let image = Snapshot::new(0x1000, vec![0b0001_0000]).unwrap();
    let ctx = table.bind(&image, 8, &modules);
    let mut edits = BTreeMap::from([(1, "3".to_string()), (2, "7".to_string())]);
    let patches = ctx.edits(&edits).unwrap();
    assert_eq!(patches.len(), 1);
    assert_eq!(patches[0].bytes, [0b1111_0011]);
    edits.insert(3, "17".into());
    assert!(ctx.edits(&edits).is_err());
    assert_eq!(image.bytes(), [0x10]);
    let selected = ids(&[1, 2]);
    let saved = ctx.capture(&selected).unwrap();
    let next = Snapshot::new(0x1000, vec![0b1110_1011]).unwrap();
    assert_eq!(
        table.bind(&next, 8, &modules).restore(&saved).unwrap()[0].bytes,
        [0b0000_1000]
    );
    let mut book = FreezeBook::default();
    book.arm(ctx, &selected, FreezeMode::Exact, |_, _| true)
        .unwrap();
    assert!(
        book.arm(ctx, &ids(&[3]), FreezeMode::Exact, |_, _| true)
            .is_err()
    );
    assert_eq!(book.len(), 2);
    let plan = book.step(table.bind(&next, 8, &modules), |_, _| true);
    assert!(plan.errors.is_empty());
    assert_eq!(plan.patches[0].bytes, [0b0000_1000]);
    let mut changed = table.clone();
    changed.entries[0].value_type = Some(ValueType::new(Kind::U16, 1).unwrap());
    assert!(changed.bind(&next, 8, &modules).restore(&saved).is_err());
}

#[test]
fn monotonic_freezes_track_new_extremes_without_loss_of_u64_precision() {
    let table = document(vec![row(1, "1000", Kind::U64), row(2, "1008", Kind::I32)]);
    let modules = ModuleMap::new();
    let sample = |a: u64, b: i32| {
        let mut bytes = a.to_le_bytes().to_vec();
        bytes.extend(b.to_le_bytes());
        Snapshot::new(0x1000, bytes).unwrap()
    };
    let high = u64::MAX - 5;
    let first = sample(high, -10);
    let ctx = table.bind(&first, 8, &modules);
    let mut book = FreezeBook::default();
    book.arm(ctx, &ids(&[1]), FreezeMode::AllowIncrease, |_, _| true)
        .unwrap();
    book.arm(ctx, &ids(&[2]), FreezeMode::AllowDecrease, |_, _| true)
        .unwrap();
    let better = sample(high + 1, -11);
    assert!(
        book.step(table.bind(&better, 8, &modules), |_, _| true)
            .patches
            .is_empty()
    );
    let worse = sample(high, -10);
    let mut editor = Editor::new(worse);
    let plan = book.step(table.bind(editor.image(), 8, &modules), |_, _| true);
    assert_eq!(plan.patches.len(), 2);
    assert!(editor.apply(plan.patches).unwrap());
    assert_eq!(editor.image().bytes(), better.bytes());
    let skipped = book.step(table.bind(&first, 8, &modules), |a, _| a == 0x1008);
    assert!(skipped.errors.contains_key(&1));
    assert_eq!(skipped.patches.len(), 1);
    assert_eq!(skipped.patches[0].address, 0x1008);
}

#[test]
fn pointer_relocation_rechecks_conflicts_and_authorized_ranges_on_every_frame() {
    let table = document(vec![
        row(1, "[1000]", Kind::U8),
        row(2, "1010", Kind::U8),
        row(3, "1012", Kind::U8),
    ]);
    let modules = ModuleMap::new();
    let sample = |pointer: u64, x: u8| {
        let mut bytes = vec![0; 0x14];
        bytes[..8].copy_from_slice(&pointer.to_le_bytes());
        bytes[0x10..].copy_from_slice(&[5, x, x, 2]);
        Snapshot::new(0x1000, bytes).unwrap()
    };
    let original = sample(0x1011, 8);
    let mut book = FreezeBook::default();
    book.arm(
        table.bind(&original, 8, &modules),
        &ids(&[1, 2, 3]),
        FreezeMode::Exact,
        |_, _| true,
    )
    .unwrap();
    let collided = sample(0x1010, 7);
    let result = book.step(table.bind(&collided, 8, &modules), |_, _| true);
    assert_eq!(result.errors.keys().copied().collect::<Vec<_>>(), [1, 2]);
    assert_eq!(result.patches.len(), 1);
    assert_eq!(result.patches[0].address, 0x1012);
    let moved = sample(0x1013, 8);
    let result = book.step(table.bind(&moved, 8, &modules), |a, _| a != 0x1013);
    assert_eq!(result.errors.keys().copied().collect::<Vec<_>>(), [1]);
    assert!(result.patches.is_empty());
    let result = book.step(table.bind(&moved, 8, &modules), |_, _| true);
    assert_eq!(result.patches[0].address, 0x1013);
    assert_eq!(result.patches[0].bytes, [8]);
}

#[test]
fn last_byte_of_address_space_is_available_and_overflow_aborts_the_entire_move() {
    let mut table = document(vec![
        row(1, "FFFFFFFFFFFFFFFE", Kind::U8),
        row(2, "FFFFFFFFFFFFFFFF", Kind::U8),
    ]);
    let unchanged = table.clone();
    assert!(
        table
            .relocate_records(&ids(&[1, 2]), 1, RecordOffset::Base)
            .is_err()
    );
    assert_eq!(table, unchanged);
    let image = Snapshot::new(u64::MAX - 1, vec![0, 0]).unwrap();
    let patches = table
        .bind(&image, 8, &ModuleMap::new())
        .edits(&BTreeMap::from([(2, "5".into())]))
        .unwrap();
    assert_eq!(patches[0].address, u64::MAX);
}

#[test]
fn moving_copying_and_reordering_keep_subtrees_and_symbol_dependencies() {
    let mut leader = row(1, "player", Kind::U32);
    leader.children.push(row(2, "+4", Kind::U32));
    let mut table = document(vec![
        leader,
        row(3, "1010", Kind::U8),
        row(4, "1020", Kind::U8),
        row(5, "1030", Kind::U8),
    ]);
    table
        .symbols
        .insert("player".into(), Address::parse("[root]+4").unwrap());
    table
        .symbols
        .insert("root".into(), Address::parse("1000").unwrap());
    table
        .symbols
        .insert("unused".into(), Address::parse("1010").unwrap());
    let original = table.clone();
    assert!(table.reparent_records(&ids(&[1]), Some(2)).is_err());
    assert!(table.reparent_records(&ids(&[2]), None).is_err());
    assert_eq!(table, original);
    let copied = table.copy_records(&ids(&[1, 2])).unwrap();
    assert_eq!(copied.entries.len(), 1);
    assert_eq!(copied.iter().count(), 2);
    assert_eq!(copied.symbols.len(), 2);
    assert!(!copied.symbols.contains_key("unused"));
    let mut conflict = table.clone();
    conflict
        .symbols
        .insert("root".into(), Address::absolute(0x1050));
    assert!(conflict.insert_records(None, copied.clone()).is_err());
    let added = table.insert_records(None, copied).unwrap();
    assert_eq!(added, [6]);
    assert_eq!(table.entry(6).unwrap().children[0].id, 7);
    table
        .reorder_records(&ids(&[3, 4]), RecordMove::Up)
        .unwrap();
    assert_eq!(
        table.entries.iter().map(|r| r.id).collect::<Vec<_>>(),
        [3, 4, 1, 5, 6]
    );
    table
        .reorder_records(&ids(&[3, 4]), RecordMove::Down)
        .unwrap();
    assert_eq!(
        table.entries.iter().map(|r| r.id).collect::<Vec<_>>(),
        [1, 3, 4, 5, 6]
    );
    table.reparent_records(&ids(&[3, 4]), Some(6)).unwrap();
    assert_eq!(table.entry(6).unwrap().children.len(), 3);
    table.remove_records(&ids(&[6])).unwrap();
    assert!(table.entry(7).is_none() && table.entry(3).is_none());
    table
        .relocate_records(&ids(&[1]), -4, RecordOffset::Base)
        .unwrap();
    assert_eq!(
        table
            .entry(1)
            .unwrap()
            .address
            .as_ref()
            .unwrap()
            .base_expression(),
        "\"player\"-4"
    );
}

#[test]
fn linked_dropdown_copy_stays_unambiguous_across_tables_and_cycles_fail_closed() {
    let mut table = document(vec![row(1, "1000", Kind::U8), row(2, "1001", Kind::U8)]);
    table.entries[0].metadata.dropdown = Some(byte_list());
    table.entries[1].metadata.dropdown_link = Some("条目1".into());
    let external = table.copy_records(&ids(&[2])).unwrap();
    assert_eq!(external.entries[0].metadata.dropdown, Some(byte_list()));
    assert_eq!(external.entries[0].metadata.dropdown_link, None);
    let original = table.copy_records(&ids(&[1, 2])).unwrap();
    table.insert_records(None, original).unwrap();
    assert_eq!(table.dropdown(2).unwrap(), Some(&byte_list()));
    assert_eq!(table.dropdown(4).unwrap(), Some(&byte_list()));
    assert_eq!(
        table.entry(4).unwrap().metadata.dropdown_link.as_deref(),
        Some("条目1 (2)")
    );
    table.entries[0].metadata.dropdown = None;
    table.entries[0].metadata.dropdown_link = Some("条目2".into());
    assert!(table.dropdown(2).is_err());
    assert!(table.copy_records(&ids(&[2])).is_err());
}

#[test]
fn malformed_metadata_does_not_silently_open_a_read_only_list() {
    let xml = r#"<CheatTable CheatEngineTableVersion="45"><CheatEntries>
    <CheatEntry><ID>1</ID><Address>1000</Address><VariableType>Byte</VariableType><DropDownList ReadOnly="1">broken</DropDownList></CheatEntry>
    <CheatEntry><ID>2</ID><Address>1001</Address><VariableType>Byte</VariableType><Color>oops</Color></CheatEntry>
    </CheatEntries></CheatTable>"#;
    let import = Table::parse(xml).unwrap();
    assert_eq!(import.warnings.len(), 2);
    assert!(import.table.entry(1).is_none());
    assert_eq!(import.table.entry(2).unwrap().metadata.color, None);
}

#[test]
fn legacy_code_page_flag_is_not_a_charset_until_an_encoding_is_selected() {
    let xml = r#"<CheatTable CheatEngineTableVersion="45"><CheatEntries><CheatEntry>
    <ID>7</ID><Address>1000</Address><VariableType>String</VariableType><Length>6</Length>
    <Unicode>0</Unicode><CodePage>1</CodePage><ZeroTerminate>0</ZeroTerminate>
    </CheatEntry></CheatEntries></CheatTable>"#;
    let import = Table::parse(xml).unwrap();
    assert_eq!(import.warnings.len(), 1);
    let mut table = import.table;
    let image = Snapshot::new(0x1000, vec![0xd6, 0xd0, 0, 0x80, 0x81, 0x82]).unwrap();
    let modules = ModuleMap::new();
    assert!(table.entry(7).unwrap().metadata.unresolved_code_page);
    assert!(table.read(7, &image, 8, &modules).is_err());
    assert!(table.edit_patch(7, &image, 8, &modules, "中").is_err());
    assert!(table.bind(&image, 8, &modules).capture(&ids(&[7])).is_err());
    let preserved = table.to_xml().unwrap();
    assert!(preserved.contains("<CodePage>1</CodePage>"));
    assert!(!preserved.contains("CodePageName"));
    assert_eq!(Table::parse(&preserved).unwrap().table, table);
    for enc in ce_core::LegacyEncoding::ALL {
        let entry = &mut table.entries[0];
        entry.metadata.unresolved_code_page = false;
        entry.value_type = Some(ValueType::new(Kind::CodePage(enc), 6).unwrap());
        let xml = table.to_xml().unwrap();
        assert!(xml.contains(&format!("<CodePageName>{}</CodePageName>", enc.name())));
        let safe = Table::parse(&xml).unwrap();
        assert!(safe.warnings.is_empty());
        assert_eq!(safe.table, table);
        if enc == ce_core::LegacyEncoding::Gbk {
            assert_eq!(safe.table.read(7, &image, 8, &modules).unwrap(), "中");
            assert_eq!(
                safe.table
                    .edit_patch(7, &image, 8, &modules, "国")
                    .unwrap()
                    .bytes,
                [0xb9, 0xfa, 0, 0x80, 0x81, 0x82]
            );
            assert!(safe.table.edit_patch(7, &image, 8, &modules, "💎").is_err());
        }
    }
}

#[test]
fn renaming_a_dropdown_source_retargets_links_and_refuses_accidental_deletion() {
    let mut table = document(vec![
        row(1, "1000", Kind::U8),
        row(2, "1001", Kind::U8),
        row(3, "1002", Kind::U8),
    ]);
    table.entries[0].metadata.dropdown = Some(byte_list());
    table.entries[1].metadata.dropdown_link = Some("条目1".into());
    let mut renamed = table.entry(1).unwrap().clone();
    renamed.description = "状态值".into();
    table.replace_record(1, renamed).unwrap();
    assert_eq!(
        table.entry(2).unwrap().metadata.dropdown_link.as_deref(),
        Some("状态值")
    );
    assert_eq!(table.dropdown(2).unwrap(), Some(&byte_list()));
    let before = table.clone();
    let mut duplicate = table.entry(3).unwrap().clone();
    duplicate.description = "状态值".into();
    assert!(table.replace_record(3, duplicate).is_err());
    assert!(table.remove_records(&ids(&[1])).is_err());
    assert_eq!(table, before);
    table.remove_records(&ids(&[1, 2])).unwrap();
    assert_eq!(table.iter().count(), 1);
}

#[test]
fn duplicating_relative_records_in_different_groups_keeps_each_original_parent() {
    let mut table = document(vec![row(1, "1000", Kind::U8), row(3, "1004", Kind::U8)]);
    table.entries[0].children.push(row(2, "+1", Kind::U8));
    table.entries[1].children.push(row(4, "+1", Kind::U8));
    let added = table.duplicate_records(&ids(&[2, 4])).unwrap();
    assert_eq!(added, [5, 6]);
    let image = Snapshot::new(0x1000, vec![0, 1, 0, 0, 0, 2]).unwrap();
    let m = ModuleMap::new();
    assert_eq!(table.read(5, &image, 8, &m).unwrap(), "1");
    assert_eq!(table.read(6, &image, 8, &m).unwrap(), "2");
    assert_eq!(
        table
            .resolve_draft(&Address::parse("+1").unwrap(), Some(3), &image, 8, &m)
            .unwrap(),
        0x1005
    );
}

#[test]
fn merging_a_lossy_table_protects_both_original_files() {
    let directory = tempfile::tempdir().unwrap();
    let left = directory.path().join("left.CT");
    let right = directory.path().join("right.CT");
    let xml = r#"<CheatTable CheatEngineTableVersion="45"><CheatEntries>
        <CheatEntry><ID>1</ID><Address>0</Address><VariableType>Byte</VariableType></CheatEntry>
        </CheatEntries><LuaScript>do-not-erase</LuaScript></CheatTable>"#;
    std::fs::write(&left, xml).unwrap();
    std::fs::write(&right, xml).unwrap();
    let mut table = Table::load(&left).unwrap().table;
    let additions = Table::load(&right)
        .unwrap()
        .table
        .copy_records(&ids(&[1]))
        .unwrap();
    table.insert_records(None, additions).unwrap();
    for source in [&left, &right] {
        assert!(table.save(source, true).is_err());
        assert_eq!(std::fs::read_to_string(source).unwrap(), xml);
    }
}

#[test]
fn a_full_table_can_edit_the_last_4096_fields_as_one_checked_batch() {
    let limit = ce_core::MAX_TABLE_ENTRIES;
    let count = ce_core::MAX_RECORD_BATCH;
    let table = document(
        (0..limit)
            .map(|id| TableEntry {
                id: id as u64,
                address: Some(Address::absolute(id as u64)),
                value_type: Some(ValueType::new(Kind::U8, 1).unwrap()),
                ..Default::default()
            })
            .collect(),
    );
    let image = Snapshot::new(0, vec![0; limit]).unwrap();
    let modules = ModuleMap::new();
    let context = table.bind(&image, 8, &modules);
    let values = (limit - count..limit)
        .map(|id| (id as u64, "10".into()))
        .collect::<BTreeMap<_, _>>();
    let patches = context.edits(&values).unwrap();
    assert_eq!(patches.len(), count);
    assert_eq!(patches.first().unwrap().address, (limit - count) as u64);
    assert_eq!(patches.last().unwrap().address, (limit - 1) as u64);
    let selected = values.keys().copied().collect();
    let saved = context.capture(&selected).unwrap();
    let mut editor = Editor::new(image);
    editor.apply(patches).unwrap();
    assert_eq!(editor.image().bytes()[limit - 1], 10);
    let restore = table
        .bind(editor.image(), 8, &modules)
        .restore(&saved)
        .unwrap();
    editor.apply(restore).unwrap();
    assert!(editor.image().bytes().iter().all(|v| *v == 0));
    let mut excess = selected;
    excess.insert(1);
    assert!(
        table
            .bind(editor.image(), 8, &modules)
            .capture(&excess)
            .is_err()
    );
}

#[test]
fn a_moved_ct_source_directory_does_not_block_a_new_no_clobber_copy() {
    let folder = tempfile::tempdir().unwrap();
    let old = folder.path().join("old");
    std::fs::create_dir(&old).unwrap();
    let source = old.join("source.CT");
    std::fs::write(&source,r#"<CheatTable CheatEngineTableVersion="45"><LuaScript>not imported</LuaScript></CheatTable>"#).unwrap();
    let import = Table::load(&source).unwrap();
    assert_eq!(import.table.protected_sources().count(), 1);
    std::fs::rename(&old, folder.path().join("moved")).unwrap();
    let output = folder.path().join("new.CT");
    import.table.save(&output, false).unwrap();
    assert!(Table::load(&output).unwrap().warnings.is_empty());
    assert!(import.table.save(&output, false).is_err());
}

#[test]
fn manual_preflight_observes_cross_byte_bit_masks_near_the_highest_address() {
    let mut item = row(1, "FFFFFFFFFFFFFFFE", Kind::U8);
    item.value_type = Some(ValueType::bits(6, 4).unwrap());
    let table = document(vec![item]);
    let image = Snapshot::new(u64::MAX - 1, vec![0b0100_0000, 0b0000_0001]).unwrap();
    let modules = ModuleMap::default();
    let bound = table.bind(&image, 8, &modules);
    let mut locks = FreezeBook::default();
    locks
        .arm(bound, &ids(&[1]), FreezeMode::Exact, |_, _| true)
        .unwrap();
    let mut patches = [ce_core::Patch {
        address: u64::MAX - 1,
        bytes: vec![0b0111_1111, 0b1111_1101],
    }];
    locks.check_patches(bound, &patches, &ids(&[])).unwrap();
    patches[0].bytes[1] ^= 2;
    assert!(locks.check_patches(bound, &patches, &ids(&[])).is_err());
    locks.check_patches(bound, &patches, &ids(&[1])).unwrap();
    assert_eq!(locks.len(), 1);
    assert_eq!(image.bytes(), [0b0100_0000, 0b0000_0001]);
}

#[test]
fn planned_writes_check_old_and_projected_pointer_targets_even_via_symbols_and_parent_groups() {
    let mut group = row(1, "player", Kind::U8);
    group.children.push(row(2, "+1", Kind::U8));
    let mut table = document(vec![group]);
    table
        .symbols
        .insert("player".into(), Address::parse("[1000]").unwrap());
    let mut bytes = vec![0; 0x20];
    bytes[..4].copy_from_slice(&0x1008u32.to_le_bytes());
    bytes[9] = 5;
    bytes[0x11] = 12;
    let image = Snapshot::new(0x1000, bytes).unwrap();
    let modules = ModuleMap::new();
    let ctx = table.bind(&image, 4, &modules);
    let mut locks = FreezeBook::default();
    locks
        .arm(ctx, &ids(&[2]), FreezeMode::Exact, |_, _| true)
        .unwrap();
    let mut incoming = [
        ce_core::Patch {
            address: 0x1011,
            bytes: vec![77],
        },
        ce_core::Patch {
            address: 0x1000,
            bytes: vec![0x10],
        },
    ];
    let err = locks.check_patches(ctx, &incoming, &ids(&[])).unwrap_err();
    assert!(err.to_string().contains("1011"));
    incoming[0].address = 0x1009;
    let err = locks.check_patches(ctx, &incoming, &ids(&[])).unwrap_err();
    assert!(err.to_string().contains("1009"));
    incoming[0].address = 0x1012;
    locks.check_patches(ctx, &incoming, &ids(&[])).unwrap();
    assert_eq!(table.resolve(2, &image, 4, &modules).unwrap(), 0x1009);
    assert_eq!(locks.len(), 1);
}
