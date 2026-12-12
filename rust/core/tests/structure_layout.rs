use ce_core::{Kind, Snapshot, StructureField, StructureLayout, ValueType, read_structure};

#[test]
fn imports_native_csx_attributes_and_expands_repeated_fields() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<Structures>
  <Structure Name="样本 &amp; 标签" DoNotSaveLocal="1" AutoCreate="0" AutoCreateStructsize="4096"
      AutoDestroy="0" AutoFill="0" DefaultHex="0" RLECompression="1">
    <Elements>
      <Element Offset="-4" OffsetHex="FFFFFFFC" Vartype="4 Bytes" Bytesize="4" DisplayMethod="signed integer" Description="生命"/>
      <Element Offset="0" OffsetHex="00000000" Vartype="Float" Bytesize="4" DisplayMethod="hexadecimal" Description="速度"/>
      <Element Offset="4" Vartype="Double" Bytesize="8" DisplayMethod="signed integer"/>
      <Element Offset="12" Vartype="Unicode String" Bytesize="6" DisplayMethod="unsigned integer" Description="文本"/>
      <Element Offset="18" Vartype="2 Bytes" Bytesize="2" DisplayMethod="unsigned integer" RLECount="3"/>
    </Elements>
  </Structure>
</Structures>"#;
    let imported = StructureLayout::parse(xml).unwrap();
    assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
    let layout = &imported.layouts[0];
    assert_eq!(layout.name, "样本 & 标签");
    assert_eq!(layout.fields.len(), 7);
    assert_eq!(layout.fields[0].value_type.kind(), Kind::I32);
    assert!(layout.fields[1].show_hex);
    assert_eq!(layout.fields[2].value_type.kind(), Kind::F64);
    assert_eq!(layout.fields[3].value_type.kind(), Kind::Utf16);
    assert_eq!(layout.fields[3].value_type.len(), 3);
    assert_eq!(
        layout.fields[4..]
            .iter()
            .map(|field| field.offset)
            .collect::<Vec<_>>(),
        [18, 20, 22]
    );

    let mut bytes = Vec::new();
    bytes.extend_from_slice(&(-100i32).to_le_bytes());
    bytes.extend_from_slice(&1.5f32.to_le_bytes());
    bytes.extend_from_slice(&1.25f64.to_le_bytes());
    bytes.extend("猫\0\0".encode_utf16().flat_map(u16::to_le_bytes));
    bytes.extend_from_slice(&[1, 0, 2, 0, 3, 0]);
    let image = Snapshot::new(0x1000, bytes).unwrap();
    let rows = read_structure(&image, 0x1004, &layout.fields);
    let values: Vec<_> = rows
        .iter()
        .map(|row| row.value.as_deref().unwrap())
        .collect();
    assert_eq!(values, ["-100", "3FC00000", "1.25", "猫", "1", "2", "3"]);
    let canonical = layout.to_xml().unwrap();
    assert!(canonical.contains("Offset=\"-4\" OffsetHex=\"FFFFFFFC\""));
    let recovered = StructureLayout::parse(&canonical).unwrap();
    assert_eq!(recovered, imported);
}

