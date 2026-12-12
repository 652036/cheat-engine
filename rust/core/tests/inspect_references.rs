//! CE structure references are data. Only explicit paths read capture bytes.
use ce_core::{MAX_STRUCTURE_DEPTH, Snapshot, StructureLayout, Table, resolve_structure};

const SET: &str = r#"<Structures StructVersion="2">
  <Structure Name="Root"><Elements>
    <Element Description="child" Vartype="Pointer" Bytesize="4" Offset="0" ChildStruct="Sample &amp; Value" ChildStructStart="4" DisplayMethod="hexadecimal" ExpandChangesAddress="1"/>
  </Elements></Structure>
  <Structure Name="Sample &amp; Value"><Elements>
    <Element Description="inline" Vartype="Pointer" Bytesize="4" Offset="8" Nested="1" DisplayMethod="signed integer">
      <Structure Name="Local"><Elements>
        <Element Offset="0" Vartype="4 Bytes" Bytesize="4" Description="level"/>
      </Elements></Structure>
    </Element>
  </Elements></Structure>
</Structures>"#;

fn sample() -> Snapshot {
    let mut data = vec![0u8; 64];
    for (offset, value) in [(0, 0x1024u32), (4, 0x1034), (40, 75), (56, 45)] {
        data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    Snapshot::new(0x1000, data).unwrap()
}

#[test]
fn named_pointer_then_inline_local_round_trips_through_ct_and_csx() {
    let import = StructureLayout::parse(SET).unwrap();
    assert!(import.warnings.is_empty(), "{:?}", import.warnings);
    let written = import.to_xml().unwrap();
    for attr in [
        "ChildStructStart=\"4\"",
        "ExpandChangesAddress=\"1\"",
        "Nested=\"1\"",
        "DoNotSaveLocal=\"0\"",
        "ChildStruct=\"Sample &amp; Value\"",
    ] {
        assert!(written.contains(attr), "{attr} lost in {written}");
    }
    assert_eq!(StructureLayout::parse(&written).unwrap(), import);
    let xml = format!("<CheatTable><CheatEntries/>{SET}</CheatTable>");
    let parsed = Table::parse(&xml).unwrap();
    assert_eq!(parsed.table.structures, import.layouts);
    let ct = parsed.table.to_xml().unwrap();
    assert_eq!(Table::parse(&ct).unwrap().table.structures, import.layouts);

    let source = sample();
    let bases = [0x1000, 0x1004];
    let root = resolve_structure(&import.layouts, 0, &source, &bases, &[]).unwrap();
    assert_eq!(root.bases, bases);
    assert_eq!(root.layout.name, "Root");
    let child = resolve_structure(&import.layouts, 0, &source, &bases, &[0]).unwrap();
    assert_eq!(child.layout.name, "Sample & Value");
    assert_eq!(child.bases, [0x1020, 0x1030]);
    let inline = resolve_structure(&import.layouts, 0, &source, &bases, &[0, 0]).unwrap();
    assert_eq!(inline.layout.name, "Local");
    assert_eq!(inline.bases, [0x1028, 0x1038]);
    let data = inline.layout.compare(&source, &inline.bases).unwrap();
    assert_eq!(data[0].samples[0].value.as_deref(), Some("75"));
    assert_eq!(data[0].samples[1].value.as_deref(), Some("45"));
    assert!(resolve_structure(&import.layouts, 0, &source, &bases, &[0, 0, 0]).is_err());
}

#[test]
fn cycles_are_address_sensitive_and_fail_as_one_for_multiple_samples() {
    let import = StructureLayout::parse(
        r#"<Structures><Structure Name="List"><Elements>
        <Element Offset="0" Vartype="Pointer" Bytesize="8" ChildStruct="list"/>
    </Elements></Structure></Structures>"#,
    )
    .unwrap();
    let data = [0x1008_u64, 0x1000, 0x1010, 0, 0xffff]
        .into_iter()
        .flat_map(u64::to_le_bytes)
        .collect();
    let image = Snapshot::new(0x1000, data).unwrap();
    let visit =
        |bases: &[u64], path: &[usize]| resolve_structure(&import.layouts, 0, &image, bases, path);
    assert_eq!(visit(&[0x1000], &[0]).unwrap().bases, [0x1008]);
    assert!(
        visit(&[0x1000], &[0, 0])
            .unwrap_err()
            .to_string()
            .contains("循环")
    );
    assert!(
        visit(&[0x1000, 0x1010], &[0])
            .unwrap_err()
            .to_string()
            .contains("第 2 个样本")
    );
    assert!(
        visit(&[0x1018], &[0])
            .unwrap_err()
            .to_string()
            .contains("空指针")
    );
    for base in [0x1020, 0x1023, u64::MAX] {
        assert!(visit(&[base], &[0]).is_err());
    }
    assert!(
        visit(&[0x1000], &[0; MAX_STRUCTURE_DEPTH + 1])
            .unwrap_err()
            .to_string()
            .contains("16")
    );
    assert!(visit(&[], &[0]).is_err());
    assert!(visit(&[0x1000; 9], &[0]).is_err());
    assert!(visit(&[0x1000], &[256]).is_err());
}

#[test]
fn negative_child_offset_checked_without_wrapping_and_nested_ignores_pointer_adjustment() {
    let data = sample();
    let text = SET
        .replace("ChildStructStart=\"4\"", "ChildStructStart=\"-4\"")
        .replace("Nested=\"1\"", "Nested=\"1\" ChildStructStart=\"4\"");
    let import = StructureLayout::parse(&text).unwrap();
    assert!(
        import
            .warnings
            .iter()
            .any(|warning| warning.contains("不应用指针位移"))
    );
    let child = resolve_structure(&import.layouts, 0, &data, &[0x1000], &[0, 0]).unwrap();
    assert_eq!(child.bases, [0x1030]);
    assert_eq!(
        StructureLayout::parse(&import.to_xml().unwrap())
            .unwrap()
            .layouts,
        import.layouts
    );
    let text = SET.replace("ChildStructStart=\"4\"", "ChildStructStart=\"2147483647\"");
    let import = StructureLayout::parse(&text).unwrap();
    assert!(resolve_structure(&import.layouts, 0, &data, &[0x1000], &[0]).is_err());
}

#[test]
fn missing_duplicate_and_conflicting_definitions_never_resolve_by_accident() {
    for text in [
        SET.replace(
            "ChildStruct=\"Sample &amp; Value\"",
            "ChildStruct=\"missing\"",
        ),
        SET.replace(
            "</Structures>",
            "<Structure Name=\"Sample &amp; value\"/></Structures>",
        ),
    ] {
        let import = StructureLayout::parse(&text).unwrap();
        assert!(!import.warnings.is_empty());
        assert_eq!(
            StructureLayout::parse(&import.to_xml().unwrap())
                .unwrap()
                .layouts,
            import.layouts
        );
        assert!(resolve_structure(&import.layouts, 0, &sample(), &[0x1000], &[0]).is_err());
    }
    for attr in [
        "RLECount=\"2\"",
        "ChildStruct=\"Root\"",
        "ChildStructStart=\"x\"",
        "ExpandChangesAddress=\"yes\"",
    ] {
        let xml = SET.replace("Nested=\"1\"", &format!("Nested=\"1\" {attr}"));
        let result = StructureLayout::parse(&xml).unwrap();
        assert!(!result.warnings.is_empty());
        assert!(result.layouts[1].fields.is_empty());
    }
}

#[test]
fn nested_definition_limits_cover_import_export_and_combined_table_sets() {
    let mut local="<Structure Name=\"Leaf\"><Elements><Element Offset=\"0\" Bytesize=\"1\" Vartype=\"Byte\" RLECount=\"256\"/></Elements></Structure>".to_owned();
    for _ in 0..MAX_STRUCTURE_DEPTH + 2 {
        local = format!(
            "<Structure Name=\"Branch\"><Elements><Element Vartype=\"Pointer\" Offset=\"0\" Bytesize=\"4\">{local}</Element></Elements></Structure>"
        );
    }
    let deep = StructureLayout::parse(&format!("<Structures>{local}</Structures>")).unwrap();
    assert!(
        deep.warnings
            .iter()
            .any(|message| message.contains("超过 16 层"))
    );
    assert_eq!(
        StructureLayout::validate_set(&deep.layouts).unwrap(),
        (17, 16)
    );
    let local = r#"<Structure Name="Root"><Elements><Element Offset="0" Bytesize="4" Vartype="Pointer">
        <Structure Name="Leaf"><Elements><Element Offset="0" Bytesize="1" Vartype="Byte" RLECount="256"/></Elements></Structure>
        </Element></Elements></Structure>"#;
    let over = format!("<Structures>{}</Structures>", local.repeat(16));
    assert!(StructureLayout::parse(&over).is_err());
    let mut import = StructureLayout::parse(&format!("<Structures>{local}</Structures>")).unwrap();
    import.layouts = vec![import.layouts[0].clone(); 16];
    assert!(import.to_xml().is_err());
    let table = Table {
        structures: import.layouts,
        ..Default::default()
    };
    assert!(table.to_xml().is_err());
}
