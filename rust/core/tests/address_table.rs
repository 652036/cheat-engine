use ce_core::{
    Address, AddressBase, Editor, Kind, MAX_TABLE_DEPTH, MAX_TABLE_ENTRIES, ModuleMap, Snapshot,
    Table,
};

#[test]
fn resolves_ce_offset_order_and_relative_children_through_groups() {
    let import = Table::parse(
        r#"<?xml version="1.0" encoding="utf-8"?>
<CheatTable CheatEngineTableVersion="45">
  <CheatEntries>
    <CheatEntry>
      <ID>10</ID><Description>"快照 &amp; &lt;结构&gt;"</Description><GroupHeader>1</GroupHeader>
      <Address>&quot;Example.exe&quot;+10</Address>
      <Offsets><Offset>-10</Offset><Offset>8</Offset></Offsets>
      <CheatEntries><CheatEntry>
        <ID>11</ID><Description>"无地址分组"</Description><GroupHeader>1</GroupHeader>
        <CheatEntries><CheatEntry>
          <ID>12</ID><Description>"生命值"</Description>
          <VariableType>4 Bytes</VariableType><ShowAsSigned>1</ShowAsSigned><Address>+4</Address>
        </CheatEntry></CheatEntries>
      </CheatEntry></CheatEntries>
    </CheatEntry>
    <CheatEntry><ID>13</ID><GroupHeader>1</GroupHeader><Address>"missing.exe"</Address>
      <CheatEntries><CheatEntry>
        <ID>14</ID><VariableType>Byte</VariableType><Address>140000097</Address>
      </CheatEntry></CheatEntries>
    </CheatEntry>
  </CheatEntries>
  <UserdefinedSymbols/>
</CheatTable>"#,
    )
    .unwrap();
    assert!(import.warnings.is_empty(), "{:?}", import.warnings);
    let table = import.table;
    let group = table.entry(10).unwrap();
    assert_eq!(group.description, "快照 & <结构>");
    assert_eq!(group.value_type, None);
    assert_eq!(group.address.as_ref().unwrap().offsets, [8, -16]);
    assert_eq!(
        table.entry(12).unwrap().value_type.unwrap().kind(),
        Kind::I32
    );
    assert_eq!(table.next_id().unwrap(), 15);

    let base = 0x140000000u64;
    let mut bytes = vec![0; 0x100];
    bytes[0x10..0x18].copy_from_slice(&(base + 0x40).to_le_bytes());
    bytes[0x48..0x50].copy_from_slice(&(base + 0xa0).to_le_bytes());
    bytes[0x94..0x98].copy_from_slice(&(-137i32).to_le_bytes());
    let image = Snapshot::new(base, bytes).unwrap();
    let modules = ModuleMap::from([("example.EXE".to_owned(), base)]);
    assert_eq!(table.resolve(10, &image, 8, &modules).unwrap(), base + 0x90);
    assert_eq!(table.resolve(12, &image, 8, &modules).unwrap(), base + 0x94);
    assert_eq!(table.read(12, &image, 8, &modules).unwrap(), "-137");
    assert!(table.resolve(13, &image, 8, &modules).is_err());
    assert_eq!(table.resolve(14, &image, 8, &modules).unwrap(), base + 0x97);
    assert!(
        table
            .freeze_patch(12, &image, 8, &modules, "-137")
            .unwrap()
            .is_none()
    );
    let patch = table
        .freeze_patch(12, &image, 8, &modules, "1000")
        .unwrap()
        .unwrap();
    assert_eq!(patch.address, base + 0x94);
    assert_eq!(patch.bytes, 1000i32.to_le_bytes());
    let mut editor = Editor::new(image);
    assert!(editor.apply(vec![patch]).unwrap());
    assert_eq!(table.read(12, editor.image(), 8, &modules).unwrap(), "1000");
    let xml = table.to_xml().unwrap();
    assert!(xml.find("<Offset>-10</Offset>").unwrap() < xml.find("<Offset>8</Offset>").unwrap());
    assert_eq!(Table::parse(&xml).unwrap().table, table);
}

