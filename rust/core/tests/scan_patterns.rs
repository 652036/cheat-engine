use ce_core::{
    Alignment, Kind, LegacyEncoding, Mode, Pattern, Progress, Query, RangeSpec, Result, ResultRows,
    Search, SearchFamily, SearchOptions, Snapshot, ValueType,
};
use std::fs;

fn exact(kind: Kind, text: &str) -> Query {
    Query {
        kind,
        value: text.into(),
        ..Query::default()
    }
}

#[test]
fn authentic_code_page_bytes_roundtrip_in_search_and_storage() -> Result<()> {
    use LegacyEncoding::*;
    let fixtures: [(LegacyEncoding, &str, &[u8]); 5] = [
        (Gbk, "中文", &[0xD6, 0xD0, 0xCE, 0xC4]),
        (Gb18030, "😀", &[0x94, 0x39, 0xFC, 0x36]),
        (Big5, "中文", &[0xA4, 0xA4, 0xA4, 0xE5]),
        (Windows1252, "Été", &[0xC9, 0x74, 0xE9]),
        (ShiftJis, "日本", &[0x93, 0xFA, 0x96, 0x7B]),
    ];
    let dir = tempfile::tempdir()?;
    for (page, text, bytes) in fixtures {
        let kind = Kind::CodePage(page);
        assert_eq!(kind.to_string().parse::<Kind>()?, kind);
        assert_eq!(format!("cp{}", page.code_page()).parse::<Kind>()?, kind);
        assert_eq!(page.decode(bytes).as_deref(), Some(text));
        assert_eq!(page.encode(text)?, bytes);
        let ty = ValueType::new(kind, bytes.len() + 2)?;
        let mut padded = bytes.to_vec();
        padded.extend([0, 0]);
        assert_eq!(ty.encode(text, &[], false)?, padded);
        assert_eq!(ty.format(&padded, false)?, text);
        let snapshot = Snapshot::new(0x1000, [&[0xAA][..], bytes, &[0xFE]].concat())?;
        let result = Search::first(
            &snapshot,
            &exact(kind, text),
            &RangeSpec::default(),
            &Progress::default(),
        )?;
        assert_eq!(result.len(), 1);
        assert_eq!(result.address(0), Some(0x1001));
        assert_eq!(
            result.single_type(),
            Some(ValueType::new(kind, bytes.len())?)
        );
        let path = dir.path().join(page.name());
        result.save(&path, false)?;
        let decoded = Search::load(&path)?;
        assert_eq!(decoded.single_type(), result.single_type());
        assert_eq!(decoded.hit(0), result.hit(0));
        assert_eq!(
            decoded
                .next(&snapshot, &exact(kind, text), None, &Progress::default())?
                .len(),
            1
        );
    }
    Ok(())
}

#[test]
fn legacy_encoders_reject_loss_conversion_and_truncation() -> Result<()> {
    use LegacyEncoding::*;
    assert!(Gbk.decode(&[0x94, 0x39, 0xFC, 0x36]).is_none());
    assert!(Gbk.encode("😀").is_err());
    assert!(Windows1252.encode("中文").is_err());
    assert!(ShiftJis.encode("¥").is_err());
    assert!(
        ValueType::new(Kind::CodePage(Gbk), 3)?
            .encode("中文", &[], false)
            .is_err()
    );
    assert!(
        ValueType::new(Kind::CodePage(Gbk), 1)?
            .format(&[0xD6], false)
            .is_err()
    );
    let pattern = Pattern::parse(Kind::CodePage(Windows1252), "Été", false)?;
    assert!(pattern.matches(&[0xE9, b'T', 0xC9]));
    assert!(!pattern.matches(&[0xE9, b'T']));
    let group = Pattern::parse(Kind::Group, "1:5 gbkp:'中文' w:1", true)?;
    assert_eq!(
        group.selected_fields(&[5, 0xD6, 0xD0, 0xCE, 0xC4, 0]),
        Some(vec![(1, ValueType::new(Kind::CodePage(Gbk), 4)?)])
    );
    Ok(())
}

#[test]
fn mixed_bits_check_every_offset_cross_byte_and_reload() -> Result<()> {
    let data: Vec<u8> = (0u8..=255).map(|n| n.wrapping_mul(73)).collect();
    let snapshot = Snapshot::new(u64::MAX - 255, data.clone())?;
    let mut query = exact(Kind::Bits, "5");
    query.value_len = 4;
    let options = SearchOptions {
        any_bit: true,
        decimal_bits: true,
        ..Default::default()
    };
    let scan = Search::first_with_options(
        &snapshot,
        &query,
        &RangeSpec::default(),
        &options,
        &Progress::default(),
    )?;
    let mut expected = Vec::new();
    for start in 0..8u8 {
        for index in 0..data.len() {
            if index * 8 + start as usize + 4 > data.len() * 8 {
                continue;
            }
            let raw = u16::from_le_bytes([data[index], data.get(index + 1).copied().unwrap_or(0)]);
            if (raw >> start) & 15 == 5 {
                expected.push((snapshot.base() + index as u64, start));
            }
        }
    }
    assert_eq!(scan.family(), SearchFamily::BitOffsets);
    assert_eq!(scan.len(), expected.len());
    for (index, (address, start)) in expected.iter().enumerate() {
        let hit = scan.hit(index).unwrap();
        assert_eq!((hit.address, hit.ty.bit_start()), (*address, *start));
        assert_eq!(hit.ty.len(), 4);
    }
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("bits.cescan");
    scan.save(&path, false)?;
    let saved = Search::load(&path)?;
    assert_eq!(saved.family(), SearchFamily::BitOffsets);
    query.value_len = 0;
    let again = saved.next_with_options(&snapshot, &query, None, &options, &Progress::default())?;
    assert_eq!(again.len(), expected.len());
    let changed = Query {
        kind: Kind::Bits,
        mode: Mode::Changed,
        ..Query::default()
    };
    assert!(
        saved
            .next(&snapshot, &changed, None, &Progress::default())?
            .is_empty()
    );
    Ok(())
}