#[test]
fn imports_embedded_layouts_as_data_and_reports_unsupported_fields() {
    let xml = r#"<CheatTable CheatEngineTableVersion="45">
<CheatEntries/>
<LuaScript>embedded content</LuaScript>
<Structures StructVersion="2">
  <Structure Name="第一项" AutoCreate="1"><Elements>
    <Element Offset="0" Vartype="String" Bytesize="5" Description="文本"/>
    <Element Offset="5" Vartype="Array of byte" Bytesize="3" Description="字节"/>
    <Element Offset="8" Vartype="Pointer" Bytesize="8" ChildStruct="第一项" DisplayMethod="unsigned integer"/>
    <Element Offset="16" Vartype="Pointer" Bytesize="8" Nested="1" ChildStruct="第一项"/>
    <Element Offset="24" Vartype="Custom" Bytesize="1" Customtype="任意"/>
    <Element Offset="25" Vartype="Unicode String" Bytesize="3"/>
    <Element Offset="28" Vartype="4 Bytes" Bytesize="2"/>
  </Elements></Structure>
  <Structure Name="第二项"><Elements><Element Offset="12" Vartype="Byte" Bytesize="1"/></Elements></Structure>
</Structures>
</CheatTable>"#;
    let import = StructureLayout::parse(xml).unwrap();
    assert_eq!(import.layouts.len(), 2);
    assert_eq!(import.layouts[0].fields.len(), 5);
    assert_eq!(import.layouts[0].fields[0].value_type.kind(), Kind::Utf8);
    assert_eq!(import.layouts[0].fields[1].value_type.kind(), Kind::Bytes);
    assert_eq!(import.layouts[0].fields[2].value_type.kind(), Kind::U64);
    assert!(!import.layouts[0].fields[2].show_hex);
    assert_eq!(
        import.layouts[0].fields[2]
            .reference
            .as_ref()
            .unwrap()
            .name(),
        Some("第一项")
    );
    assert!(
        import.layouts[0].fields[3]
            .reference
            .as_ref()
            .unwrap()
            .nested
    );
    assert_eq!(
        import.layouts[0].fields[4].value_type.kind(),
        Kind::UnboundCustom
    );
    assert_eq!(import.layouts[1].fields[0].offset, 12);
    let warnings = import.warnings.join("\n");
    for expected in ["脚本", "自动生成", "自定义类型", "偶数", "标称宽度"] {
        assert!(warnings.contains(expected), "{warnings}");
    }
    let exported = import.layouts[0].to_xml().unwrap();
    assert!(!exported.contains("LuaScript"));
    assert!(exported.contains("ChildStruct"));
    assert!(exported.contains("Vartype=\"Pointer\""));
}

#[test]
fn rejects_dtd_malformed_roots_and_bounded_expansion() {
    for xml in [
        r#"<!DOCTYPE Structures SYSTEM "file:///tmp/never-read"><Structures/>"#,
        "<Structures><Structure></Structures>",
        "<CheatTable><Structures/><Structures/></CheatTable>",
        r#"<Structures xmlns="https://invalid.test"/>"#,
    ] {
        assert!(StructureLayout::parse(xml).is_err(), "accepted {xml}");
    }
    let result = StructureLayout::parse(
        r#"<Structures><Structure Name="边界"><Elements>
<Element Offset="0" Vartype="Byte" Bytesize="1" RLECount="1000000000"/>
<Element Offset="2147483647" Vartype="Byte" Bytesize="1" RLECount="2"/>
<Element Offset="-2147483648" Vartype="Byte" Bytesize="1"/>
</Elements></Structure></Structures>"#,
    )
    .unwrap();
    assert_eq!(result.layouts[0].fields.len(), 1);
    assert_eq!(result.layouts[0].fields[0].offset, i64::from(i32::MIN));
    assert_eq!(result.warnings.len(), 2);
}

#[test]
fn saves_safe_attributes_and_rejects_layouts_outside_the_csx_format() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("结构.CSX");
    let mut layout = StructureLayout {
        name: "示例 \"<&>\t\r\n字段".to_owned(),
        fields: vec![StructureField {
            reference: None,
            custom_name: None,
            name: "标签，与 \"特殊\" 字符\t\n".to_owned(),
            offset: -16,
            value_type: ValueType::new(Kind::U64, 1).unwrap(),
            show_hex: true,
        }],
    };
    layout.save(&path, false).unwrap();
    assert!(layout.save(&path, false).is_err());
    assert_eq!(
        StructureLayout::load(&path).unwrap().layouts,
        [layout.clone()]
    );
    layout.fields[0].offset = i64::MAX;
    assert!(layout.save(&path, true).is_err());
    layout.fields[0].offset = -16;
    layout.fields[0].value_type = ValueType::bits(2, 4).unwrap();
    assert!(layout.save(&path, true).is_err());
    layout.fields[0].value_type = ValueType::new(Kind::I64, 1).unwrap();
    assert!(layout.save(&path, true).is_err());
    layout.fields[0].value_type = ValueType::new(Kind::U64, 1).unwrap();
    assert_eq!(StructureLayout::load(&path).unwrap().layouts, [layout]);
}
