use ce_core::{
    Error, Kind, Mode, NamedSnapshot, Progress, Query, RangeSpec, Result, ScanWorkspace, Search,
    SearchOptions, Snapshot, WorkspaceDraft, WorkspacePage, WorkspaceReference, WorkspaceRound,
};
use std::fs;

fn round(search: Search, mode: Mode) -> WorkspaceRound {
    WorkspaceRound {
        results: search,
        mode: Some(mode),
        duration: Some(std::time::Duration::from_millis(3)),
        show_hex: false,
    }
}

fn fixture() -> Result<ScanWorkspace> {
    let initial = Snapshot::new(0x1000, vec![3, 3, 3, 1, 0, 0])?;
    let next = Snapshot::new(0x1000, vec![3, 4, 5, 1, 0, 0])?;
    let edited = Snapshot::new(0x1000, vec![3, 7, 9, 1, 0, 0])?;
    let mut query = Query {
        kind: Kind::U8,
        value: "3".into(),
        ..Default::default()
    };
    let first = Search::first(
        &initial,
        &query,
        &RangeSpec::default(),
        &Progress::default(),
    )?;
    query.mode = Mode::Changed;
    let second = first.next(&next, &query, None, &Progress::default())?;
    let page = WorkspacePage {
        name: "状态".into(),
        cursor: 0,
        draft: WorkspaceDraft {
            query,
            reference: WorkspaceReference::Saved(1),
            ..Default::default()
        },
        references: vec![
            NamedSnapshot {
                name: "首次变化".into(),
                image: next.clone(),
            },
            NamedSnapshot {
                name: "编辑后的值".into(),
                image: edited.clone(),
            },
        ],
        history: vec![round(first, Mode::Exact), round(second, Mode::Changed)],
    };
    let query = Query {
        kind: Kind::Bits,
        value: "1".into(),
        ..Default::default()
    };
    let options = SearchOptions {
        any_bit: true,
        ..Default::default()
    };
    let bits = Search::first_with_options(
        &next,
        &query,
        &RangeSpec::default(),
        &options,
        &Progress::default(),
    )?;
    let second_page = WorkspacePage {
        name: "位字段".into(),
        draft: WorkspaceDraft {
            query,
            options,
            ..Default::default()
        },
        history: vec![round(bits, Mode::Exact)],
        ..Default::default()
    };
    let empty = WorkspacePage {
        name: "未执行".into(),
        draft: WorkspaceDraft {
            start: "A".into(),
            end: "F0".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    Ok(ScanWorkspace {
        image: edited,
        pages: vec![page, second_page, empty],
        active: 1,
    })
}

#[test]
fn workspace_roundtrip_preserves_order_inactive_redo_and_shared_capture_identity() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("lab.cework");
    let workspace = fixture()?;
    workspace.save(&file, false)?;
    let bytes = fs::read(&file)?;
    assert_eq!(u16::from_le_bytes(bytes[24..26].try_into().unwrap()), 3);
    let loaded = ScanWorkspace::load(&file)?;
    assert_eq!(loaded.active, 1);
    assert_eq!(loaded.pages.len(), 3);
    let page = &loaded.pages[0];
    assert_eq!(page.name, "状态");
    assert_eq!(page.cursor, 0);
    assert_eq!(page.history.len(), 2);
    assert_eq!(page.draft.reference, WorkspaceReference::Saved(1));
    assert_eq!(page.references[0].name, "首次变化");
    assert_eq!(page.result().unwrap().len(), 3);
    assert_eq!(page.history[1].results.len(), 2);
    assert_eq!(loaded.pages[2].draft.start, "A");
    assert!(std::ptr::eq(
        loaded.image.bytes(),
        page.references[1].image.bytes()
    ));
    assert!(std::ptr::eq(
        page.references[0].image.bytes(),
        loaded.pages[1].result().unwrap().image().bytes()
    ));
    assert!(std::ptr::eq(
        page.history[0].results.image().bytes(),
        page.history[1].results.first_image().bytes()
    ));
    assert_eq!(
        page.history[1]
            .results
            .next(
                &loaded.image,
                &page.draft.query,
                Some(&page.references[0].image),
                &Progress::default()
            )?
            .len(),
        2
    );
    let copy = dir.path().join("copy.cework");
    loaded.save(&copy, false)?;
    assert_eq!(fs::read(copy)?, bytes);
    Ok(())
}

fn resign(bytes: &mut [u8]) {
    let end = bytes.len() - 4;
    let hash = crc32fast::hash(&bytes[..end]);
    bytes[end..].copy_from_slice(&hash.to_le_bytes());
}

#[test]
fn rejects_corrupt_sizes_bad_indexes_unknown_actions_and_trailing_data() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("bad.cework");
    fixture()?.save(&path, false)?;
    let original = fs::read(&path)?;
    for (offset, value) in [
        (0, 0),
        (8, 0xff),
        (10, 0xff),
        (11, 8),
        (22, 0xff),
        (23, 0x80),
        (24, 41),
        (25, 0xff),
    ] {
        let mut altered = original.clone();
        altered[offset] = value;
        resign(&mut altered);
        fs::write(&path, altered)?;
        assert!(ScanWorkspace::load(&path).is_err(), "offset {offset}");
    }
    for count in [0, 8, 27, original.len() - 1] {
        fs::write(&path, &original[..count])?;
        assert!(ScanWorkspace::load(&path).is_err());
    }
    let mut corrupt = original.clone();
    corrupt[28] ^= 4;
    fs::write(&path, corrupt)?;
    assert!(ScanWorkspace::load(&path).is_err());
    // Replace the first page's JSON with a valid but unsafe/inconsistent
    // manifest, and update its length and CRC so only schema checks catch it.
    let start = 26 + 3 * 6;
    let len = u32::from_le_bytes(original[start..start + 4].try_into().unwrap()) as usize;
    for (key, value) in [
        ("cursor", 9usize),
        ("references", 17),
        ("rounds", 17),
        ("execute", 1),
    ] {
        let mut meta: serde_json::Value =
            serde_json::from_slice(&original[start + 4..start + 4 + len]).unwrap();
        meta[key] = value.into();
        let encoded = serde_json::to_vec(&meta).unwrap();
        let mut bad = original[..start].to_vec();
        bad.extend((encoded.len() as u32).to_le_bytes());
        bad.extend(encoded);
        bad.extend(&original[start + 4 + len..]);
        resign(&mut bad);
        fs::write(&path, bad)?;
        assert!(ScanWorkspace::load(&path).is_err(), "{key}");
    }
    let mut trailing = original;
    trailing.push(0);
    resign(&mut trailing);
    fs::write(&path, trailing)?;
    assert!(ScanWorkspace::load(&path).is_err());
    #[cfg(unix)]
    {
        fs::File::create(&path)?.set_len(ce_core::MAX_WORKSPACE_BYTES as u64 + 1)?;
        assert!(ScanWorkspace::load(&path).is_err());
    }
    Ok(())
}

#[test]
fn failure_and_cancellation_preserve_the_original_destination() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("preserved.cework");
    let doc = fixture()?;
    doc.save(&file, false)?;
    let original = fs::read(&file)?;
    let stopped = Progress::default();
    stopped.cancel();
    assert!(matches!(
        doc.save_with_progress(&file, true, &stopped),
        Err(Error::Cancelled)
    ));
    assert!(matches!(
        ScanWorkspace::load_with_progress(&file, &stopped),
        Err(Error::Cancelled)
    ));
    for case in 0..6 {
        let mut modified = doc.clone();
        match case {
            0 => modified.active = 3,
            1 => modified.pages[0].draft.reference = WorkspaceReference::Saved(100),
            2 => modified.pages[0].draft.query.value = "x".repeat(1024 * 1024 + 1),
            3 => modified.pages[0].references[1].name = "首次变化".into(),
            4 => modified.pages[0].references[1].image = Snapshot::new(0, vec![0])?,
            _ => modified.pages[0].cursor = 99,
        }
        assert!(modified.save(&file, true).is_err());
        assert_eq!(fs::read(&file)?, original);
    }
    assert!(doc.save(&file, false).is_err());
    assert_eq!(fs::read(file)?, original);
    Ok(())
}
