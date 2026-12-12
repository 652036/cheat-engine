use ce_core::{
    Alignment, Editor, Error, Kind, Mode, Progress, Query, RangeSpec, Result, ResultRows, RowEdit,
    Search, SearchOptions, Snapshot,
};
use std::collections::BTreeSet;

fn next_seed(state: &mut u64) -> usize {
    *state = state
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    (*state >> 32) as usize
}

fn unknown(image: &Snapshot, kind: Kind, width: usize, all: bool) -> Result<Search> {
    Search::first(
        image,
        &Query {
            kind,
            mode: Mode::Unknown,
            value_len: width,
            all_numeric: all,
            ..Default::default()
        },
        &RangeSpec::default(),
        &Progress::default(),
    )
}

#[test]
fn interval_selection_agrees_with_a_set_after_random_operations() {
    let mut seed = 781;
    let mut rows = ResultRows::default();
    let mut expected = BTreeSet::new();
    for iteration in 0..1500 {
        let index = next_seed(&mut seed) % 1024;
        match next_seed(&mut seed) % 10 {
            0 => {
                rows.clear();
                expected.clear();
            }
            1..=5 => {
                let end = (index + next_seed(&mut seed) % 300).min(1024);
                rows.add(index..end);
                expected.extend(index..end);
            }
            _ => {
                rows.toggle(index);
                if !expected.insert(index) {
                    expected.remove(&index);
                }
            }
        }
        assert_eq!(rows.len(), expected.len());
        assert_eq!(rows.contains(index), expected.contains(&index));
        assert!(rows.iter().eq(expected.iter().copied()), "step {iteration}");
    }
    let mut huge = ResultRows::all(usize::MAX);
    huge.toggle(3);
    huge.toggle(usize::MAX);
    assert!(!huge.contains(3));
    assert!(huge.contains(usize::MAX - 1));
    assert_eq!(huge.len(), usize::MAX - 1);
}

