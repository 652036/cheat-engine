//! Golden bytes from a standalone x86-64 Free Pascal 3.2.2 fixture writer in
//! Delphi mode, using original record definitions. No executable CE code or
//! private scan data is needed. See rust/docs/IMPORTS.md for the byte layout.
use ce_core::{
    AddressBase, Error, Kind, Mode, PointerSet, Progress, Query, Result, Search, Snapshot,
    imports::{
        LegacyFile, ModuleBase, PointerHeader, PointerImport, PointerSettings, SavedScanFormat,
        ScanImport, ScanSettings, import_pointers, import_scan,
    },
};
use std::{fs, path::Path};

const V1: &str = "ce01010000000a00000073616d706c652e62696e10100000000000000300000000";
const PLAIN: &str = concat!(
    "00000000f0ffffffffffffff020000000800000004000000ffffffff",
    "ffffffff081000000000000001000000fcffffff04000000ffffffff"
);
const V2: &str = concat!(
    "ce02010000000a00000073616d706c652e62696e101000000000000003000000",
    "0101012002090108000000010010000000000000"
);
const COMPRESSED: &str = "f0ffffff0a0000";
const NORMAL: &str = "064e4f524d414c00100000000000000810000000000000";
const VALUES: &str = "1010000044100000";
const REGION: &str = concat!(
    "06524547494f4e",
    "0010000000000000060000000000000000000000000000000dd0000000000000",
    "0810000000000000080000000000000001000000000000000df0000000000000"
);
const REGIONS_DATA: &str = "1010000000004410000000000000";