#[test]
fn supports_32_bit_negative_steps_without_wrapping_addresses() {
    let table = Table::parse(
        r#"<CheatTable CheatEngineTableVersion="45"><CheatEntries><CheatEntry>
<ID>1</ID><VariableType>Byte</VariableType><Address>4000</Address><Offsets><Offset>FFFFFFFC</Offset></Offsets>
</CheatEntry></CheatEntries></CheatTable>"#,
    )
    .unwrap()
    .table;
    assert_eq!(
        table.entry(1).unwrap().address.as_ref().unwrap().offsets,
        [-4]
    );
    let image = Snapshot::new(0x4000, vec![8, 0x40, 0, 0, 42]).unwrap();
    assert_eq!(table.read(1, &image, 4, &ModuleMap::new()).unwrap(), "42");
    assert!(table.resolve(1, &image, 8, &ModuleMap::new()).is_err());
    assert!(table.resolve(1, &image, 2, &ModuleMap::new()).is_err());
    assert!(table.to_xml().unwrap().contains("<Offset>-4</Offset>"));
    assert!(Address::parse("FFFFFFFFFFFFFFFFF").is_err());
    assert_eq!(Address::parse("[mod.exe+8]").unwrap().offsets, [0]);
    assert!(Address::parse("[mod.exe+8").is_err());
    assert_eq!(
        Address::parse("\"mod.exe\"+1+2").unwrap().base_expression(),
        "\"mod.exe\"+3"
    );
    assert!(Address::parse("\"mod.exe\"+1+").is_err());
    let offset = Address::parse("-8000000000000000").unwrap();
    assert_eq!(offset.base, AddressBase::Parent(i64::MIN));
    assert!(
        offset
            .resolve(&image, 8, &ModuleMap::new(), Some(0))
            .is_err()
    );
    assert_eq!(
        offset
            .resolve(&image, 8, &ModuleMap::new(), Some(u64::MAX))
            .unwrap(),
        i64::MAX as u64
    );
    let module = Address::parse("module-name.dll-$10").unwrap();
    assert_eq!(module.base_expression(), "\"module-name.dll\"-10");
    assert_eq!(Address::parse(&module.base_expression()).unwrap(), module);
}

#[test]
fn preserves_utf_bytes_hex_and_binary_fields() {
    let import = Table::parse(
        r#"<CheatTable CheatEngineTableVersion="45"><CheatEntries>
<CheatEntry><ID>1</ID><VariableType>String</VariableType><Length>5</Length><Unicode>0</Unicode><Address>2000</Address></CheatEntry>
<CheatEntry><ID>2</ID><VariableType>String</VariableType><Length>3</Length><Unicode>1</Unicode><Address>2005</Address></CheatEntry>
<CheatEntry><ID>3</ID><VariableType>Array of byte</VariableType><ByteLength>3</ByteLength><Address>200B</Address></CheatEntry>
<CheatEntry><ID>4</ID><VariableType>Binary</VariableType><BitStart>3</BitStart><BitLength>3</BitLength><Address>200E</Address></CheatEntry>
<CheatEntry><ID>5</ID><VariableType>Binary</VariableType><BitStart>3</BitStart><BitLength>3</BitLength><ShowAsBinary>1</ShowAsBinary><Address>200E</Address></CheatEntry>
<CheatEntry><ID>6</ID><VariableType>Float</VariableType><ShowAsHex>1</ShowAsHex><Address>200F</Address></CheatEntry>
</CheatEntries></CheatTable>"#,
    )
    .unwrap();
    let table = import.table;
    let mut bytes = "星".as_bytes().to_vec();
    bytes.extend([0, 0]);
    bytes.extend(('猫' as u16).to_le_bytes());
    bytes.extend([0, 0, 0, 0, 0xaa, 0x1b, 0, 0b1000_1101]);
    bytes.extend(1.5f32.to_le_bytes());
    let image = Snapshot::new(0x2000, bytes).unwrap();
    let modules = ModuleMap::new();
    assert_eq!(table.read(1, &image, 8, &modules).unwrap(), "星");
    assert_eq!(table.read(2, &image, 8, &modules).unwrap(), "猫");
    assert_eq!(table.read(3, &image, 8, &modules).unwrap(), "AA 1B 00");
    assert_eq!(table.read(4, &image, 8, &modules).unwrap(), "1");
    assert_eq!(table.read(5, &image, 8, &modules).unwrap(), "001");
    assert_eq!(table.read(6, &image, 8, &modules).unwrap(), "3FC00000");
    assert_eq!(
        table.edit_patch(4, &image, 8, &modules, "6").unwrap().bytes,
        [0b1011_0101]
    );
    assert_eq!(
        table
            .edit_patch(5, &image, 8, &modules, "110")
            .unwrap()
            .bytes,
        [0b1011_0101]
    );
    assert!(table.edit_patch(4, &image, 8, &modules, "8").is_err());
    assert_eq!(
        table
            .edit_patch(6, &image, 8, &modules, "80000000")
            .unwrap()
            .bytes,
        (-0.0f32).to_le_bytes()
    );
    let reloaded = Table::parse(&table.to_xml().unwrap()).unwrap();
    assert!(reloaded.warnings.is_empty(), "{:?}", reloaded.warnings);
    assert_eq!(reloaded.table, table);
}

