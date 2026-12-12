use std::time::{Duration, Instant};

use ce_core::{
    Address, AddressBase, Alignment, Error, FloatMode, Kind, MAX_VALUE_WIDTH, Mode, ModuleMap,
    PointerOptions, Progress, Query, RangeSpec, Scan, Snapshot, recheck_pointers, scan_pointers,
};

fn query(kind: Kind, mode: Mode, value: &str) -> Query {
    Query {
        kind,
        mode,
        value: value.to_owned(),
        ..Query::default()
    }
}

fn first(image: &Snapshot, query: &Query, range: &RangeSpec) -> Scan {
    let progress = Progress::default();
    let result = Scan::first(image, query, range, &progress).unwrap();
    assert_eq!(progress.fraction(), 1.0);
    result
}

fn next(scan: &Scan, image: &Snapshot, query: &Query, baseline: Option<&Snapshot>) -> Scan {
    let progress = Progress::default();
    let result = scan.next(image, query, baseline, &progress).unwrap();
    assert_eq!(progress.fraction(), 1.0);
    result
}

fn addresses(scan: &Scan) -> Vec<u64> {
    assert!(scan.address(scan.len()).is_none());
    (0..scan.len())
        .map(|index| scan.address(index).unwrap())
        .collect()
}

#[test]
fn high_base_bounds_and_absolute_alignment() {
    let base = u64::MAX - 14;
    let image = Snapshot::new(base, vec![7; 15]).unwrap();
    let q = query(Kind::U8, Mode::Exact, "7");
    let range = |alignment| RangeSpec {
        alignment,
        ..RangeSpec::default()
    };
    assert_eq!(
        addresses(&first(&image, &q, &range(Alignment::Multiple(4)))),
        vec![base + 3, base + 7, base + 11]
    );
    assert_eq!(
        addresses(&first(&image, &q, &range(Alignment::Suffix("f".into())))),
        vec![u64::MAX]
    );
    assert_eq!(
        addresses(&first(
            &image,
            &q,
            &range(Alignment::Suffix("0XFFFFFFFFFFFFFFFE".into()))
        )),
        vec![u64::MAX - 1]
    );
    assert!(first(&image, &q, &range(Alignment::Suffix("0f".into()))).is_empty());
    assert!(
        first(
            &image,
            &q,
            &RangeSpec {
                end: Some(base - 1),
                ..RangeSpec::default()
            }
        )
        .is_empty()
    );
    let word = query(Kind::U16, Mode::Exact, "1799");
    assert_eq!(
        addresses(&first(
            &image,
            &word,
            &RangeSpec {
                start: Some(u64::MAX - 2),
                end: Some(u64::MAX - 1),
                alignment: Alignment::Any,
            }
        )),
        vec![u64::MAX - 2]
    );
    assert!(
        Scan::first(
            &image,
            &q,
            &range(Alignment::Multiple(0)),
            &Progress::default()
        )
        .is_err()
    );
    assert!(
        Scan::first(
            &image,
            &q,
            &range(Alignment::Suffix("12xy".into())),
            &Progress::default()
        )
        .is_err()
    );
}

