use ce_core::{
    FieldMatch, Kind, MAX_GUESS_BYTES, MAX_STRUCTURE_FIELDS, MAX_STRUCTURE_SAMPLES, Snapshot,
    StructureField, StructureLayout, ValueType, compare_field, field_match,
};

fn field(value_type: ValueType) -> StructureField {
    StructureField {
        reference: None,
        custom_name: None,
        name: "样本".into(),
        offset: 0,
        value_type,
        show_hex: false,
    }
}

#[test]
fn compare_uses_raw_bytes_including_padding_but_ignores_bits_outside_the_field() {
    let image = Snapshot::new(0x1000, vec![1, 0x80, 1, 0, 0x81, 0x80, 0, 0]).unwrap();
    let bases = [0x1000, 0x1004];
    let bits = field(ValueType::bits(0, 7).unwrap());
    let row = compare_field(&image, &bases, &bits).unwrap();
    assert_eq!(row.state, FieldMatch::Same);
    assert_eq!(row.samples[0].value.as_deref(), Some("0000001"));
    let cross = field(ValueType::bits(7, 2).unwrap());
    assert_eq!(
        field_match(&image, &bases, &cross).unwrap(),
        FieldMatch::Different
    );
    let text = field(ValueType::new(Kind::Utf8, 4).unwrap());
    assert_eq!(
        field_match(&image, &bases, &text).unwrap(),
        FieldMatch::Unreadable
    );
    let padded = Snapshot::new(0x1000, b"A\0BC".iter().chain(b"A\0DE").copied().collect()).unwrap();
    let row = compare_field(&padded, &bases, &text).unwrap();
    assert_eq!(row.samples[0].value, row.samples[1].value);
    assert_eq!(row.state, FieldMatch::Different);
    let short = compare_field(&image, &[0x1000, 0x1007], &text).unwrap();
    assert_eq!(short.state, FieldMatch::Unreadable);
    assert!(short.samples[1].error.is_some());
    assert!(compare_field(&image, &[], &bits).is_err());
    assert!(compare_field(&image, &[0x1000; MAX_STRUCTURE_SAMPLES + 1], &bits).is_err());
}

#[test]
fn suggestion_is_flat_and_round_trips_as_a_modern_csx() {
    let mut data = vec![];
    for (count, negative, ratio, text) in [
        (5u32, -3i32, 0.25f32, b"alpha\0"),
        (10, -4, 1.25, b"bravo\0"),
    ] {
        data.extend(count.to_le_bytes());
        data.extend(negative.to_le_bytes());
        data.extend(ratio.to_le_bytes());
        data.extend(text);
        data.extend([0, 0]);
        for word in "南北中\0".encode_utf16() {
            data.extend(word.to_le_bytes());
        }
        data.extend(1u32.to_le_bytes());
    }
    let source = Snapshot::new(0x3000, data).unwrap();
    let bases = [0x3000, 0x3020];
    let layout = StructureLayout::suggest(&source, &bases, 32).unwrap();
    let kinds: Vec<_> = layout
        .fields
        .iter()
        .map(|field| field.value_type.kind())
        .collect();
    assert_eq!(
        kinds,
        [
            Kind::U32,
            Kind::I32,
            Kind::F32,
            Kind::Utf8,
            Kind::Bytes,
            Kind::Utf16,
            Kind::U32
        ]
    );
    let reloaded = StructureLayout::parse(&layout.to_xml().unwrap()).unwrap();
    assert_eq!(reloaded.layouts.as_slice(), std::slice::from_ref(&layout));
    let rows = layout.compare(&source, &bases).unwrap();
    assert_eq!(rows[0].state, FieldMatch::Different);
    assert_eq!(rows[5].state, FieldMatch::Same);
    assert_eq!(rows[5].samples[1].value.as_deref(), Some("南北中"));
    let mut total = 0;
    for field in &layout.fields {
        assert_eq!(field.offset, total as i64);
        total += field.value_type.width();
    }
    assert_eq!(total, 32);
}

#[test]
fn suggestion_respects_limits_end_of_image_and_high_address_values() {
    let base = 0x180000000_u64;
    let mut data = vec![0; MAX_GUESS_BYTES];
    data[..8].copy_from_slice(&(base + 32).to_le_bytes());
    let image = Snapshot::new(base, data).unwrap();
    let layout = StructureLayout::suggest(&image, &[base], MAX_GUESS_BYTES).unwrap();
    assert_eq!(layout.fields[0].value_type.kind(), Kind::U64);
    assert!(layout.fields[0].show_hex);
    let tail = StructureLayout::suggest(&image, &[image.last() - 2], 3).unwrap();
    assert_eq!(tail.fields[0].value_type.width(), 2);
    assert_eq!(tail.fields[1].value_type.width(), 1);
    for length in [0, MAX_GUESS_BYTES + 1] {
        assert!(StructureLayout::suggest(&image, &[base], length).is_err());
    }
    assert!(StructureLayout::suggest(&image, &[base, image.last()], 2).is_err());
    let image = Snapshot::new(0, vec![0; MAX_GUESS_BYTES]).unwrap();
    let layout = StructureLayout::suggest(&image, &[0], MAX_GUESS_BYTES).unwrap();
    assert_eq!(layout.fields.len(), MAX_STRUCTURE_FIELDS);
    assert!(
        layout
            .fields
            .iter()
            .all(|field| field.value_type.kind() == Kind::U32)
    );
}

#[test]
fn legacy_text_is_compared_losslessly_and_never_exported_as_utf8() {
    let ty = ValueType::new(Kind::CodePage(ce_core::LegacyEncoding::Gbk), 4).unwrap();
    let mut data = ty.encode("中文", &[0; 4], false).unwrap();
    data.extend([0x81, 0x00, 0, 0]);
    let source = Snapshot::new(0, data).unwrap();
    let layout = StructureLayout {
        name: "编码".into(),
        fields: vec![field(ty)],
    };
    let row = layout.compare(&source, &[0, 4]).unwrap().remove(0);
    assert_eq!(row.state, FieldMatch::Unreadable);
    assert_eq!(row.samples[0].value.as_deref(), Some("中文"));
    assert!(layout.to_xml().is_err());
}