#[test]
fn drops_script_and_activation_fields_and_reports_losses() {
    let import = Table::parse(
        r#"<?xml-stylesheet href="file:///tmp/test"?><CheatTable CheatEngineTableVersion="99">
<CheatEntries>
  <CheatEntry><ID>1</ID><VariableType>Auto Assembler Script</VariableType><AssemblerScript><![CDATA[sample & payload]]></AssemblerScript>
    <CheatEntries><CheatEntry><ID>2</ID><VariableType>Byte</VariableType><Address>0</Address></CheatEntry></CheatEntries>
  </CheatEntry>
  <CheatEntry><ID>3</ID><VariableType>Byte</VariableType><Address>1000</Address><LastState Activated="1" Value="999"/><Color>FF00FF</Color></CheatEntry>
  <CheatEntry><ID>3</ID><VariableType>Byte</VariableType><Address>1001</Address></CheatEntry>
  <CheatEntry><ID>5</ID><VariableType>Byte</VariableType><Address>1000</Address><Address>1001</Address></CheatEntry>
  <CheatEntry><ID>6</ID><VariableType>Byte</VariableType><Address>1000</Address><Offsets><Offset>expression(value)</Offset></Offsets></CheatEntry>
</CheatEntries>
<LuaScript><![CDATA[arbitrary table script]]></LuaScript>
<UserdefinedSymbols><SymbolEntry><Name>ignored</Name></SymbolEntry></UserdefinedSymbols>
</CheatTable>"#,
    )
    .unwrap();
    assert_eq!(import.table.entries.len(), 2);
    assert_eq!(import.table.entries[0].id, 3);
    assert_eq!(import.table.entries[1].id, 0);
    assert_eq!(import.table.entries[0].metadata.color, Some(0xff00ff));
    let warnings = import.warnings.join("\n");
    for expected in [
        "LuaScript",
        "子条目",
        "LastState",
        "UserdefinedSymbols",
        "XML 处理指令",
        "重复",
        "99",
    ] {
        assert!(warnings.contains(expected), "{warnings}");
    }
    for omitted in [
        "LuaScript",
        "AssemblerScript",
        "LastState",
        "Activated",
        "UserdefinedSymbols",
    ] {
        assert!(!import.table.to_xml().unwrap().contains(omitted));
    }
}

#[test]
fn rejects_malformed_xml_dtd_namespaced_roots_and_resource_excess() {
    for xml in [
        r#"<!DOCTYPE CheatTable [<!ENTITY secret SYSTEM "file:///tmp/secret">]><CheatTable>&secret;</CheatTable>"#,
        "<!DOCTYPE CheatTable><CheatTable/>",
        "<CheatTable><CheatEntries></CheatTable>",
        "<CheatTable><CheatEntries/><CheatEntries/></CheatTable>",
        r#"<CheatTable xmlns="https://invalid.test"/>"#,
        "<CheatTable>unparsed text</CheatTable>",
    ] {
        assert!(Table::parse(xml).is_err(), "accepted {xml}");
    }
    let child = "<CheatEntries><CheatEntry><GroupHeader>1</GroupHeader>";
    let end = "</CheatEntry></CheatEntries>";
    let xml = format!(
        "<CheatTable>{}{}</CheatTable>",
        child.repeat(MAX_TABLE_DEPTH + 1),
        end.repeat(MAX_TABLE_DEPTH + 1)
    );
    assert!(Table::parse(&xml).is_err());
    let xml = format!(
        "<CheatTable><CheatEntries>{}</CheatEntries></CheatTable>",
        "<CheatEntry/>".repeat(MAX_TABLE_ENTRIES + 1)
    );
    assert!(Table::parse(&xml).is_err());
}

#[test]
fn loads_utf16_and_saves_without_clobbering_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("UTF-16.CT");
    let output = dir.path().join("UTF-8.CT");
    let text = r#"<?xml version="1.0" encoding="utf-16"?><CheatTable CheatEngineTableVersion="45"><CheatEntries>