#[test]
fn scans_exact_previous_first_and_saved_i64_and_u64() {
    let base = 0x8000_0000_1234_5679;
    let align = RangeSpec {
        alignment: Alignment::Suffix("9".into()),
        ..RangeSpec::default()
    };
    let high = (1u64 << 63) + 123;
    let make_image = |a: u64, b: u64, c: u64| {
        let mut bytes = vec![0; 48];
        for (offset, value) in [(0, a), (16, b), (32, c)] {
            bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
        }
        Snapshot::new(base, bytes).unwrap()
    };
    let initial = make_image(high, high + 1, u64::MAX);
    let damaged = make_image(high - 1, high + 1, 0);
    let recovered = make_image(high, high + 2, u64::MAX);
    let saved = make_image(high, 0, u64::MAX);

    let exact = first(
        &initial,
        &query(Kind::U64, Mode::Exact, &(high + 1).to_string()),
        &align,
    );
    assert_eq!(addresses(&exact), vec![base + 16]);
    let mut hex = query(Kind::U64, Mode::Exact, "FFFFFFFFFFFFFFFF");
    hex.hex = true;
    assert_eq!(addresses(&first(&initial, &hex, &align)), vec![base + 32]);
    let unknown = first(&initial, &query(Kind::U64, Mode::Unknown, ""), &align);
    assert_eq!(addresses(&unknown), vec![base, base + 16, base + 32]);
    let decreased = next(
        &unknown,
        &damaged,
        &query(Kind::U64, Mode::Decreased, ""),
        None,
    );
    assert_eq!(addresses(&decreased), vec![base, base + 32]);
    assert_eq!(decreased.image().bytes(), damaged.bytes());
    assert_eq!(decreased.previous_image().bytes(), initial.bytes());
    let delta = next(
        &decreased,
        &recovered,
        &query(Kind::U64, Mode::IncreasedBy, &u64::MAX.to_string()),
        None,
    );
    assert_eq!(addresses(&delta), vec![base + 32]);
    assert_eq!(delta.first_image().bytes(), initial.bytes());
    assert_eq!(delta.previous_image().bytes(), damaged.bytes());
    assert_eq!(delta.round(), 3);
    for baseline in [decreased.first_image(), &saved] {
        let unchanged = next(
            &decreased,
            &recovered,
            &query(Kind::U64, Mode::Unchanged, ""),
            Some(baseline),
        );
        assert_eq!(addresses(&unchanged), vec![base, base + 32]);
        assert_eq!(unchanged.previous_image().bytes(), baseline.bytes());
    }
    let refresh = next(
        &unknown,
        &damaged,
        &query(Kind::U64, Mode::Refresh, ""),
        Some(&saved),
    );
    assert_eq!(addresses(&refresh), addresses(&unknown));
    assert_eq!(refresh.image().bytes(), damaged.bytes());
    assert_eq!(unknown.image().bytes(), initial.bytes());
    assert_eq!(unknown.round(), 1);
    let layout_mismatch = Snapshot::new(base + 1, vec![0; 48]).unwrap();
    assert!(
        unknown
            .next(&damaged, &hex, Some(&layout_mismatch), &Progress::default())
            .is_err()
    );

    let left = Snapshot::new(0, i64::MIN.to_le_bytes().into()).unwrap();
    let right = Snapshot::new(0, i64::MAX.to_le_bytes().into()).unwrap();
    let scan = first(
        &left,
        &query(Kind::I64, Mode::Unknown, ""),
        &RangeSpec::default(),
    );
    assert_eq!(
        addresses(&next(
            &scan,
            &right,
            &query(Kind::I64, Mode::IncreasedBy, &u64::MAX.to_string()),
            None
        )),
        vec![0]
    );
}

#[test]
fn narrow_signed_values_and_percentage_ranges() {
    let image = Snapshot::new(3, vec![128, 255, 0, 127]).unwrap();
    let range = RangeSpec::default();
    let mut between = query(Kind::I8, Mode::Between, "-128");
    between.value2 = "-1".into();
    assert_eq!(addresses(&first(&image, &between, &range)), vec![3, 4]);
    assert_eq!(
        addresses(&first(&image, &query(Kind::I8, Mode::Less, "0"), &range)),
        vec![3, 4]
    );
    assert_eq!(
        addresses(&first(&image, &query(Kind::I8, Mode::Greater, "0"), &range)),
        vec![6]
    );
    let changed = Snapshot::new(3, vec![127, 254, 0, 254]).unwrap();
    let scan = first(&image, &query(Kind::I8, Mode::Unknown, ""), &range);
    assert_eq!(
        addresses(&next(
            &scan,
            &changed,
            &query(Kind::I8, Mode::IncreasedBy, "255"),
            None
        )),
        vec![3]
    );
    let mut pct = query(Kind::I8, Mode::DecreasedBy, "100");
    pct.percentage = true;
    assert_eq!(addresses(&next(&scan, &changed, &pct, None)), vec![4]);
    let mut pct = query(Kind::I8, Mode::Between, "-3%");
    pct.value2 = "-1%".into();
    pct.percentage = true;
    assert_eq!(addresses(&next(&scan, &changed, &pct, None)), vec![5, 6]);
}