#[test]
fn inverse_matches_naive_absolute_and_refined_filters() -> Result<()> {
    let mut seed = 29;
    let data = (0..200_013)
        .map(|_| (next_seed(&mut seed) % 9) as u8)
        .collect::<Vec<_>>();
    let image = Snapshot::new(u64::MAX - data.len() as u64, data.clone())?;
    let changed = Snapshot::new(
        image.base(),
        data.iter()
            .enumerate()
            .map(|(i, n)| if i % 7 == 0 { n + 1 } else { *n })
            .collect(),
    )?;
    let options = SearchOptions {
        inverse: true,
        ..Default::default()
    };
    let mut query = Query {
        kind: Kind::U8,
        value: "3".into(),
        ..Default::default()
    };
    for step in [1, 2, 8, 53] {
        query.mode = Mode::Exact;
        let range = RangeSpec {
            alignment: Alignment::Multiple(step),
            ..Default::default()
        };
        let result =
            Search::first_with_options(&image, &query, &range, &options, &Progress::default())?;
        let expected = data
            .iter()
            .enumerate()
            .filter_map(|(index, n)| {
                let address = image.base() + index as u64;
                (*n != 3 && address.is_multiple_of(step)).then_some(address)
            })
            .collect::<Vec<_>>();
        assert!(
            (0..result.len())
                .map(|i| result.address(i).unwrap())
                .eq(expected.iter().copied())
        );
        query.mode = Mode::Changed;
        let same =
            result.next_with_options(&changed, &query, None, &options, &Progress::default())?;
        assert!(
            (0..same.len())
                .map(|i| same.address(i).unwrap())
                .eq(expected
                    .into_iter()
                    .filter(|address| !(address - image.base()).is_multiple_of(7)))
        );
    }
    query.mode = Mode::Unknown;
    assert!(
        Search::first_with_options(
            &image,
            &query,
            &RangeSpec::default(),
            &options,
            &Progress::default()
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn filters_preserve_rank_across_sparse_dense_and_multitype_boundaries() -> Result<()> {
    let image = Snapshot::new(
        0,
        (0..140_010)
            .map(|index| if index % 3 == 0 { 0 } else { 1 })
            .collect(),
    )?;
    for search in [
        unknown(&image, Kind::U8, 0, false)?,
        unknown(&image, Kind::U32, 0, true)?,
        Search::first(
            &image,
            &Query {
                kind: Kind::U8,
                value: "1".into(),
                ..Default::default()
            },
            &RangeSpec::default(),
            &Progress::default(),
        )?,
    ] {
        let mut rows = ResultRows::from(3..130);
        rows.add(140..20_100);
        rows.add(60_000..70_123);
        rows.add(search.len() - 17..search.len());
        for keep in [false, true] {
            let progress = Progress::default();
            let trimmed = search.filter_rows(&rows, keep, &progress)?;
            assert_eq!(progress.fraction(), 1.0);
            assert_eq!(
                trimmed.len(),
                if keep {
                    rows.len()
                } else {
                    search.len() - rows.len()
                }
            );
            let mut count = 0;
            for index in 0..search.len() {
                if rows.contains(index) == keep {
                    if count % 139 == 0 {
                        assert_eq!(trimmed.hit(count), search.hit(index));
                    }
                    count += 1;
                }
            }
            assert_eq!(count, trimmed.len());
            assert_eq!(trimmed.round(), search.round());
            assert_eq!(
                trimmed.hit(count - 1),
                search.hit(if keep {
                    search.len() - 1
                } else {
                    search.len() - 18
                })
            );
            let dir = tempfile::tempdir()?;
            let file = dir.path().join("trimmed.cescan");
            trimmed.save(&file, false)?;
            assert_eq!(Search::load(&file)?.len(), trimmed.len());
        }
    }
    Ok(())
}

#[test]
fn editing_restoring_and_undo_are_one_transaction_with_conflict_detection() -> Result<()> {
    let first = Snapshot::new(0x80, vec![0xF0, 1, 2, 3, 4, 5])?;
    let current = Snapshot::new(0x80, vec![8, 9, 10, 11, 12, 13])?;
    let search = unknown(&first, Kind::U16, 0, false)?;
    let rows = ResultRows::from(0..3);
    assert!(
        search
            .prepare_edits(&current, &rows, RowEdit::Value("1234", true))
            .is_err()
    );
    let restore = search.prepare_edits(&current, &rows, RowEdit::Restore(&first))?;
    assert_eq!(restore.len(), 1);
    let mut editor = Editor::new(current.clone());
    assert!(editor.apply(restore)?);
    assert_eq!(editor.image().bytes(), &[0xF0, 1, 2, 3, 12, 13]);
    assert!(editor.undo());
    assert_eq!(editor.image().bytes(), current.bytes());
    assert!(!editor.undo());
    assert!(editor.redo());
    assert_eq!(editor.image().bytes(), &[0xF0, 1, 2, 3, 12, 13]);
    let different = Snapshot::new(0x81, first.bytes().to_vec())?;
    assert!(
        search
            .prepare_edits(&current, &rows, RowEdit::Restore(&different))
            .is_err()
    );
    assert!(search.selected_hits(&ResultRows::from(0..6)).is_err());
    Ok(())
}

#[test]
fn bit_edits_merge_only_selected_masks_and_preserve_other_lanes() -> Result<()> {
    let current = Snapshot::new(0x100, vec![0b11110000, 0b10101010])?;
    let first = Snapshot::new(0x100, vec![0b01010101, 0b11111111])?;
    let search = Search::first_with_options(
        &current,
        &Query {
            kind: Kind::Bits,
            mode: Mode::Unknown,
            value_len: 1,
            ..Default::default()
        },
        &RangeSpec::default(),
        &SearchOptions {
            any_bit: true,
            ..Default::default()
        },
        &Progress::default(),
    )?;
    assert_eq!(search.len(), 16);
    let mut selection = ResultRows::from(0..1);
    selection.add(4..5);
    selection.add(10..12);
    let mut editor = Editor::new(current.clone());
    editor.apply(search.prepare_edits(&current, &selection, RowEdit::Restore(&first))?)?;
    assert_eq!(editor.image().bytes(), &[0b11010101, 0b10101010]);
    editor.apply(search.prepare_edits(
        editor.image(),
        &selection,
        RowEdit::Value("0", false),
    )?)?;
    assert_eq!(editor.image().bytes(), &[0b11010000, 0b10001010]);
    Ok(())
}

#[test]
fn csv_escapes_formula_like_text_quotes_and_falls_back_on_bad_encoding() -> Result<()> {
    let bytes = b"=1,\"X\"\xff".to_vec();
    let image = Snapshot::new(0x8000, bytes)?;
    let search = unknown(&image, Kind::Utf8, 6, false)?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("capture.csv");
    let rows = ResultRows::all(search.len());
    search.export_csv(&path, false, &image, &rows, &Progress::default())?;
    let text = std::fs::read_to_string(&path)?;
    assert!(text.contains("\"'=1,\"\"X\"\"\""));
    assert!(text.contains("31 2C 22 58 22 FF"));
    assert!(
        search
            .export_csv(&path, false, &image, &rows, &Progress::default())
            .is_err()
    );
    let token = Progress::default();
    token.cancel();
    assert!(matches!(
        search.export_csv(&path, true, &image, &rows, &token),
        Err(Error::Cancelled)
    ));
    assert_eq!(std::fs::read_to_string(&path)?, text);
    Ok(())
}

#[test]
fn sparse_import_addresses_are_ordered_checked_refinable_and_portable() -> Result<()> {
    use ce_core::ValueType;
    let image = Snapshot::new(u64::MAX - 200_000, vec![7u8; 200_001])?;
    let base = image.base();
    let ty = ValueType::new(Kind::U16, 0)?;
    let mut addresses: Vec<_> = (0u64..11_111).step_by(2).map(|i| base + i).collect();
    addresses.extend([base + 65_535, base + 65_536, u64::MAX - 1]);
    let progress = Progress::default();
    let result = Search::from_addresses(image.clone(), ty, &addresses, &progress)?;
    assert_eq!(progress.fraction(), 1.0);
    assert_eq!(result.len(), addresses.len());
    assert!(result.candidate_bytes() < 12 * 1024);
    assert!(
        (0..result.len())
            .map(|i| result.address(i).unwrap())
            .eq(addresses)
    );
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("import.cescan");
    result.save(&file, false)?;
    let loaded = Search::load(&file)?;
    assert_eq!(loaded.len(), result.len());
    let mut bytes = image.bytes().to_vec();
    bytes[65_536] += 1;
    let changes = loaded.next(
        &Snapshot::new(base, bytes)?,
        &Query {
            kind: Kind::U16,
            mode: Mode::Changed,
            ..Default::default()
        },
        None,
        &Progress::default(),
    )?;
    assert_eq!(changes.len(), 2);
    assert_eq!(changes.address(0), Some(base + 65_535));
    assert_eq!(changes.address(1), Some(base + 65_536));
    for bad in [
        &[base, base][..],
        &[base + 99, base],
        &[base - 1],
        &[u64::MAX],
    ] {
        assert!(Search::from_addresses(image.clone(), ty, bad, &Progress::default()).is_err());
    }
    assert!(
        Search::from_addresses(
            image.clone(),
            ValueType::new(Kind::Bytes, 2)?,
            &[base],
            &Progress::default()
        )
        .is_err()
    );
    assert!(Search::from_addresses(image.clone(), ty, &[], &Progress::default())?.is_empty());
    let cancelled = Progress::default();
    cancelled.cancel();
    assert!(matches!(
        Search::from_addresses(image, ty, &[base], &cancelled),
        Err(Error::Cancelled)
    ));
    Ok(())
}