fn hex(text: &str) -> Vec<u8> {
    assert!(text.len().is_multiple_of(2));
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

fn image() -> Snapshot {
    let mut data = hex("101000000000000044100000000000000000000038100000");
    data.resize(96, 0);
    Snapshot::new(0x1000, data).unwrap()
}

fn file(dir: &Path, name: &str, data: &[u8]) -> Result<LegacyFile> {
    let path = dir.join(name);
    fs::write(&path, data)?;
    LegacyFile::select(path)
}

fn settings() -> PointerSettings {
    PointerSettings {
        target: 0x1040,
        pointer_width: 8,
        use_saved_bases: true,
        module_bases: vec![],
    }
}

fn pointers(
    snapshot: &Snapshot,
    main: &[u8],
    rows: &[u8],
    settings: &PointerSettings,
) -> Result<PointerImport> {
    let dir = tempfile::tempdir()?;
    let header = file(dir.path(), "test.PTR", main)?;
    let part = file(dir.path(), "test.PTR.results.0", rows)?;
    import_pointers(snapshot, &header, &[part], settings, &Progress::default())
}

fn scan_settings() -> ScanSettings {
    ScanSettings {
        address_width: 8,
        kind: Kind::U32,
        region_alignment: None,
    }
}

fn scan(
    snapshot: &Snapshot,
    main: &[u8],
    values: &[u8],
    options: ScanSettings,
) -> Result<ScanImport> {
    let dir = tempfile::tempdir()?;
    let addresses = file(dir.path(), "ADDRESSES.save", main)?;
    let memory = file(dir.path(), "MEMORY.save", values)?;
    import_scan(snapshot, &addresses, &memory, options, &Progress::default())
}

#[test]
fn free_pascal_pointer_golden_decodes_and_rechecks_saved_paths() -> Result<()> {
    let snapshot = image();
    let plain = pointers(&snapshot, &hex(V1), &hex(PLAIN), &settings())?;
    assert_eq!(plain.total, 2);
    assert_eq!(plain.header.version, 1);
    assert_eq!(plain.header.modules[0].name, "sample.bin");
    assert_eq!(plain.header.entry_size, 28);
    let paths = &plain.set.results.paths;
    assert_eq!(paths.len(), 2);
    assert_eq!(paths[0].base, AddressBase::Absolute(0x1000));
    assert_eq!(paths[0].offsets, [4, 8]);
    assert_eq!(paths[1].base, AddressBase::Absolute(0x1008));
    assert_eq!(paths[1].offsets, [-4]);
    let compact = pointers(&snapshot, &hex(V2), &hex(COMPRESSED), &settings())?;
    assert_eq!(compact.header.version, 2);
    assert_eq!(compact.header.base_range_start, Some(0x1000));
    assert_eq!(compact.header.entry_size, 7);
    assert_eq!(compact.set.results.paths, paths[..1]);
    let dir = tempfile::tempdir()?;
    let saved = dir.path().join("import.ceptr");
    plain.set.save(&saved, false)?;
    let mut changed = snapshot.bytes().to_vec();
    changed[8] = 0;
    let rechecked = PointerSet::load(&saved)?.recheck(
        &Snapshot::new(0x1000, changed)?,
        0x1040,
        false,
        &Progress::default(),
    )?;
    assert_eq!(rechecked.results.paths, paths[..1]);
    Ok(())
}

#[test]
fn free_pascal_normal_roundtrips_and_refines_with_real_history() -> Result<()> {
    let snapshot = image();
    let normal = scan(&snapshot, &hex(NORMAL), &hex(VALUES), scan_settings())?;
    assert_eq!(normal.format, SavedScanFormat::Normal);
    assert_eq!(normal.verified_bytes, 8);
    assert_eq!(normal.search.len(), 2);
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("saved.cescan");
    normal.search.save(&path, false)?;
    let loaded = Search::load(&path)?;
    assert_eq!(loaded.image().bytes(), snapshot.bytes());
    let mut next = snapshot.bytes().to_vec();
    next[8] += 1;
    next[16] = 0x55; // never a candidate, even though the snapshot changed
    let result = loaded.next(
        &Snapshot::new(0x1000, next)?,
        &Query {
            mode: Mode::Increased,
            ..Query::default()
        },
        None,
        &Progress::default(),
    )?;
    assert_eq!(result.len(), 1);
    assert_eq!(result.address(0), Some(0x1008));
    Ok(())
}

#[test]
fn free_pascal_region_keeps_each_record_separate_and_requires_real_bytes() -> Result<()> {
    let settings = ScanSettings {
        region_alignment: Some(1),
        ..scan_settings()
    };
    let mut addr = hex(REGION);
    let data = hex(REGIONS_DATA);
    let image = image();
    let result = scan(&image, &addr, &data, settings)?;
    assert_eq!(result.format, SavedScanFormat::Region);
    assert_eq!(result.regions, 2);
    assert_eq!(result.verified_bytes, 14);
    let hits = (0..result.search.len())
        .map(|row| result.search.address(row).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        hits,
        [
            0x1000, 0x1001, 0x1002, 0x1008, 0x1009, 0x100a, 0x100b, 0x100c
        ]
    );
    let mut dense = image.bytes().to_vec();
    dense[6..14].copy_from_slice(&data[6..]);
    addr[39] = 6;
    let result = scan(&Snapshot::new(0x1000, dense)?, &addr, &data, settings)?;
    assert_eq!(result.search.len(), 8);
    assert_eq!(result.search.address(3), Some(0x1006)); // no match straddles the boundary
    assert_eq!(result.search.address(2), Some(0x1002));
    Ok(())
}

#[test]
fn module_names_are_never_paths_and_indices_disambiguate_repeated_names() -> Result<()> {
    let mut main = hex(V1);
    main[2] = 2;
    main[10..20].copy_from_slice(b"../bad.exe");
    let mut duplicate = main[6..28].to_vec();
    duplicate[14..22].fill(0);
    main.splice(28..28, duplicate);
    let mut rows = hex(PLAIN)[..28].to_vec();
    rows[0] = 1;
    let mut opts = settings();
    assert!(pointers(&image(), &main, &rows, &opts).is_err()); // no zero-base inference
    opts.use_saved_bases = false;
    opts.module_bases = vec!["1=1010".parse()?];
    let result = pointers(&image(), &main, &rows, &opts)?;
    assert_eq!(result.set.results.paths.len(), 1);
    assert_eq!(result.header.modules[0].name, result.header.modules[1].name);
    opts.module_bases.push(ModuleBase {
        index: 1,
        base: 0x1010,
    });
    assert!(pointers(&image(), &main, &rows, &opts).is_err());
    opts.module_bases = vec!["2=1010".parse()?];
    assert!(pointers(&image(), &main, &rows, &opts).is_err());
    opts.module_bases = vec!["1=0".parse()?];
    assert!(pointers(&image(), &main, &rows, &opts).is_err()); // 0 - 16 cannot wrap
    rows[4..12].copy_from_slice(&0x1000_u64.to_le_bytes());
    assert_eq!(
        pointers(&image(), &main, &rows, &opts)?
            .set
            .results
            .paths
            .len(),
        1
    );
    Ok(())
}

#[test]
fn zero_width_fixed_suffix_and_64_bit_absolute_fields_resolve() -> Result<()> {
    // Two fixed offsets, level count width zero, no stored offsets.
    let main = hex("ce010000000002000000010001400009020800000004000000");
    let row = hex("0010000000000000ff");
    let result = pointers(&image(), &main, &row, &settings())?;
    assert_eq!(result.set.results.paths[0].offsets, [4, 8]);
    let mut truncated = row.clone();
    truncated.pop();
    assert!(pointers(&image(), &main, &truncated, &settings()).is_err());
    // A zero in a serialized pointer is a legitimate address. This also
    // exercises a compressed absolute 32-bit root with bit 31 set.
    let config = hex("ce0200000000010000000100012001090000");
    let row = hex("000000800300");
    let mut bytes = vec![0; 16];
    bytes[..4].copy_from_slice(&0x8000_0008_u32.to_le_bytes());
    let image = Snapshot::new(0x8000_0000, bytes)?;
    let options = PointerSettings {
        target: 0x8000_0008,
        pointer_width: 4,
        ..settings()
    };
    assert_eq!(
        pointers(&image, &config, &row, &options)?
            .set
            .results
            .paths
            .len(),
        1
    );
    Ok(())
}

#[test]
fn pointer_records_cannot_forge_a_cycle_or_an_invalid_root() -> Result<()> {
    let main = hex("ce0200000000010000000000");
    let mut row = hex("ffffffff00000000000000000100000000000000");
    let opts = PointerSettings {
        target: 8,
        pointer_width: 4,
        ..settings()
    };
    let blank = Snapshot::new(0, vec![0; 16])?;
    let result = pointers(&blank, &main, &row, &opts)?;
    assert_eq!(result.total, 1);
    assert!(result.set.results.paths.is_empty());
    row[16] = 8;
    assert_eq!(
        pointers(&blank, &main, &row, &opts)?
            .set
            .results
            .paths
            .len(),
        1
    );
    row[4] = 8; // self-reference
    assert!(
        pointers(&blank, &main, &row, &opts)?
            .set
            .results
            .paths
            .is_empty()
    );
    row[4] = 15; // final byte cannot hold a pointer
    assert!(
        pointers(&blank, &main, &row, &opts)?
            .set
            .results
            .paths
            .is_empty()
    );
    row[4] = 0;
    let target_zero = PointerSettings { target: 0, ..opts };
    row[4] = 4;
    row[16] = 0;
    assert_eq!(
        pointers(&blank, &main, &row, &target_zero)?
            .set
            .results
            .paths
            .len(),
        1
    );
    for (position, byte) in [(0, 0xfe), (12, 0), (12, 2), (10, 1)] {
        let mut invalid = row.clone();
        invalid[position] = byte;
        assert!(pointers(&blank, &main, &invalid, &target_zero).is_err());
    }
    Ok(())
}

#[test]
fn strict_versions_lengths_flags_bits_and_resource_limits() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let check = |data: &[u8]| -> Result<PointerHeader> {
        PointerHeader::load(&file(dir.path(), "bad.ptr", data)?)
    };
    for valid in [hex(V1), hex(V2)] {
        for end in 0..valid.len() {
            assert!(check(&valid[..end]).is_err(), "prefix {end}");
        }
        let mut extra = valid;
        extra.push(0);
        assert!(check(&extra).is_err());
    }
    for (index, byte) in [
        (0, 0),
        (1, 0),
        (1, 3),
        (5, 0xff),
        (8, 1),
        (11, 0),
        (28, 0),
        (28, 17),
        (32, 2),
        (33, 2),
        (34, 0),
        (34, 33),
        (35, 0),
        (35, 31),
        (36, 0),
        (36, 255),
        (37, 31),
        (38, 4),
        (43, 2),
    ] {
        let mut bad = hex(V2);
        bad[index] = byte;
        assert!(check(&bad).is_err(), "header field {index} = {byte}");
    }
    let mut invalid_id = hex(V2);
    invalid_id[34] = 2;
    let mut row = hex(COMPRESSED);
    row[4] = 0b110;
    assert!(pointers(&image(), &invalid_id, &row, &settings()).is_err());
    row[4] = 0b111;
    assert!(pointers(&image(), &hex(V2), &row, &settings()).is_err()); // 3 stored + 1 fixed > 3
    for end in 1..row.len() {
        assert!(pointers(&image(), &hex(V2), &row[..end], &settings()).is_err());
    }
    let huge = dir.path().join("huge.ptr");
    fs::File::create(&huge)?.set_len(2 * 1024 * 1024 + 1)?;
    assert!(PointerHeader::load(&LegacyFile::select(&huge)?).is_err());
    let part = dir.path().join("bad.ptr.results.0");
    let main = file(dir.path(), "bad.ptr", &hex(V2))?;
    fs::File::create(&part)?.set_len(7 * 1_000_001)?;
    assert!(
        import_pointers(
            &image(),
            &main,
            &[LegacyFile::select(part)?],
            &settings(),
            &Progress::default()
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn only_selected_siblings_are_read_in_canonical_numeric_order() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let other = tempfile::tempdir()?;
    let main = file(dir.path(), "a.PTR", &hex(V1))?;
    let rows = hex(PLAIN);
    let first = file(dir.path(), "a.PTR.results.10", &rows[..28])?;
    let second = file(dir.path(), "a.PTR.results.A", &rows[28..])?;
    let child = file(dir.path(), "a.PTR.results.child4", &rows[..28])?;
    let alias = file(dir.path(), "a.PTR.results.0a", &rows[28..])?;
    let unselected = file(dir.path(), "a.PTR.results.99", &[0])?;
    let foreign = file(other.path(), "a.PTR.results.42", &rows)?;
    let wrong_name = file(dir.path(), "other.PTR.results.42", &rows)?;
    let empty = file(dir.path(), "a.PTR.results.2", &[])?;
    let with = |parts: &[LegacyFile]| {
        import_pointers(&image(), &main, parts, &settings(), &Progress::default())
    };
    let output = with(&[first.clone(), second.clone(), child, empty])?;
    assert_eq!(output.total, 3);
    assert_eq!(output.set.results.paths[0].offsets, [4, 8]);
    assert_eq!(output.set.results.paths[1].offsets, [-4]);
    assert_eq!(output.set.results.paths[2].offsets, [4, 8]);
    for bad in [
        vec![],
        vec![unselected],
        vec![foreign],
        vec![wrong_name],
        vec![second, alias],
        vec![first.clone(), first.clone()],
        vec![first; 129],
    ] {
        assert!(with(&bad).is_err());
    }
    Ok(())
}

#[test]
fn wrong_history_truncation_or_ambiguous_scan_layout_fails_atomically() -> Result<()> {
    let norm = hex(NORMAL);
    let memory = hex(VALUES);
    let original = image();
    let settings = scan_settings();
    let rejects = |addresses: &[u8], values: &[u8], opts| {
        assert!(scan(&original, addresses, values, opts).is_err())
    };
    for n in 0..norm.len() {
        rejects(&norm[..n], &memory, settings);
    }
    for n in 0..memory.len() {
        rejects(&norm, &memory[..n], settings);
    }
    for (byte, value) in [(0, 0), (1, 0), (7, 0x5f), (15, 0), (16, 0xff)] {
        let mut bad = norm.clone();
        bad[byte] = value;
        rejects(&bad, &memory, settings);
    }
    let mut bad = memory.clone();
    bad[7] = 1;
    rejects(&norm, &bad, settings);
    for width in [0, 4, 5, 16] {
        rejects(
            &norm,
            &memory,
            ScanSettings {
                address_width: width,
                ..settings
            },
        );
    }
    for kind in [
        Kind::Bytes,
        Kind::Group,
        Kind::Utf8,
        Kind::Bits,
        Kind::U64,
        Kind::UnboundCustom,
    ] {
        rejects(&norm, &memory, ScanSettings { kind, ..settings });
    }
    rejects(
        &norm,
        &memory,
        ScanSettings {
            region_alignment: Some(1),
            ..settings
        },
    );
    let region = hex(REGION);
    let bytes = hex(REGIONS_DATA);
    rejects(&region, &bytes, settings);
    let align = ScanSettings {
        region_alignment: Some(1),
        ..settings
    };
    rejects(
        &region,
        &bytes,
        ScanSettings {
            address_width: 4,
            ..align
        },
    );
    rejects(
        &region,
        &bytes,
        ScanSettings {
            region_alignment: Some(0),
            ..settings
        },
    );
    for (byte, value) in [(15, 0), (22, 255), (23, 2), (39, 5), (39, 95)] {
        let mut invalid = region.clone();
        invalid[byte] = value;
        rejects(&invalid, &bytes, align);
    }
    rejects(&region[..region.len() - 1], &bytes, align);
    rejects(&region, &bytes[..bytes.len() - 1], align);
    rejects(&region, &[bytes.as_slice(), &[0]].concat(), align);
    let mut wrong = bytes.clone();
    wrong[5] = 1;
    rejects(&region, &wrong, align);
    Ok(())
}

#[test]
fn normal_supports_32_bit_zero_addresses_empty_lists_and_declared_formats() -> Result<()> {
    let snapshot = Snapshot::new(0, vec![0, 0, 0x42, 1])?;
    let addresses = hex("064e4f524d414c0000000002000000");
    let opts = ScanSettings {
        address_width: 4,
        kind: "u16be".parse()?,
        region_alignment: None,
    };
    let result = scan(&snapshot, &addresses, snapshot.bytes(), opts)?;
    assert_eq!(result.search.address(0), Some(0));
    assert_eq!(result.search.address(1), Some(2));
    assert_eq!(
        result
            .search
            .single_type()
            .unwrap()
            .format(&snapshot.bytes()[2..], false)?,
        "16897"
    );
    assert!(
        scan(&snapshot, &addresses[..7], &[], opts)?
            .search
            .is_empty()
    );
    Ok(())
}

#[test]
fn cancellation_empty_inputs_and_source_changes_are_guarded() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let main = file(dir.path(), "selected.PTR", &hex(V2))?;
    let part = file(dir.path(), "selected.PTR.results.1", &hex(COMPRESSED))?;
    let addresses = file(dir.path(), "ADDRESSES.first", &hex(NORMAL))?;
    let values = file(dir.path(), "MEMORY.first", &hex(VALUES))?;
    let wrong = file(dir.path(), "MEMORY.other", &hex(VALUES))?;
    let cancel = Progress::default();
    cancel.cancel();
    assert!(matches!(
        import_pointers(&image(), &main, &[part], &settings(), &cancel),
        Err(Error::Cancelled)
    ));
    assert!(matches!(
        import_scan(&image(), &addresses, &values, scan_settings(), &cancel),
        Err(Error::Cancelled)
    ));
    assert!(
        import_scan(
            &image(),
            &addresses,
            &wrong,
            scan_settings(),
            &Progress::default()
        )
        .is_err()
    );
    assert!(LegacyFile::select(dir.path()).is_err());
    #[cfg(unix)]
    {
        let alias = dir.path().join("linked");
        std::os::unix::fs::symlink(main.path(), &alias)?;
        assert!(LegacyFile::select(&alias).is_err());
        let replacement = dir.path().join("replacement");
        fs::write(&replacement, hex(V2))?;
        fs::rename(replacement, main.path())?;
        assert!(main.verify().is_err());
        fs::write(values.path(), [0; 8])?;
        assert!(values.verify().is_err());
    }
    #[cfg(windows)]
    {
        assert!(fs::rename(main.path(), dir.path().join("other")).is_err());
        assert!(fs::write(values.path(), [0; 8]).is_err());
    }
    Ok(())
}

#[test]
fn confirmed_result_and_reconstructed_candidate_limits_are_not_silent_truncation() -> Result<()> {
    let rows = hex(COMPRESSED).repeat(100_001);
    let error = pointers(&image(), &hex(V2), &rows, &settings()).unwrap_err();
    assert!(error.to_string().contains("100000"));
    let mut header = hex(REGION)[..39].to_vec();
    header[15..23].copy_from_slice(&1_000_001_u64.to_le_bytes());
    let snapshot = Snapshot::new(0x1000, vec![0; 1_000_001])?;
    let options = ScanSettings {
        kind: Kind::U8,
        address_width: 8,
        region_alignment: Some(1),
    };
    let error = scan(&snapshot, &header, snapshot.bytes(), options).unwrap_err();
    assert!(error.to_string().contains("100 万"));
    // A larger alignment reduces the number of candidates, not the amount
    // of historical data that must agree with the selected snapshot.
    let result = scan(
        &snapshot,
        &header,
        snapshot.bytes(),
        ScanSettings {
            region_alignment: Some(4096),
            ..options
        },
    )?;
    assert_eq!(result.verified_bytes, 1_000_001);
    assert_eq!(result.search.len(), 245);
    Ok(())
}

#[test]
fn final_address_can_be_u64_max_but_a_region_cannot_wrap() -> Result<()> {
    let mut header = hex(REGION)[..39].to_vec();
    header[7..15].copy_from_slice(&u64::MAX.to_le_bytes());
    header[15..23].copy_from_slice(&1_u64.to_le_bytes());
    let image = Snapshot::new(u64::MAX, vec![0])?;
    let options = ScanSettings {
        kind: Kind::U8,
        address_width: 8,
        region_alignment: Some(1),
    };
    let result = scan(&image, &header, &[0], options)?;
    assert_eq!(result.search.address(0), Some(u64::MAX));
    header[15] = 2;
    assert!(scan(&image, &header, &[0, 0], options).is_err());
    Ok(())
}