#[test]
fn float_precision_uses_input_digits_and_ce_ranges() {
    let values = [9.0f64, 9.5, 10.0, 10.49, 10.5, 10.999, 11.0, f64::NAN];
    let image = Snapshot::new(0, values.iter().flat_map(|v| v.to_le_bytes()).collect()).unwrap();
    let range = RangeSpec {
        alignment: Alignment::Multiple(8),
        ..RangeSpec::default()
    };
    let mut q = query(Kind::F64, Mode::Exact, "10");
    assert_eq!(addresses(&first(&image, &q, &range)), vec![16]);
    q.float_mode = FloatMode::Rounded;
    assert_eq!(addresses(&first(&image, &q, &range)), vec![8, 16, 24, 32]);
    q.float_mode = FloatMode::Extreme;
    assert_eq!(
        addresses(&first(&image, &q, &range)),
        vec![8, 16, 24, 32, 40]
    );
    q.float_mode = FloatMode::Truncated;
    assert_eq!(addresses(&first(&image, &q, &range)), vec![16, 24, 32, 40]);
    q.value = "10.5".into();
    assert_eq!(addresses(&first(&image, &q, &range)), vec![32]);

    let numbers = [0.31f32, 0.312, 0.3199, 0.32];
    let image = Snapshot::new(0, numbers.iter().flat_map(|v| v.to_le_bytes()).collect()).unwrap();
    let range = RangeSpec {
        alignment: Alignment::Multiple(4),
        ..RangeSpec::default()
    };
    let mut q = query(Kind::F32, Mode::Exact, "0.31");
    q.float_mode = FloatMode::Truncated;
    assert_eq!(addresses(&first(&image, &q, &range)), vec![0, 4, 8]);
}

#[test]
fn overlapping_patterns_straddle_tiles_and_stop_at_limits() {
    let base = 0x1003;
    let mut bytes = vec![0; 4 * 65_536 + 3];
    bytes[65_534..65_537].fill(0xAF);
    let last = bytes.len() - 2;
    bytes[last..].copy_from_slice(&[0xAF, 0xBE]);
    let image = Snapshot::new(base, bytes).unwrap();
    let scan = first(
        &image,
        &query(Kind::Bytes, Mode::Exact, "A? ??"),
        &RangeSpec::default(),
    );
    assert_eq!(
        addresses(&scan),
        vec![
            base + 65_534,
            base + 65_535,
            base + 65_536,
            base + last as u64
        ]
    );
    let range = RangeSpec {
        end: Some(base + 65_536),
        ..RangeSpec::default()
    };
    assert_eq!(
        addresses(&first(
            &image,
            &query(Kind::Bytes, Mode::Exact, "AF AF"),
            &range
        )),
        vec![base + 65_534, base + 65_535]
    );
}

#[test]
fn bit_fields_ignore_unrelated_bits_during_refinement() {
    let image = Snapshot::new(0, vec![0b1100_0000, 0b0000_0001]).unwrap();
    let mut exact = query(Kind::Bits, Mode::Exact, "111");
    exact.bit_start = 6;
    let scan = first(&image, &exact, &RangeSpec::default());
    assert_eq!(addresses(&scan), vec![0]);
    let changed_outside = Snapshot::new(0, vec![0b1100_1111, 0b1111_1111]).unwrap();
    let unchanged = next(
        &scan,
        &changed_outside,
        &query(Kind::Bits, Mode::Unchanged, ""),
        None,
    );
    assert_eq!(addresses(&unchanged), vec![0]);
    let changed_inside = Snapshot::new(0, vec![0b1100_1111, 0b1111_1110]).unwrap();
    let changed = next(
        &unchanged,
        &changed_inside,
        &query(Kind::Bits, Mode::Changed, ""),
        None,
    );
    assert_eq!(addresses(&changed), vec![0]);
}

#[test]
fn parallel_dense_sparse_and_empty_tiles_match_independent_byte_filter() {
    let base = 0x5_1111_0003;
    let mut state = 0xC0DEA17u32;
    let mut current = Vec::new();
    let mut later = Vec::new();
    for index in 0..(8 * 65_536 + 117) {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let byte = match index / 65_536 {
            0 => 17,
            1 | 2 => 17 + (state % 2) as u8,
            3 | 4 => ((state >> 8) & 0xFF) as u8,
            5 => 42,
            _ => 17 + (state % 5) as u8,
        };
        current.push(byte);
        later.push(byte.wrapping_add(u8::from(state.is_multiple_of(7))));
    }
    let reference = Snapshot::new(base, current).unwrap();
    let image = Snapshot::new(base, later).unwrap();
    let mut expected = reference
        .bytes()
        .iter()
        .enumerate()
        .filter_map(|(index, &byte)| (byte == 17).then_some(base + index as u64))
        .collect::<Vec<_>>();
    let scan = first(
        &reference,
        &query(Kind::U8, Mode::Exact, "17"),
        &RangeSpec::default(),
    );
    assert_eq!(addresses(&scan), expected);
    expected.retain(|address| image.bytes()[(address - base) as usize] != 17);
    let filtered = next(&scan, &image, &query(Kind::U8, Mode::Changed, ""), None);
    assert_eq!(addresses(&filtered), expected);
}