#[test]
fn both_text_encodings_keep_separate_widths_and_histories() -> Result<()> {
    let mut bytes = "汉".as_bytes().to_vec();
    bytes.extend(("汉".encode_utf16().next().unwrap()).to_le_bytes());
    let image = Snapshot::new(5, bytes)?;
    let query = exact(Kind::Utf16, "汉");
    let opts = SearchOptions {
        both_strings: true,
        ..Default::default()
    };
    let search = Search::first_with_options(
        &image,
        &query,
        &RangeSpec::default(),
        &opts,
        &Progress::default(),
    )?;
    assert_eq!(search.family(), SearchFamily::TextEncodings);
    assert_eq!(search.len(), 2);
    assert_eq!(search.hit(0).unwrap().ty.kind(), Kind::Utf8);
    assert_eq!(search.hit(1).unwrap().ty.kind(), Kind::Utf16);
    assert_eq!(search.address(1), Some(8));
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("text.cescan");
    search.save(&path, false)?;
    let resumed = Search::load(&path)?;
    assert_eq!(
        resumed
            .next(&image, &query, None, &Progress::default())?
            .len(),
        2
    );
    let mut raw = fs::read(&path)?;
    raw[10] = 2;
    let end = raw.len() - 4;
    let crc = crc32fast::hash(&raw[..end]);
    raw[end..].copy_from_slice(&crc.to_le_bytes());
    fs::write(path.clone(), raw)?;
    assert!(Search::load(&path).is_err());
    Ok(())
}

#[test]
fn grouped_ranges_alignment_and_watch_extraction_survive_storage() -> Result<()> {
    let mut bytes = vec![0; 40];
    bytes[5..13].copy_from_slice(&[0xff, 0xff, 0x80, 0x41, 0, 0, 0xC0, 0x3F]);
    bytes[17..25].copy_from_slice(&[0xfe, 0xff, 0x89, 0x41, 0, 0, 0xC0, 0x3F]);
    let image = Snapshot::new(7, bytes)?;
    let query = exact(Kind::Group, "BA:4 2pr:-1--3 b:'8? 41' fr:1.3-1.7");
    let range = RangeSpec {
        alignment: Alignment::Multiple(6),
        ..Default::default()
    };
    let scan = Search::first(&image, &query, &range, &Progress::default())?;
    assert_eq!(scan.len(), 2);
    assert_eq!(scan.address(0), Some(12));
    assert_eq!(scan.address(1), Some(24));
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("plan.cescan");
    scan.save(&path, false)?;
    let loaded = Search::load(&path)?;
    let additions = loaded.watch_hits(&ResultRows::all(2))?;
    assert_eq!(additions.len(), 2);
    assert_eq!(additions[0].ty.kind(), Kind::I16);
    assert_eq!(additions[1].address, 24);
    let refreshed = loaded.next(
        &image,
        &Query {
            kind: Kind::Group,
            mode: Mode::Refresh,
            ..Default::default()
        },
        None,
        &Progress::default(),
    )?;
    assert_eq!(refreshed.watch_hits(&ResultRows::all(2))?, additions);
    Ok(())
}

#[test]
fn unordered_groups_require_distinct_positions_and_an_origin() -> Result<()> {
    let data = [7, 0, 0, 0x34, 0x12, 0];
    let group = Pattern::parse(Kind::Group, "BS:6 OOO:U 2p:4660 1:7", true)?;
    assert!(group.matches(&data));
    assert_eq!(
        group.selected_fields(&data),
        Some(vec![(3, ValueType::new(Kind::U16, 0)?)])
    );
    assert!(!Pattern::parse(Kind::Group, "BS:6 OOO:A 2:4660 1:7", true)?.matches(&data));
    assert!(
        Pattern::parse(Kind::Group, "BS:6 OOO:A 2:4660 1:7", true)?
            .matches(&[7, 0, 0x34, 0x12, 0, 0])
    );
    assert!(!group.matches(&[0, 7, 0, 0x34, 0x12, 0]));
    assert!(!Pattern::parse(Kind::Group, "BS:6 OOO:U 1:7 1:7", true)?.matches(&data));
    assert!(Pattern::parse(Kind::Group, "BS:6 OOO:U 1:7 1:7", true)?.matches(&[7, 7, 0, 0, 0, 0]));
    for bad in [
        "BA:0 4:0",
        "BS:3 4:123",
        "OOO:A w:1 4:9",
        "OOO:U 4:*",
        "BS:4097 OOO:U 1:2",
        "BA:4 BA:8 1:1",
        "1r:3",
        "2r:-",
        "1rr:1-2",
        "汉:8",
        "OOO:W 1:1",
    ] {
        assert!(Pattern::parse(Kind::Group, bad, true).is_err(), "{bad}");
    }
    assert!(
        Pattern::parse(Kind::Bytes, "0xDE, ad ?? xF 9X", true)?
            .matches(&[0xde, 0xad, 0, 0x1f, 0x98])
    );
    Ok(())
}
