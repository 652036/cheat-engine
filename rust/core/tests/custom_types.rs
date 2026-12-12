//! Numeric descriptors must preserve exact storage units through scans, tables,
//! batch edits and persistence. None of these tests uses an external process.
use ce_core::{
    Alignment, Editor, FieldMatch, FloatMode, FreezeBook, FreezeMode, Kind, Mode, ModuleMap,
    Number, NumericFormat, Pattern, Progress, Query, RangeSpec, Result, ResultRows, RowEdit,
    ScanWorkspace, Search, Snapshot, StructureLayout, Table, ValueType, WorkspaceDraft,
    WorkspacePage, WorkspaceRound, compare_field,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};

fn ty(spec: &str) -> ValueType {
    ValueType::new(spec.parse().unwrap(), 0).unwrap()
}

fn aligned(width: usize) -> RangeSpec {
    RangeSpec {
        alignment: Alignment::Multiple(width as u64),
        ..Default::default()
    }
}

fn query(spec: &str, mode: Mode, value: &str) -> Query {
    Query {
        kind: spec.parse().unwrap(),
        mode,
        value: value.into(),
        ..Default::default()
    }
}

#[test]
fn descriptor_is_closed_validated_and_serializes_as_a_canonical_literal() {
    assert!(size_of::<NumericFormat>() <= 4);
    for base in NumericFormat::BASES {
        for big_endian in [false, true] {
            for decimals in 0..=NumericFormat::MAX_DECIMALS {
                let format = NumericFormat::new(base, big_endian, decimals);
                if base.is_float() && decimals > 0 {
                    assert!(format.is_err());
                    continue;
                }
                let format = format.unwrap();
                let kind = Kind::Custom(format);
                assert_eq!(format.width(), ValueType::new(base, 0).unwrap().width());
                assert_eq!(format.to_string().parse::<Kind>().unwrap(), kind);
                assert_eq!(kind.storage_kind(), base);
                assert_eq!(kind.is_big_endian(), big_endian);
                assert_eq!(kind.is_float(), base.is_float());
                assert_eq!(kind.is_int(), base.is_int());
                assert!(kind.is_numeric() && !kind.is_text());
                let json = serde_json::to_string(&kind).unwrap();
                assert_eq!(serde_json::from_str::<Kind>(&json).unwrap(), kind);
            }
        }
    }
    assert_eq!(" I32BE:2 ".parse::<Kind>().unwrap().to_string(), "i32be:2");
    for invalid in [
        "",
        "custom",
        "unbound-custom",
        "u24be",
        "f32le:0",
        "i32:2",
        "le",
        "i32le:",
        "i64be:19",
        "u32le:+1",
        "u16le:-1",
        "utf8be",
        "gbkle",
        "bitsle",
        "i32le:2e1",
        "f64le:4",
        "u64be:1:2",
        "i16be\0",
        "u32le😀",
    ] {
        assert!(invalid.parse::<Kind>().is_err(), "{invalid}");
        let json = serde_json::json!({"Custom": invalid});
        assert!(serde_json::from_value::<Kind>(json).is_err());
    }
    for invalid in [
        Kind::Bytes,
        Kind::Utf8,
        Kind::Bits,
        Kind::UnboundCustom,
        ty("u16be").kind(),
    ] {
        assert!(NumericFormat::new(invalid, false, 0).is_err());
    }
    assert!(serde_json::from_str::<Kind>(r#""UnboundCustom""#).is_err());
    assert!("gbk".parse::<Kind>().unwrap().is_text());
    assert_eq!("utf16".parse::<Kind>().unwrap(), Kind::Utf16);
    assert_eq!("i32".parse::<Kind>().unwrap(), Kind::I32);
}

#[test]
fn decimal_scaling_does_not_round_via_binary_floating_point() -> Result<()> {
    for (spec, text, canonical, units) in [
        ("i32be:2", "+12.34000", "12.34", 1234),
        ("i32le:2", "-.01", "-0.01", -1),
        (
            "i64be:18",
            "-9.223372036854775808",
            "-9.223372036854775808",
            i64::MIN as i128,
        ),
        (
            "u64le:18",
            "18.446744073709551615",
            "18.446744073709551615",
            u64::MAX as i128,
        ),
        (
            "i64le:2",
            "90071992547409.93",
            "90071992547409.93",
            9_007_199_254_740_993,
        ),
        (
            "u64be",
            "18446744073709551615",
            "18446744073709551615",
            u64::MAX as i128,
        ),
        (
            "i64le",
            "-9223372036854775808",
            "-9223372036854775808",
            i64::MIN as i128,
        ),
        ("u8be:3", ".255", "0.255", 255),
        ("i8le:3", "-0.128", "-0.128", -128),
    ] {
        let field = ty(spec);
        let mut expected = units.to_le_bytes()[..field.width()].to_vec();
        if field.kind().is_big_endian() {
            expected.reverse();
        }
        assert_eq!(field.encode(text, &[], false)?, expected, "{spec}");
        assert_eq!(field.format(&expected, false)?, canonical);
        assert_eq!(field.parse_number(text, false)?, Number::Int(units));
        assert_eq!(field.number(&expected)?, Number::Int(units));
        let hex = field.format(&expected, true)?;
        assert_eq!(field.encode(&hex, &[], true)?, expected);
        assert_eq!(field.parse_number(&hex, true)?, Number::Int(units));
        assert!(field.number(&expected[1..]).is_err());
        let mut longer = expected;
        longer.extend_from_slice(&[1; 16]);
        assert_eq!(field.format(&longer, false)?, canonical);
    }
    assert_eq!(ty("i32be:2").encode("12.34", &[], false)?, [0, 0, 4, 0xd2]);
    assert_eq!(ty("i16be:2").encode("-1", &[], true)?, [0xff, 0xff]);
    assert_eq!(ty("i16be:2").format(&[0xff, 0x9c], false)?, "-1.00");
    for (spec, values) in [
        (
            "u64be:18",
            &["18.446744073709551616", "-0.000000000000000001"][..],
        ),
        (
            "i64le:18",
            &["-9.223372036854775809", "9.223372036854775808"],
        ),
        (
            "i16be:2",
            &[
                "327.68", "-327.69", "1.2340", "NaN", ".", "--1", "1e2", "+", "", "1. 2", "0x20",
                "１.２",
            ],
        ),
        ("u8le:3", &["0.256", "-0.001"]),
    ] {
        for value in values {
            assert!(
                ty(spec).encode(value, &[], false).is_err(),
                "{spec} {value}"
            );
            assert!(ty(spec).parse_number(value, false).is_err());
        }
    }
    assert!(
        ty("u64be:18")
            .encode(&"9".repeat(100_000), &[], false)
            .is_err()
    );
    Ok(())
}

#[test]
fn ieee_storage_respects_endian_and_rejects_non_finite_and_underflowing_writes() -> Result<()> {
    for spec in ["f32be", "f32le", "f64be", "f64le"] {
        let field = ty(spec);
        for value in ["0", "-0", "1.25", "-2.5", "1e-30"] {
            let native = ValueType::new(field.kind().storage_kind(), 0)?;
            let mut bytes = native.encode(value, &[], false)?;
            if field.kind().is_big_endian() {
                bytes.reverse()
            }
            assert_eq!(field.encode(value, &[], false)?, bytes);
            let exact = field.format(&bytes, false)?;
            assert_eq!(field.encode(&exact, &[], false)?, bytes);
            let hex = field.format(&bytes, true)?;
            assert_eq!(field.encode(&hex, &[], true)?, bytes);
        }
        for invalid in ["inf", "-Infinity", "NaN", "1e5000", "1e-5000"] {
            assert!(
                field.encode(invalid, &[], false).is_err(),
                "{spec} {invalid}"
            );
        }
        assert!(
            field
                .encode(
                    if field.width() == 4 {
                        "7FC00000"
                    } else {
                        "7FF0000000000000"
                    },
                    &[],
                    true
                )
                .is_err()
        );
    }
    assert!(ty("f32be").encode("1e39", &[], false).is_err());
    assert_eq!(
        ty("f64be").encode("-0.0e-1", &[], false)?,
        (-0.0f64).to_be_bytes()
    );
    Ok(())
}

#[test]
fn exact_range_delta_and_percent_match_every_storage_type_and_byte_order() -> Result<()> {
    let p = Progress::default();
    for base in NumericFormat::BASES {
        for be in [false, true] {
            for scale in [0, 1] {
                if base.is_float() && scale > 0 {
                    continue;
                }
                let format = NumericFormat::new(base, be, scale)?;
                let spec = format.to_string();
                let ty = ty(&spec);
                let range = aligned(ty.width());
                let snapshot = |values: &[&str]| {
                    let mut bytes = Vec::new();
                    for value in values {
                        bytes.extend(ty.encode(value, &[], false)?);
                    }
                    Snapshot::new(0x1000, bytes)
                };
                let initial = snapshot(&["1", "2", "4"])?;
                let next = snapshot(&["2", "3", "1"])?;
                for (mode, count) in [
                    (Mode::Unknown, 3),
                    (Mode::Exact, 1),
                    (Mode::Less, 1),
                    (Mode::Greater, 1),
                    (Mode::Between, 2),
                ] {
                    let mut q = query(&spec, mode, "2");
                    q.value2 = "4".into();
                    let search = Search::first(&initial, &q, &range, &p)?;
                    assert_eq!(search.len(), count, "{spec} {mode:?}");
                    if mode == Mode::Exact {
                        assert_eq!(search.address(0), Some(0x1000 + ty.width() as u64));
                    }
                }
                let first = Search::first(&initial, &query(&spec, Mode::Unknown, ""), &range, &p)?;
                for (mode, literal, percent, count) in [
                    (Mode::Changed, "", false, 3),
                    (Mode::Unchanged, "", false, 0),
                    (Mode::Increased, "", false, 2),
                    (Mode::Decreased, "", false, 1),
                    (Mode::IncreasedBy, "1", false, 2),
                    (Mode::DecreasedBy, "3", false, 1),
                    (Mode::IncreasedBy, "50", true, 1),
                    (Mode::DecreasedBy, "75", true, 1),
                ] {
                    let mut q = query(&spec, mode, literal);
                    q.percentage = percent;
                    let result = first.next(&next, &q, None, &p)?;
                    assert_eq!(result.len(), count, "{spec} {mode:?} {literal}");
                }
            }
        }
    }
    let bytes = [1.24f32, -3.5]
        .into_iter()
        .flat_map(f32::to_be_bytes)
        .collect();
    let image = Snapshot::new(0, bytes)?;
    let mut q = query("f32be", Mode::Exact, "1.2");
    q.float_mode = FloatMode::Rounded;
    assert_eq!(
        Search::first(&image, &q, &aligned(4), &p)?.address(0),
        Some(0)
    );
    q.hex = true;
    q.value = "C0600000".into();
    assert_eq!(
        Search::first(&image, &q, &aligned(4), &p)?.address(0),
        Some(4)
    );
    Ok(())
}

#[test]
fn signed_deltas_can_span_the_entire_64_bit_range_in_storage_units() -> Result<()> {
    let old = Snapshot::new(0, i64::MIN.to_be_bytes().to_vec())?;
    let new = Snapshot::new(0, i64::MAX.to_be_bytes().to_vec())?;
    let p = Progress::default();
    let mut q = query("i64be:18", Mode::Less, "-0.01");
    let search = Search::first(&old, &q, &aligned(8), &p)?;
    assert_eq!(search.len(), 1);
    q.mode = Mode::IncreasedBy;
    q.value = "18.446744073709551615".into();
    let next = search.next(&new, &q, None, &p)?;
    assert_eq!(next.len(), 1);
    for invalid in ["-0.01", "18.446744073709551616", "0.0000000000000000001"] {
        q.value = invalid.into();
        assert!(search.next(&new, &q, None, &p).is_err());
    }
    q.kind = "i64le:18".parse()?;
    q.mode = Mode::Changed;
    assert!(search.next(&new, &q, None, &p).is_err());
    Ok(())
}

#[test]
fn selection_batches_export_and_group_picks_keep_the_full_format() -> Result<()> {
    let progress = Progress::default();
    let bytes = [1234i32, -25, 1234]
        .into_iter()
        .flat_map(i32::to_be_bytes)
        .collect();
    let image = Snapshot::new(0x1000, bytes)?;
    let scan = Search::first(
        &image,
        &query("i32be:2", Mode::Exact, "12.34"),
        &aligned(4),
        &progress,
    )?;
    let rows = ResultRows::all(scan.len());
    assert_eq!(rows.len(), 2);
    let edits = scan.prepare_edits(&image, &rows, RowEdit::Value("-0.25", false))?;
    let mut editor = Editor::new(image.clone());
    assert!(editor.apply(edits)?);
    assert_eq!(editor.image().bytes(), (-25i32).to_be_bytes().repeat(3));
    assert!(
        scan.prepare_edits(editor.image(), &rows, RowEdit::Value("0.005", false))
            .is_err()
    );
    let dir = tempfile::tempdir()?;
    let csv = dir.path().join("out.csv");
    scan.export_csv(&csv, false, editor.image(), &rows, &progress)?;
    let text = fs::read_to_string(csv)?;
    assert!(text.contains(r#"0x1000,i32be:2,4,0,"-0.25","12.34""#));
    let restore = scan.prepare_edits(editor.image(), &rows, RowEdit::Restore(&image))?;
    assert!(editor.apply(restore)?);
    assert_eq!(editor.image().bytes(), image.bytes());

    let mixed = Snapshot::new(0x8000, vec![0, 0, 4, 0xd2, 0x34, 0x12, 0xbf, 0x80, 0, 0])?;
    let group = "i32be:2rp:12.30..12.35 u16lep:4660 f32berp:-2..0";
    let search = Search::first(
        &mixed,
        &query("group", Mode::Exact, group),
        &RangeSpec::default(),
        &progress,
    )?;
    let session = dir.path().join("group.cescan");
    search.save(&session, false)?;
    let loaded = Search::load(&session)?;
    let hits = loaded.watch_hits(&ResultRows::all(1))?;
    assert_eq!(
        hits.iter()
            .map(|hit| (hit.address, hit.ty))
            .collect::<Vec<_>>(),
        [
            (0x8000, ty("i32be:2")),
            (0x8004, ty("u16le")),
            (0x8006, ty("f32be"))
        ]
    );
    assert!(Pattern::parse(Kind::Group, "i32be:2:1.235", true).is_err());
    assert!(
        Pattern::parse(Kind::Group, "i32be:2:12.34 u16le:0x1234 f32be:-1", true)?
            .matches(mixed.bytes())
    );
    Ok(())
}

fn resign(data: &mut [u8]) {
    let end = data.len() - 4;
    let hash = crc32fast::hash(&data[..end]);
    data[end..].copy_from_slice(&hash.to_le_bytes());
}

#[test]
fn session_and_workspace_roundtrip_preserve_byte_order_scale_and_type_identity() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let session = dir.path().join("exact.cescan");
    let workspace = dir.path().join("all.cework");
    let image = Snapshot::new(0x1000, vec![0x12, 0x34, 0x41, 0x00, 0x41, 0x00, 0x41, 0x00])?;
    let mut pages = Vec::new();
    for spec in [
        "u64be:18",
        "i16le:2",
        "f64be",
        "u8be",
        "u32",
        "utf16",
        "gbk",
        "utf8",
        "shift_jis",
    ] {
        let mut q = query(spec, Mode::Unknown, "");
        q.value_len = 1;
        let scan = Search::first(&image, &q, &RangeSpec::default(), &Progress::default())?;
        scan.save(&session, true)?;
        let actual = Search::load(&session)?;
        assert_eq!(actual.single_type(), scan.single_type());
        assert_eq!(actual.image().bytes(), image.bytes());
        assert_eq!(actual.len(), scan.len());
        if spec == "u64be:18" {
            let valid = fs::read(&session)?;
            assert_eq!(&valid[10..16], &[0x93, 18, 8, 0, 0, 0]);
            for (index, bad) in [(10, 0x9a), (10, 0xb3), (10, 0x99), (11, 19), (12, 4)] {
                let mut corrupted = valid.clone();
                corrupted[index] = bad;
                resign(&mut corrupted);
                fs::write(&session, &corrupted)?;
                assert!(Search::load(&session).is_err(), "{index} -> {bad}");
            }
        }
        pages.push(WorkspacePage {
            name: spec.into(),
            draft: WorkspaceDraft {
                query: q,
                ..Default::default()
            },
            history: vec![WorkspaceRound {
                results: scan,
                mode: Some(Mode::Unknown),
                duration: None,
                show_hex: false,
            }],
            ..Default::default()
        });
    }
    let original = ScanWorkspace {
        image,
        pages,
        active: 1,
    };
    original.save(&workspace, false)?;
    let restored = ScanWorkspace::load(&workspace)?;
    for (expected, actual) in original.pages.iter().zip(&restored.pages) {
        assert_eq!(expected.draft, actual.draft);
        assert_eq!(
            actual.result().unwrap().single_type(),
            expected.result().unwrap().single_type()
        );
    }
    assert_eq!(restored.active, 1);
    let mut corrupted = fs::read(&workspace)?;
    let at = corrupted
        .windows(8)
        .position(|bytes| bytes == b"u64be:18")
        .unwrap();
    // The page title can match the descriptor. Locate the JSON variant itself.
    let prefix = br#""Custom":"u64be:18""#;
    let field = corrupted
        .windows(prefix.len())
        .position(|window| window == prefix)
        .unwrap();
    assert!(field + prefix.len() > at);
    corrupted[field + prefix.len() - 2] = b'9';
    resign(&mut corrupted);
    fs::write(&workspace, corrupted)?;
    assert!(ScanWorkspace::load(&workspace).is_err());
    Ok(())
}

#[test]
fn original_0_1_session_is_read_and_written_byte_for_byte() -> Result<()> {
    // Captured with ce-cli 0.1.0 for 34 12 56 78 34 12 at base 1000,
    // --type u16 --value 4660 --save-session old-u16.cescan.
    let fixture = [
        0x43, 0x45, 0x53, 0x43, 0x41, 0x4e, 0x1a, 0x0a, 0x01, 0x00, 0x01, 0x00, 0x02, 0x00, 0x00,
        0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, 0x01, 0x00,
        0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x05, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00,
        0x01, 0x00, 0x00, 0x00, 0x0d, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x02, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x04, 0x00, 0x34, 0x12, 0x56, 0x78, 0x34, 0x12, 0x6a, 0xfd, 0x03,
        0xe9,
    ];
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("original.cescan");
    fs::write(&path, fixture)?;
    let scan = Search::load(&path)?;
    assert_eq!(scan.single_type(), Some(ty("u16")));
    assert_eq!(
        (scan.address(0), scan.address(1)),
        (Some(0x1000), Some(0x1004))
    );
    scan.save(&path, true)?;
    assert_eq!(fs::read(path)?, fixture);
    Ok(())
}

fn custom_xml(definition: &str) -> String {
    format!(
        r#"<CheatTable CheatEngineTableVersion="45"><CheatEntries>
        <CheatEntry><ID>1</ID><Description>"价格"</Description><VariableType>Custom</VariableType>
          <CustomType>定点 &amp; 金额</CustomType>{definition}<Address>1000</Address>
          <Hotkeys><Hotkey><Action>Increase Value</Action><Keys><Key>17</Key><Key>18</Key><Key>72</Key></Keys><Value>0.01</Value></Hotkey></Hotkeys>
        </CheatEntry>
        <CheatEntry><ID>2</ID><VariableType>String</VariableType><Length>2</Length><CodePage>1</CodePage><CodePageName>gbk</CodePageName><Address>1008</Address></CheatEntry>
        <CheatEntry><ID>3</ID><VariableType>String</VariableType><Length>1</Length><Unicode>1</Unicode><Address>100A</Address></CheatEntry>
    </CheatEntries></CheatTable>"#
    )
}

#[test]
fn unbound_ct_is_inert_even_when_the_name_looks_like_a_known_format() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("foreign.CT");
    let out = dir.path().join("copy.CT");
    let image = Snapshot::new(0x1000, vec![0; 16])?;
    let modules = ModuleMap::new();
    for definition in [
        "",
        "<RustNumericFormat>unknown</RustNumericFormat>",
        "<RustNumericFormat>u32be:19</RustNumericFormat>",
    ] {
        let data = custom_xml(definition).replace("定点 &amp; 金额", "u32be");
        fs::write(&source, &data)?;
        let imported = Table::load(&source)?;
        assert!(!imported.warnings.is_empty());
        let table = imported.table;
        let entry = table.entry(1).unwrap();
        assert!(entry.unresolved_custom());
        assert_eq!(entry.metadata.custom_name.as_deref(), Some("u32be"));
        assert_eq!(entry.metadata.hotkeys.len(), 1);
        let inert = entry.value_type.unwrap();
        assert_eq!(inert.kind(), Kind::UnboundCustom);
        assert!(inert.is_empty());
        assert!(ValueType::new(Kind::UnboundCustom, 4).is_err());
        assert!(inert.number(image.bytes()).is_err());
        assert!(inert.encode("1", &[], false).is_err());
        assert!(entry.adjusted_value(image.bytes(), "1", true).is_err());
        assert!(table.resolve(1, &image, 8, &modules).is_err());
        assert!(table.read(1, &image, 8, &modules).is_err());
        assert!(table.read_display(1, &image, 8, &modules).is_err());
        assert!(table.edit_patch(1, &image, 8, &modules, "1").is_err());
        assert!(table.freeze_patch(1, &image, 8, &modules, "1").is_err());
        let bound = table.bind(&image, 8, &modules);
        let ids = BTreeSet::from([1, 2]);
        assert!(bound.capture(&ids).is_err());
        assert!(
            bound
                .edits(&BTreeMap::from([(2, "中".into()), (1, "1".into())]))
                .is_err()
        );
        let mut frozen = FreezeBook::default();
        assert!(
            frozen
                .arm(bound, &ids, FreezeMode::Exact, |_, _| true)
                .is_err()
        );
        assert!(frozen.is_empty());
        assert!(table.save(&source, true).is_err());
        assert_eq!(fs::read_to_string(&source)?, data);
        table.save(&out, true)?;
        let copy = Table::load(&out)?;
        assert_eq!(copy.table.entry(1), Some(entry));
        assert!(!fs::read_to_string(&out)?.contains("RustNumericFormat"));
    }
    let no_name = custom_xml("").replace("<CustomType>定点 &amp; 金额</CustomType>", "");
    let table = Table::parse(&no_name)?.table;
    assert!(table.entry(1).unwrap().unresolved_custom());
    assert!(
        Table::parse(&table.to_xml()?)?
            .table
            .entry(1)
            .unwrap()
            .unresolved_custom()
    );
    Ok(())
}

#[test]
fn checked_records_preserve_alias_precision_and_code_pages_through_freeze_and_restore() -> Result<()>
{
    let xml = custom_xml("<RustNumericFormat>i64be:2</RustNumericFormat>");
    let imported = Table::parse(&xml)?;
    assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
    let mut table = imported.table;
    let serialized = table.to_xml()?;
    assert!(serialized.contains("<CustomType>定点 &amp; 金额</CustomType>"));
    assert!(serialized.contains("<RustNumericFormat>i64be:2</RustNumericFormat>"));
    assert_eq!(Table::parse(&serialized)?.table, table);
    let image = |value: i64| {
        let mut bytes = value.to_be_bytes().to_vec();
        bytes.extend_from_slice(&[0xd6, 0xd0, 0x2d, 0x4e]);
        Snapshot::new(0x1000, bytes)
    };
    let raw = 9_007_199_254_740_993i64;
    let initial = image(raw)?;
    let next = image(raw + 1)?;
    let modules = ModuleMap::new();
    assert_eq!(table.read(1, &initial, 8, &modules)?, "90071992547409.93");
    assert_eq!(table.read(2, &initial, 8, &modules)?, "中");
    assert_eq!(table.read(3, &initial, 8, &modules)?, "中");
    let row = table.entry(1).unwrap();
    assert_eq!(row.signed(false)?, ty("u64be:2"));
    assert_eq!(row.signed(true)?, ty("i64be:2"));
    assert_eq!(
        row.adjusted_value(initial.bytes(), "0.01", true)?,
        "90071992547409.94"
    );
    assert_eq!(
        row.adjusted_value(initial.bytes(), "0.01", false)?,
        "90071992547409.92"
    );
    assert!(row.adjusted_value(initial.bytes(), "0.001", true).is_err());
    assert!(
        row.adjusted_value(&i64::MAX.to_be_bytes(), "0.01", true)
            .is_err()
    );
    assert!(
        row.adjusted_value(&i64::MIN.to_be_bytes(), "0.01", false)
            .is_err()
    );
    let selected = BTreeSet::from([1]);
    let bound = table.bind(&initial, 8, &modules);
    let captured = bound.capture(&selected)?;
    let mut frozen = FreezeBook::default();
    frozen.arm(bound, &selected, FreezeMode::AllowIncrease, |_, _| true)?;
    let accepted = frozen.step(table.bind(&next, 8, &modules), |_, _| true);
    assert!(accepted.patches.is_empty() && accepted.errors.is_empty());
    let reset = frozen.step(bound, |_, _| true);
    assert_eq!(reset.patches[0].bytes, (raw + 1).to_be_bytes());
    let mut editor = Editor::new(initial.clone());
    let patches = bound.edits(&BTreeMap::from([
        (1, "-0.01".into()),
        (2, "文".into()),
        (3, "文".into()),
    ]))?;
    assert!(editor.apply(patches)?);
    assert_eq!(table.read(1, editor.image(), 8, &modules)?, "-0.01");
    for id in [2, 3] {
        assert_eq!(table.read(id, editor.image(), 8, &modules)?, "文");
    }
    table.entry_mut(1).unwrap().value_type = Some(ty("i64le:2"));
    let changed = table.bind(editor.image(), 8, &modules);
    assert!(changed.restore(&captured).is_err());
    assert!(frozen.step(changed, |_, _| true).errors.contains_key(&1));
    Ok(())
}

#[test]
fn csx_and_embedded_structures_retain_aliases_and_refuse_mismatched_widths() -> Result<()> {
    let xml = r#"<Structures><Structure Name="订单"><Elements>
        <Element Offset="0" Vartype="Custom" Bytesize="4" Description="金额" Customtype="金额 &amp; 价格" RustNumericFormat="i32be:2"/>
        <Element Offset="4" Vartype="Custom" Bytesize="2" Customtype="u16be"/>
        <Element Offset="6" Vartype="Custom" Bytesize="2" Customtype="格式冲突" RustNumericFormat="f64le"/>
        <Element Offset="8" Vartype="Custom" Bytesize="4" Customtype="比例" RustNumericFormat="f32le"/>
    </Elements></Structure></Structures>"#;
    let layouts = StructureLayout::parse(xml)?;
    assert_eq!(layouts.warnings.len(), 2, "{:?}", layouts.warnings);
    let layout = &layouts.layouts[0];
    assert_eq!(layout.fields.len(), 4);
    assert_eq!(layout.fields[0].custom_name.as_deref(), Some("金额 & 价格"));
    let image = Snapshot::new(
        0x2000,
        vec![0, 0, 4, 0xd2, 0x12, 0x34, 0, 0, 0, 0, 0xa0, 0x3f],
    )?;
    let rows = layout.compare(&image, &[0x2000])?;
    assert_eq!(rows[0].samples[0].value.as_deref(), Some("12.34"));
    assert_eq!(rows[3].samples[0].value.as_deref(), Some("1.25"));
    for field in &layout.fields[1..3] {
        let result = compare_field(&image, &[0x2000, 0x2001], field)?;
        assert_eq!(result.state, FieldMatch::Unreadable);
        assert!(result.samples.iter().all(|sample| sample.address.is_none()
            && sample.value.is_none()
            && sample.error.is_some()));
    }
    let copy = StructureLayout::parse(&layout.to_xml()?)?;
    assert_eq!(copy.layouts, layouts.layouts);
    let table = Table {
        structures: layouts.layouts,
        ..Default::default()
    };
    assert_eq!(
        Table::parse(&table.to_xml()?)?.table.structures,
        table.structures
    );
    Ok(())
}

#[test]
fn custom_metadata_remains_data_in_the_explicit_local_extension_preview() -> Result<()> {
    use ce_core::extensions::{Access, ScriptContext, ScriptControl, run_script};
    let bytes = Snapshot::new(0x1000, u64::MAX.to_be_bytes().to_vec())?;
    let mut ctx = ScriptContext::new(bytes);
    let xml = custom_xml("<RustNumericFormat>u64be:2</RustNumericFormat>");
    ctx.table = Table::parse(&xml)?.table.into();
    let preview = run_script(
        ctx,
        r#"
        local row = getAddressList()[0]
        assert(row.CustomType=="定点 & 金额")
        assert(row.Value=="184467440737095516.15" and row.Type=="u64be:2")
        stageRecord(1,"184467440737095516.14")
    "#,
        Access::Preview,
        &ScriptControl::default(),
    )?;
    assert_eq!(preview.changes()[0].bytes, (u64::MAX - 1).to_be_bytes());
    Ok(())
}