#[test]
fn cancellation_during_refinement_preserves_prior_scan() {
    let bytes = vec![9; 3 * 1024 * 1024];
    let image = Snapshot::new(0, bytes.clone()).unwrap();
    let baseline = Snapshot::new(0, bytes).unwrap();
    let mut unknown = query(Kind::Bytes, Mode::Unknown, "");
    unknown.value_len = 32 * 1024;
    let scan = first(&baseline, &unknown, &RangeSpec::default());
    let progress = Progress::default();
    std::thread::scope(|scope| {
        let job = scope.spawn(|| {
            scan.next(
                &image,
                &query(Kind::Bytes, Mode::Changed, ""),
                None,
                &progress,
            )
        });
        let started = Instant::now();
        while progress.fraction() == 0.0 && started.elapsed() < Duration::from_secs(5) {
            std::thread::yield_now();
        }
        let fraction = progress.fraction();
        progress.cancel();
        assert!(matches!(job.join().unwrap(), Err(Error::Cancelled)));
        assert!((0.0..1.0).contains(&fraction));
    });
    assert_eq!(scan.round(), 1);
    assert_eq!(scan.len(), baseline.len() - unknown.value_len + 1);
    assert_eq!(scan.address(0), Some(0));
    assert_eq!(scan.address(scan.len() - 1), Some((scan.len() - 1) as u64));
}

fn pointer_path(root: u64, offsets: &[i64]) -> Address {
    Address {
        base: AddressBase::Absolute(root),
        offsets: offsets.to_vec(),
    }
}

#[test]
fn pointer_chains_use_native_order_and_recheck_relocation() {
    let base = 0x4_0000_0000;
    let target = base + 240;
    let mut bytes = vec![0; 256];
    let put = |bytes: &mut [u8], index, value: u64| {
        bytes[index..index + 8].copy_from_slice(&value.to_le_bytes());
    };
    put(&mut bytes, 48, base + 112);
    put(&mut bytes, 80, target - 4);
    put(&mut bytes, 120, target - 12);
    put(&mut bytes, 160, base + 48);
    put(&mut bytes, 240, base + 48); // A cycle through the target is excluded.
    let image = Snapshot::new(base, bytes.clone()).unwrap();
    let progress = Progress::default();
    let options = PointerOptions {
        max_offset: 16,
        ..PointerOptions::default()
    };
    let results = scan_pointers(&image, target, &options, &progress).unwrap();
    assert!(!results.truncated);
    assert_eq!(progress.fraction(), 1.0);
    assert_eq!(
        results.paths,
        vec![
            pointer_path(base + 120, &[12]),
            pointer_path(base + 80, &[4]),
            pointer_path(base + 48, &[8, 12]),
            pointer_path(base + 160, &[0, 8, 12]),
        ]
    );
    for path in &results.paths {
        assert_eq!(
            path.resolve(&image, 8, &ModuleMap::new(), None).unwrap(),
            target
        );
    }
    let capped = scan_pointers(
        &image,
        target,
        &PointerOptions {
            max_results: 1,
            ..options
        },
        &Progress::default(),
    )
    .unwrap();
    assert!(capped.truncated);
    assert_eq!(capped.paths, results.paths[..1]);
    put(&mut bytes, 48, base + 136 - 8);
    put(&mut bytes, 120, 0);
    put(&mut bytes, 136, base + 220 - 12);
    let relocated = Snapshot::new(base, bytes).unwrap();
    let kept = recheck_pointers(
        &relocated,
        base + 220,
        &results.paths,
        8,
        &Progress::default(),
    )
    .unwrap();
    assert_eq!(kept, results.paths[2..]);
}

