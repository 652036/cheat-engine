use ce_core::{
    AddressBase, Error, PointerConstraints, PointerOptions, PointerSet, Progress, Result, Snapshot,
    scan_pointers_with,
};
use std::fs;

fn sample(base: u64) -> Result<Snapshot> {
    let mut bytes = vec![0u8; 128];
    bytes[0..8].copy_from_slice(&(base + 0x30).to_le_bytes());
    bytes[8..16].copy_from_slice(&(base + 0x30).to_le_bytes());
    bytes[0x20..0x28].copy_from_slice(&(base + 0x4C).to_le_bytes());
    Snapshot::new(base, bytes)
}

#[test]
fn negative_offset_suffix_and_root_filter_search_through_unreported_intermediates() -> Result<()> {
    let base = 0x1000;
    let image = sample(base)?;
    let options = PointerOptions {
        max_depth: 2,
        max_offset: 16,
        ..Default::default()
    };
    let mut constraints = PointerConstraints {
        min_depth: 2,
        root_start: Some(base),
        root_end: Some(base),
        negative_offsets: true,
        skip_null: true,
        ending_offsets: vec![-16, 4],
    };
    let result = scan_pointers_with(
        &image,
        base + 0x50,
        &options,
        &constraints,
        &Progress::default(),
    )?;
    assert!(!result.truncated);
    assert_eq!(result.paths.len(), 1);
    assert_eq!(result.paths[0].base, AddressBase::Absolute(base));
    assert_eq!(result.paths[0].offsets, vec![-16, 4]);
    constraints.negative_offsets = false;
    assert!(
        scan_pointers_with(
            &image,
            base + 0x50,
            &options,
            &constraints,
            &Progress::default()
        )
        .is_err()
    );
    constraints.negative_offsets = true;
    constraints.ending_offsets = vec![i64::MIN];
    assert!(
        scan_pointers_with(
            &image,
            base + 0x50,
            &options,
            &constraints,
            &Progress::default()
        )
        .is_err()
    );
    constraints.ending_offsets = vec![-16, 8];
    assert!(
        scan_pointers_with(
            &image,
            base + 0x50,
            &options,
            &constraints,
            &Progress::default()
        )?
        .paths
        .is_empty()
    );
    Ok(())
}

#[test]
fn persistent_paths_rebase_and_recheck_without_trusting_stored_values() -> Result<()> {
    let image = sample(0x1000)?;
    let moved = sample(0x2000)?;
    let options = PointerOptions {
        max_depth: 2,
        max_offset: 16,
        ..Default::default()
    };
    let constraints = PointerConstraints {
        min_depth: 2,
        negative_offsets: true,
        skip_null: true,
        ending_offsets: vec![-16, 4],
        ..Default::default()
    };
    let result = scan_pointers_with(&image, 0x1050, &options, &constraints, &Progress::default())?;
    assert_eq!(result.paths.len(), 2);
    let set = PointerSet::new(&image, 0x1050, 8, result)?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("test.ceptr");
    set.save(&path, false)?;
    let loaded = PointerSet::load(&path)?;
    assert_eq!(loaded.results.paths, set.results.paths);
    assert!(
        loaded
            .recheck(&moved, 0x2050, false, &Progress::default())?
            .results
            .paths
            .is_empty()
    );
    let checked = loaded.recheck(&moved, 0x2050, true, &Progress::default())?;
    assert_eq!(checked.results.paths.len(), 2);
    assert_eq!(checked.results.paths[0].base, AddressBase::Absolute(0x2000));
    let cancelled = Progress::default();
    cancelled.cancel();
    assert!(matches!(
        loaded.recheck(&moved, 0x2050, true, &cancelled),
        Err(Error::Cancelled)
    ));
    let mut encoded = fs::read(&path)?;
    let end = encoded.len() - 4;
    encoded[10] = 3;
    let crc = crc32fast::hash(&encoded[..end]);
    encoded[end..].copy_from_slice(&crc.to_le_bytes());
    fs::write(&path, &encoded)?;
    assert!(PointerSet::load(&path).is_err());
    fs::write(&path, &encoded[..20])?;
    assert!(PointerSet::load(&path).is_err());
    Ok(())
}
