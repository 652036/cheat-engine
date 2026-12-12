use std::time::{Duration, Instant};

use ce_core::{Alignment, Error, Kind, Mode, Progress, Query, RangeSpec, Scan, Search, Snapshot};

const LANES: [(Kind, usize); 6] = [
    (Kind::U8, 1),
    (Kind::U16, 2),
    (Kind::U32, 4),
    (Kind::U64, 8),
    (Kind::F32, 4),
    (Kind::F64, 8),
];

fn query(mode: Mode, value: &str) -> Query {
    Query {
        mode,
        value: value.into(),
        all_numeric: true,
        ..Query::default()
    }
}

fn search(image: &Snapshot, query: &Query, range: &RangeSpec) -> Search {
    let progress = Progress::default();
    let result = Search::first(image, query, range, &progress).unwrap();
    assert_eq!(progress.fraction(), 1.0);
    assert!(result.is_all());
    assert_eq!(result.single_type(), None);
    result
}

fn hits(scan: &Search) -> Vec<(Kind, u64)> {
    assert!(scan.hit(scan.len()).is_none());
    (0..scan.len())
        .map(|index| {
            let hit = scan.hit(index).unwrap();
            (hit.ty.kind(), hit.address)
        })
        .collect()
}

#[test]
fn mixed_unknown_counts_valid_slots_for_each_width() {
    let base = u64::MAX - 8;
    let image = Snapshot::new(base, vec![42; 9]).unwrap();
    let range = RangeSpec {
        alignment: Alignment::Multiple(2),
        ..RangeSpec::default()
    };
    let scan = search(&image, &query(Mode::Unknown, ""), &range);
    let expected = LANES
        .into_iter()
        .flat_map(|(kind, width)| {
            (0..=image.len() - width).filter_map(move |offset| {
                let address = base + offset as u64;
                address.is_multiple_of(2).then_some((kind, address))
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(hits(&scan), expected);
    assert_eq!(scan.address(0), Some(base + 1));
    assert_eq!(scan.hit(scan.len() - 1).unwrap().ty.width(), 8);
    assert!(scan.candidate_bytes() < 1024);
    let suffix = RangeSpec {
        alignment: Alignment::Suffix("FFFFFFFFFFFFFFFF".into()),
        ..RangeSpec::default()
    };
    let scan = search(&image, &query(Mode::Unknown, ""), &suffix);
    assert_eq!(hits(&scan), vec![(Kind::U8, u64::MAX)]);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("suffix.cescan");
    scan.save(&path, false).unwrap();
    assert_eq!(hits(&Search::load(&path).unwrap()), hits(&scan));
}

#[test]
fn mixed_literals_project_without_losing_unsigned_precision() {
    let base = 0x9000_0000;
    let mut bytes = vec![0xA5; 160];
    bytes[0] = 150;
    bytes[16..24].copy_from_slice(&u64::MAX.to_le_bytes());
    bytes[32..40].copy_from_slice(&(u64::MAX - 1).to_le_bytes());
    bytes[48..56].copy_from_slice(&((1u64 << 53) + 1).to_le_bytes());
    bytes[64..72].copy_from_slice(&(1u64 << 53).to_le_bytes());
    bytes[80..84].copy_from_slice(&(-12.5f32).to_le_bytes());
    bytes[96..104].copy_from_slice(&(-12.5f64).to_le_bytes());
    bytes[112..116].copy_from_slice(&12.5f32.to_le_bytes());
    bytes[128..136].copy_from_slice(&12.5f64.to_le_bytes());
    let image = Snapshot::new(base, bytes).unwrap();
    let aligned = RangeSpec {
        alignment: Alignment::Multiple(16),
        ..RangeSpec::default()
    };
    for (literal, offset) in [
        ("9007199254740993", 48),
        ("18446744073709551615", 16),
        ("1.8446744073709551615e19", 16),
    ] {
        let scan = search(&image, &query(Mode::Exact, literal), &aligned);
        assert_eq!(hits(&scan), vec![(Kind::U64, base + offset)]);
    }
    let mut hex = query(Mode::Exact, "0xFFFFFFFFFFFFFFFF");
    hex.hex = true;
    assert_eq!(
        hits(&search(&image, &hex, &aligned)),
        vec![(Kind::U64, base + 16)]
    );
    let high = search(
        &image,
        &query(Mode::Greater, "18446744073709551614.5"),
        &aligned,
    );
    assert_eq!(
        hits(&high)
            .into_iter()
            .filter(|(kind, _)| kind.is_int())
            .collect::<Vec<_>>(),
        vec![(Kind::U64, base + 16)]
    );
    assert_eq!(
        hits(&search(&image, &query(Mode::Exact, "-12.5"), &aligned)),
        vec![(Kind::F32, base + 80), (Kind::F64, base + 96)]
    );
    assert_eq!(
        hits(&search(&image, &query(Mode::Exact, "1.25e1"), &aligned)),
        vec![(Kind::F32, base + 112), (Kind::F64, base + 128)]
    );
    let mut between = query(Mode::Between, "150.1");
    between.value2 = "999".into();
    let bounded = search(&image, &between, &aligned);
    let expected = image
        .bytes()
        .iter()
        .enumerate()
        .step_by(16)
        .filter_map(|(offset, &value)| (value >= 151).then_some((Kind::U8, base + offset as u64)))
        .collect::<Vec<_>>();
    assert_eq!(
        hits(&bounded)
            .into_iter()
            .filter(|(kind, _)| *kind == Kind::U8)
            .collect::<Vec<_>>(),
        expected
    );
}

#[test]
fn mixed_refinement_preserves_lane_identity_and_saved_reference() {
    let initial = Snapshot::new(0x1000, 7u64.to_le_bytes().into()).unwrap();
    let changed = Snapshot::new(0x1000, 263u64.to_le_bytes().into()).unwrap();
    let external = Snapshot::new(0x1000, 519u64.to_le_bytes().into()).unwrap();
    let range = RangeSpec {
        alignment: Alignment::Multiple(8),
        ..RangeSpec::default()
    };
    let scan = search(&initial, &query(Mode::Exact, "7"), &range);
    let unsigned = [Kind::U8, Kind::U16, Kind::U32, Kind::U64];
    assert_eq!(hits(&scan), unsigned.map(|kind| (kind, 0x1000)));
    let changed_scan = scan
        .next(
            &changed,
            &query(Mode::Changed, ""),
            Some(&external),
            &Progress::default(),
        )
        .unwrap();
    assert_eq!(
        hits(&changed_scan),
        [
            (Kind::U16, 0x1000),
            (Kind::U32, 0x1000),
            (Kind::U64, 0x1000)
        ]
    );
    assert_eq!(changed_scan.first_image().bytes(), initial.bytes());
    assert_eq!(changed_scan.image().bytes(), changed.bytes());
    assert_eq!(changed_scan.previous_image().bytes(), external.bytes());
    let same_as_first = changed_scan
        .next(
            &initial,
            &query(Mode::Unchanged, ""),
            Some(changed_scan.first_image()),
            &Progress::default(),
        )
        .unwrap();
    assert_eq!(hits(&same_as_first), hits(&changed_scan));
    let exact_again = changed_scan
        .next(
            &initial,
            &query(Mode::Exact, "7"),
            None,
            &Progress::default(),
        )
        .unwrap();
    assert_eq!(hits(&exact_again), hits(&changed_scan));
    assert_eq!(exact_again.round(), 3);
    assert_eq!(scan.round(), 1);
}

#[test]
fn mixed_sessions_share_snapshots_and_restore_continuation() {
    let mut bytes = vec![0; 4 * 65_536 + 23];
    for chunk in bytes.as_chunks_mut::<16>().0 {
        chunk[..8].copy_from_slice(&7u64.to_le_bytes());
    }
    let initial = Snapshot::new(0x4000, bytes.clone()).unwrap();
    let range = RangeSpec {
        end: Some(0x4000 + bytes.len() as u64 - 10),
        alignment: Alignment::Multiple(16),
        ..RangeSpec::default()
    };
    let scan = search(&initial, &query(Mode::Unknown, ""), &range);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("mixed.cescan");
    scan.save(&path, false).unwrap();
    assert!(Scan::load(&path).is_err());
    let raw = std::fs::read(&path).unwrap();
    assert_eq!(raw.len(), 202 + initial.len() + 4);
    let loaded = Search::load(&path).unwrap();
    assert_eq!(hits(&loaded), hits(&scan));
    assert!(std::ptr::eq(
        loaded.image().bytes(),
        loaded.first_image().bytes()
    ));
    assert!(std::ptr::eq(
        loaded.image().bytes(),
        loaded.previous_image().bytes()
    ));

    bytes[1] = 3;
    let changed = Snapshot::new(0x4000, bytes.clone()).unwrap();
    bytes[1] = 2;
    let baseline = Snapshot::new(0x4000, bytes).unwrap();
    let changed_scan = loaded
        .next(
            &changed,
            &query(Mode::Changed, ""),
            Some(&baseline),
            &Progress::default(),
        )
        .unwrap();
    assert!(!changed_scan.is_empty() && changed_scan.len() < scan.len());
    changed_scan.save(&path, true).unwrap();
    let reopened = Search::load(&path).unwrap();
    assert_eq!(reopened.round(), 2);
    assert_eq!(reopened.previous_image().bytes(), baseline.bytes());
    assert_eq!(reopened.first_image().bytes(), initial.bytes());
    assert_eq!(reopened.image().bytes(), changed.bytes());
    assert_eq!(hits(&reopened), hits(&changed_scan));
    let before = reopened
        .next(
            &initial,
            &query(Mode::Decreased, ""),
            None,
            &Progress::default(),
        )
        .unwrap();
    assert_eq!(hits(&before), hits(&reopened));

    let malformed = |offset: usize, replacement: &[u8]| {
        let mut bad = raw.clone();
        bad[offset..offset + replacement.len()].copy_from_slice(replacement);
        let crc_at = bad.len() - 4;
        let crc = crc32fast::hash(&bad[..crc_at]);
        bad[crc_at..].copy_from_slice(&crc.to_le_bytes());
        std::fs::write(&path, bad).unwrap();
        assert!(
            Search::load(&path).is_err(),
            "accepted invalid mixed header at {offset}"
        );
    };
    malformed(8, &999u16.to_le_bytes()); // Unsupported version.
    malformed(18, &u32::MAX.to_le_bytes()); // Unbounded allocation request.
    malformed(22, &[4]); // Too many raw snapshots.
    malformed(24, &[3]); // First-snapshot role points outside the snapshot set.
    malformed(38, &0u64.to_le_bytes()); // Multiple starts with a zero stride.
    malformed(54, &u32::MAX.to_le_bytes()); // Impossible lane tile count.
    malformed(62, &1u32.to_le_bytes()); // Valid independent lane with a different base.
    malformed(66, &15u64.to_le_bytes()); // Valid independent lane with a different stride.
}

#[test]
fn mixed_refinement_reports_progress_and_cancels() {
    let initial = Snapshot::new(0, vec![3; 24 * 1024 * 1024]).unwrap();
    let incoming = Snapshot::new(0, vec![3; initial.len()]).unwrap();
    let scan = search(&initial, &query(Mode::Unknown, ""), &RangeSpec::default());
    let progress = Progress::default();
    std::thread::scope(|scope| {
        let job = scope.spawn(|| scan.next(&incoming, &query(Mode::Changed, ""), None, &progress));
        let start = Instant::now();
        while progress.fraction() == 0.0 && start.elapsed() < Duration::from_secs(5) {
            std::thread::yield_now();
        }
        let fraction = progress.fraction();
        progress.cancel();
        assert!(matches!(job.join().unwrap(), Err(Error::Cancelled)));
        assert!((0.0..1.0).contains(&fraction));
    });
    assert_eq!(scan.round(), 1);
    assert_eq!(scan.image().bytes(), initial.bytes());
    let expected = LANES
        .into_iter()
        .map(|(_, width)| initial.len() - width + 1)
        .sum::<usize>();
    assert_eq!(scan.len(), expected);
}