#[test]
fn pointers_accept_a_32_bit_unaligned_root_and_high_64_bit_target() {
    let base = 0xF000_0001;
    let target = base + 34;
    let mut bytes = vec![0; 40];
    bytes[2..6].copy_from_slice(&((target - 3) as u32).to_le_bytes());
    let image = Snapshot::new(base, bytes).unwrap();
    let options = PointerOptions {
        pointer_width: 4,
        alignment: 1,
        max_offset: 3,
        ..PointerOptions::default()
    };
    let results = scan_pointers(&image, target, &options, &Progress::default()).unwrap();
    assert_eq!(results.paths, vec![pointer_path(base + 2, &[3])]);
    let base = u64::MAX - 31;
    let mut bytes = vec![0; 32];
    bytes[8..16].copy_from_slice(&u64::MAX.to_le_bytes());
    let image = Snapshot::new(base, bytes).unwrap();
    let options = PointerOptions {
        max_offset: 0,
        ..PointerOptions::default()
    };
    let results = scan_pointers(&image, u64::MAX, &options, &Progress::default()).unwrap();
    assert_eq!(results.paths, vec![pointer_path(base + 8, &[0])]);
    let tiny = Snapshot::new(u64::MAX, vec![0]).unwrap();
    assert!(
        scan_pointers(&tiny, u64::MAX, &options, &Progress::default())
            .unwrap()
            .paths
            .is_empty()
    );
    let progress = Progress::default();
    progress.cancel();
    assert!(matches!(
        scan_pointers(&image, u64::MAX, &options, &progress),
        Err(Error::Cancelled)
    ));
}

#[test]
fn scan_files_restore_grid_sparse_dense_empty_and_refine() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("round.cescan");
    let base = u64::MAX - 3 * 65_536 - 12;
    let mut bytes = vec![1; 3 * 65_536 + 13];
    for byte in bytes[..65_536].iter_mut().step_by(2) {
        *byte = 7;
    }
    bytes[65_536 + 77] = 7;
    bytes[3 * 65_536..3 * 65_536 + 5].fill(7);
    let image = Snapshot::new(base, bytes.clone()).unwrap();
    let original = first(
        &image,
        &query(Kind::U8, Mode::Exact, "7"),
        &RangeSpec::default(),
    );
    let unknown = first(
        &image,
        &query(Kind::U8, Mode::Unknown, ""),
        &RangeSpec::default(),
    );
    let empty = first(
        &image,
        &query(Kind::U8, Mode::Exact, "25"),
        &RangeSpec::default(),
    );
    for scan in [&original, &unknown, &empty] {
        scan.save(&path, true).unwrap();
        let loaded = Scan::load(&path).unwrap();
        assert_eq!(addresses(&loaded), addresses(scan));
        assert_eq!(loaded.ty(), scan.ty());
        assert_eq!(loaded.round(), 1);
        assert_eq!(loaded.image().bytes(), image.bytes());
        assert!(std::ptr::eq(
            loaded.image().bytes(),
            loaded.first_image().bytes()
        ));
        assert!(std::ptr::eq(
            loaded.image().bytes(),
            loaded.previous_image().bytes()
        ));
    }

    let saved = Snapshot::new(base, vec![8; image.len()]).unwrap();
    bytes[65_536 + 77] = 6;
    let later = Snapshot::new(base, bytes).unwrap();
    let filtered = next(
        &original,
        &later,
        &query(Kind::U8, Mode::Changed, ""),
        Some(&saved),
    );
    assert!(filtered.save(&path, false).is_err());
    assert!(Scan::load(&path).unwrap().is_empty());
    filtered.save(&path, true).unwrap();
    let restarted = Scan::load(&path).unwrap();
    assert_eq!(addresses(&restarted), addresses(&filtered));
    assert_eq!(restarted.round(), 2);
    assert_eq!(restarted.image().bytes(), later.bytes());
    assert_eq!(restarted.first_image().bytes(), image.bytes());
    assert_eq!(restarted.previous_image().bytes(), saved.bytes());
    let followup = next(
        &restarted,
        &image,
        &query(Kind::U8, Mode::IncreasedBy, "1"),
        None,
    );
    assert_eq!(addresses(&followup), vec![base + 65_536 + 77]);
}