<CheatEntry><ID>0</ID><GroupHeader>1</GroupHeader><Description>"空分组 &amp; &quot;引用&quot;"</Description></CheatEntry>
</CheatEntries></CheatTable>"#;
    for (mut raw, encode) in [
        (vec![0xff, 0xfe], u16::to_le_bytes as fn(u16) -> [u8; 2]),
        (vec![0xfe, 0xff], u16::to_be_bytes),
    ] {
        raw.extend(text.encode_utf16().flat_map(encode));
        std::fs::write(&input, raw).unwrap();
        let import = Table::load(&input).unwrap();
        assert_eq!(import.table.entries[0].description, "空分组 & \"引用\"");
    }
    let mut table = Table::load(&input).unwrap().table;
    table.save(&output, false).unwrap();
    let original = Table::load(&output).unwrap().table;
    table.entry_mut(0).unwrap().description = "保留 \r\n 换行和 <标签>".to_owned();
    assert!(table.save(&output, false).is_err());
    assert_eq!(Table::load(&output).unwrap().table, original);
    table.save(&output, true).unwrap();
    assert_eq!(Table::load(&output).unwrap().table, table);
    table.entry_mut(0).unwrap().description.push('\0');
    assert!(table.save(&output, true).is_err());
}

#[test]
fn freezing_a_visible_value_preserves_text_padding_and_float_bits() {
    let table = Table::parse(
        r#"<CheatTable CheatEngineTableVersion="45"><CheatEntries>
<CheatEntry><ID>1</ID><VariableType>String</VariableType><Length>4</Length><Address>4000</Address></CheatEntry>
<CheatEntry><ID>2</ID><VariableType>Float</VariableType><Address>4004</Address></CheatEntry>
</CheatEntries></CheatTable>"#,
    )
    .unwrap()
    .table;
    let mut bytes = vec![b'A', 0, b'X', b'Y'];
    bytes.extend_from_slice(&0x7fc00123u32.to_le_bytes());
    let image = Snapshot::new(0x4000, bytes).unwrap();
    let modules = ModuleMap::new();
    assert_eq!(table.read(1, &image, 8, &modules).unwrap(), "A");
    assert_eq!(table.read(2, &image, 8, &modules).unwrap(), "NaN");
    assert!(
        table
            .freeze_patch(1, &image, 8, &modules, "A")
            .unwrap()
            .is_none()
    );
    assert!(
        table
            .freeze_patch(2, &image, 8, &modules, "NaN")
            .unwrap()
            .is_none()
    );
    assert_eq!(
        table
            .freeze_patch(1, &image, 8, &modules, "B")
            .unwrap()
            .unwrap()
            .bytes,
        b"B\0\0\0"
    );
}

#[test]
fn ce_literal_zero_does_not_replace_the_inherited_base() {
    let table = Table::parse(
        r#"<CheatTable CheatEngineTableVersion="45"><CheatEntries>
<CheatEntry><ID>1</ID><GroupHeader>1</GroupHeader><Address>20</Address><CheatEntries>
  <CheatEntry><ID>2</ID><GroupHeader>1</GroupHeader><Address>0</Address><CheatEntries>
    <CheatEntry><ID>3</ID><VariableType>Byte</VariableType><Address>+4</Address></CheatEntry>
  </CheatEntries></CheatEntry>
  <CheatEntry><ID>4</ID><GroupHeader>1</GroupHeader><Address>00000000</Address><CheatEntries>
    <CheatEntry><ID>5</ID><VariableType>Byte</VariableType><Address>+4</Address></CheatEntry>
  </CheatEntries></CheatEntry>
</CheatEntries></CheatEntry>
</CheatEntries></CheatTable>"#,
    )
    .unwrap()
    .table;
    let mut bytes = vec![0; 0x30];
    bytes[0x4] = 5;
    bytes[0x24] = 3;
    let image = Snapshot::new(0, bytes).unwrap();
    let modules = ModuleMap::new();
    assert_eq!(table.resolve(2, &image, 8, &modules).unwrap(), 0);
    assert_eq!(table.read(3, &image, 8, &modules).unwrap(), "3");
    assert_eq!(table.read(5, &image, 8, &modules).unwrap(), "5");
    assert_eq!(
        Address::parse(&Address::absolute(0).base_expression()).unwrap(),
        Address::absolute(0)
    );
    assert_eq!(Table::parse(&table.to_xml().unwrap()).unwrap().table, table);
}