#[test]
fn malformed_scan_files_are_rejected_even_with_a_valid_checksum() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("broken.cescan");
    let mut bytes = vec![0; 257];
    bytes[7] = 1;
    bytes[130] = 1;
    let image = Snapshot::new(0, bytes).unwrap();
    let scan = first(
        &image,
        &query(Kind::U8, Mode::Exact, "1"),
        &RangeSpec::default(),
    );
    scan.save(&path, false).unwrap();
    let valid = std::fs::read(&path).unwrap();
    let verify_bad_header = |offset: usize, data: &[u8]| {
        let mut broken = valid.clone();
        broken[offset..offset + data.len()].copy_from_slice(data);
        let crc_start = broken.len() - 4;
        let crc = crc32fast::hash(&broken[..crc_start]);
        broken[crc_start..].copy_from_slice(&crc.to_le_bytes());
        std::fs::write(&path, broken).unwrap();
        assert!(
            Scan::load(&path).is_err(),
            "unexpectedly loaded a mutation at {offset}"
        );
    };
    verify_bad_header(8, &99u16.to_le_bytes()); // Unsupported version.
    verify_bad_header(10, &[255]); // Unknown type.
    verify_bad_header(11, &[1]); // Nonzero bit position for a byte type.
    verify_bad_header(12, &2u32.to_le_bytes()); // Fixed-width type with extra bytes.
    verify_bad_header(16, &u64::MAX.to_le_bytes()); // Overflowing snapshot range.
    verify_bad_header(24, &u32::MAX.to_le_bytes()); // Huge raw allocation claim.
    verify_bad_header(29, &[3]); // Missing snapshot reference.
    verify_bad_header(32, &0u64.to_le_bytes()); // Invalid round.
    verify_bad_header(44, &0u64.to_le_bytes()); // Zero stride for many addresses.
    verify_bad_header(56, &13u32.to_le_bytes()); // Misrepresented hit count.
    verify_bad_header(60, &u32::MAX.to_le_bytes()); // Huge result allocation claim.
    verify_bad_header(68, &1u32.to_le_bytes()); // A tile outside the address lattice.
    verify_bad_header(79, &7u16.to_le_bytes()); // Duplicate sparse indices.
    let mut corrupted = valid.clone();
    corrupted[89] ^= 0x40; // Raw byte changed without matching checksum.
    std::fs::write(&path, &corrupted).unwrap();
    assert!(Scan::load(&path).is_err());
    for truncated in [&valid[..11], &valid[..valid.len() - 1]] {
        std::fs::write(&path, truncated).unwrap();
        assert!(Scan::load(&path).is_err());
    }
}

#[test]
fn valid_checksum_does_not_hide_corrupted_bitmap_or_tile_payload() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("bitmap.cescan");
    let image = Snapshot::new(0, (0..257).map(|index| u8::from(index % 2 == 0)).collect()).unwrap();
    let result = first(
        &image,
        &query(Kind::U8, Mode::Exact, "1"),
        &RangeSpec::default(),
    );
    result.save(&path, false).unwrap();
    let valid = std::fs::read(&path).unwrap();
    let store_corrupt = |mut bad: Vec<u8>| {
        let crc_at = bad.len() - 4;
        let checksum = crc32fast::hash(&bad[..crc_at]);
        bad[crc_at..].copy_from_slice(&checksum.to_le_bytes());
        std::fs::write(&path, bad).unwrap();
        assert!(Scan::load(&path).is_err());
    };

    const TILE_START: usize = 68;
    const BITMAP_START: usize = TILE_START + 9;
    assert_eq!(valid[TILE_START + 4], 2);
    let mut bad = valid.clone();
    bad[BITMAP_START] ^= 0b0000_0010; // A valid slot that changes only the popcount.
    store_corrupt(bad);
    let mut bad = valid.clone();
    bad[BITMAP_START + 32] ^= 0b0000_0011; // Keep popcount but move last hit past the end.
    store_corrupt(bad);
    let mut bad = valid.clone();
    bad[TILE_START + 4] = 3; // Unknown storage representation.
    store_corrupt(bad);
    let mut bad = valid;
    let payload_len = u32::from_le_bytes(bad[64..68].try_into().unwrap());
    bad[64..68].copy_from_slice(&(payload_len + 1).to_le_bytes());
    bad.insert(TILE_START + payload_len as usize, 0); // Extra data within the declared tile block.
    store_corrupt(bad);
}

#[test]
fn session_load_enforces_value_width_limit_even_without_candidates() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("wide.cescan");
    let image = Snapshot::new(0, vec![1]).unwrap();
    let mut unknown = query(Kind::Bytes, Mode::Unknown, "");
    unknown.value_len = MAX_VALUE_WIDTH;
    let scan = first(&image, &unknown, &RangeSpec::default());
    assert!(scan.is_empty());
    scan.save(&path, false).unwrap();
    assert_eq!(Scan::load(&path).unwrap().ty().width(), MAX_VALUE_WIDTH);

    let mut bad = std::fs::read(&path).unwrap();
    bad[12..16].copy_from_slice(&(MAX_VALUE_WIDTH as u32 + 1).to_le_bytes());
    let crc_at = bad.len() - 4;
    let checksum = crc32fast::hash(&bad[..crc_at]);
    bad[crc_at..].copy_from_slice(&checksum.to_le_bytes());
    std::fs::write(&path, bad).unwrap();
    assert!(Scan::load(&path).is_err());
}

#[test]
fn exact_single_type_float_hex_compares_ieee_bits() {
    let values = [0u32, 0x8000_0000, 0x7FC0_0001, 0x7FC0_0002, 0x7F80_0000];
    let image = Snapshot::new(0, values.iter().flat_map(|v| v.to_le_bytes()).collect()).unwrap();
    let range = RangeSpec {
        alignment: Alignment::Multiple(4),
        ..RangeSpec::default()
    };
    let mut q = query(Kind::F32, Mode::Exact, "80000000");
    q.hex = true;
    assert_eq!(addresses(&first(&image, &q, &range)), vec![4]);
    q.value = "$7FC00001".into();
    assert_eq!(addresses(&first(&image, &q, &range)), vec![8]);
    q.value = "7F800000".into();
    assert_eq!(addresses(&first(&image, &q, &range)), vec![16]);
}

#[test]
fn pointer_reverse_index_matches_independent_forward_traversal() {
    use std::collections::BTreeSet;

    let base = 0x4000;
    let target = base + 8 * 9;
    let options = PointerOptions {
        max_depth: 3,
        max_offset: 8,
        ..PointerOptions::default()
    };
    let mut random = 7717u32;
    for _ in 0..24 {
        let values = std::array::from_fn::<_, 10, _>(|_| {
            random = random.wrapping_mul(1664525).wrapping_add(1013904223);
            base + (u64::from(random >> 16) % 11) * 8 - 2
        });
        let image =
            Snapshot::new(base, values.iter().flat_map(|v| v.to_le_bytes()).collect()).unwrap();
        let result = scan_pointers(&image, target, &options, &Progress::default()).unwrap();
        assert!(!result.truncated);
        let actual = result
            .paths
            .into_iter()
            .map(|path| {
                let AddressBase::Absolute(root) = path.base else {
                    panic!("the scan returns absolute roots");
                };
                (root, path.offsets)
            })
            .collect::<BTreeSet<_>>();
        let mut expected = BTreeSet::new();
        // Independently enumerate all possible forward offset vectors for each root.
        let radix = options.max_offset + 1;
        for index in 0..values.len() {
            let root = base + index as u64 * 8;
            for depth in 1..=options.max_depth {
                for mut choice in 0..radix.pow(depth as u32) {
                    let mut offsets = Vec::new();
                    let mut address = root;
                    let mut visited = vec![root];
                    for _ in 0..depth {
                        let offset = choice % radix;
                        choice /= radix;
                        let relative = address - base;
                        if !relative.is_multiple_of(8) || relative / 8 >= values.len() as u64 {
                            break;
                        }
                        let destination = values[(relative / 8) as usize] + offset;
                        if !(base..=image.last()).contains(&destination)
                            || visited.contains(&destination)
                        {
                            break;
                        }
                        offsets.push(offset as i64);
                        visited.push(destination);
                        address = destination;
                    }
                    if offsets.len() == depth && address == target {
                        expected.insert((root, offsets));
                    }
                }
            }
        }
        assert_eq!(actual, expected);
    }
}

#[test]
fn pointer_index_budget_does_not_hide_late_direct_hits() {
    let offset = (2 << 20) + 64;
    let target = offset as u64 + 7;
    let mut bytes = vec![0; offset + 8];
    bytes[offset..].copy_from_slice(&target.to_le_bytes());
    let image = Snapshot::new(0, bytes).unwrap();
    let options = PointerOptions {
        alignment: 1,
        max_offset: 0,
        ..PointerOptions::default()
    };
    let results = scan_pointers(&image, target, &options, &Progress::default()).unwrap();
    assert!(results.truncated);
    assert_eq!(results.paths, vec![pointer_path(offset as u64, &[0])]);
    let direct = scan_pointers(
        &image,
        target,
        &PointerOptions {
            max_depth: 1,
            ..options
        },
        &Progress::default(),
    )
    .unwrap();
    assert!(!direct.truncated);
    assert_eq!(direct.paths, results.paths);
}
