use ce_core::{
    DumpFile, DumpKind, DumpScanOptions, DumpScanProgress, Error, Kind, MAX_SNAPSHOT_LEN, Query,
    Snapshot, differences,
};
use std::{
    fs,
    io::{Seek, SeekFrom, Write},
};

fn u16_at(image: &mut [u8], at: usize, value: u16) {
    image[at..at + 2].copy_from_slice(&value.to_le_bytes());
}
fn u32_at(image: &mut [u8], at: usize, value: u32) {
    image[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
fn u64_at(image: &mut [u8], at: usize, value: u64) {
    image[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

/// Two non-adjacent virtual regions with discontiguous 32-bit stream offsets.
fn minidump(wide: bool) -> Vec<u8> {
    let mut bytes = vec![0u8; 144];
    bytes[0..4].copy_from_slice(b"MDMP");
    u32_at(&mut bytes, 4, 0x6aa7_a793);
    u32_at(&mut bytes, 8, 2);
    u32_at(&mut bytes, 12, 32);
    // A valid unrelated stream must be ignored.
    u32_at(&mut bytes, 32, 11);
    u32_at(&mut bytes, 36, 4);
    u32_at(&mut bytes, 40, 56);
    u32_at(&mut bytes, 44, if wide { 9 } else { 5 });
    u32_at(&mut bytes, 48, if wide { 48 } else { 36 });
    u32_at(&mut bytes, 52, 64);
    u32_at(&mut bytes, 64, 2);
    let first = if wide { 80 } else { 68 };
    u64_at(&mut bytes, first, 0x0000_0002_1000_2000);
    u32_at(&mut bytes, first + 8, 4);
    u64_at(&mut bytes, first + 16, u64::MAX - 3);
    u32_at(&mut bytes, first + 24, 4);
    if wide {
        u64_at(&mut bytes, 72, 128);
    } else {
        u32_at(&mut bytes, first + 12, 128);
        u32_at(&mut bytes, first + 28, 140);
    }
    bytes[128..132].copy_from_slice(&100u32.to_le_bytes());
    let last = if wide { 132 } else { 140 };
    bytes[last..last + 4].copy_from_slice(&[0x80, 0xFF, 0x20, 0x5F]);
    bytes
}

fn elf(wide: bool) -> Vec<u8> {
    let mut bytes = vec![0u8; 264];
    bytes[0..7].copy_from_slice(&[0x7F, b'E', b'L', b'F', if wide { 2 } else { 1 }, 1, 1]);
    u16_at(&mut bytes, 16, 4);
    u16_at(&mut bytes, 18, if wide { 62 } else { 3 });
    u32_at(&mut bytes, 20, 1);
    u32_at(&mut bytes, if wide { 32 } else { 28 }, 64);
    let size_at = if wide { 52 } else { 40 };
    let stride = if wide { 56 } else { 32 };
    u16_at(&mut bytes, size_at, if wide { 64 } else { 52 });
    u16_at(&mut bytes, size_at + 2, stride);
    u16_at(&mut bytes, size_at + 4, 3);
    u32_at(&mut bytes, 64, 4); // PT_NOTE, ignored.
    for (i, len) in [8, 0].into_iter().enumerate() {
        let p = 64 + (i + 1) * usize::from(stride);
        u32_at(&mut bytes, p, 1);
        if wide {
            u32_at(&mut bytes, p + 4, 6);
            u64_at(&mut bytes, p + 8, 256);
            u64_at(
                &mut bytes,
                p + 16,
                0x0000_0002_1000_2000 + (i as u64) * 0x1000,
            );
            u64_at(&mut bytes, p + 32, len);
            u64_at(&mut bytes, p + 40, 4096);
        } else {
            u32_at(&mut bytes, p + 4, 256);
            u32_at(&mut bytes, p + 8, 0x1000_2000 + i as u32 * 0x1000);
            u32_at(&mut bytes, p + 16, len as u32);
            u32_at(&mut bytes, p + 20, 4096);
            u32_at(&mut bytes, p + 24, 6);
        }
    }
    bytes[256..].copy_from_slice(b"sample\0\0");
    bytes
}

fn index(bytes: &[u8]) -> (tempfile::NamedTempFile, ce_core::Result<DumpFile>) {
    let file = tempfile::NamedTempFile::new().unwrap();
    fs::write(file.path(), bytes).unwrap();
    let dump = DumpFile::open(file.path());
    (file, dump)
}

#[test]
fn minidump_lists_preserve_directory_order_gaps_and_last_address() {
    for wide in [false, true] {
        let (_file, dump) = index(&minidump(wide));
        let dump = dump.unwrap();
        assert_eq!(dump.kind(), DumpKind::Minidump);
        assert_eq!(dump.regions().len(), 2);
        assert_eq!(dump.regions()[0].base, 0x0000_0002_1000_2000);
        assert_eq!(dump.region(0).unwrap().bytes(), &100u32.to_le_bytes());
        let second = dump.range(1, 2, 2).unwrap();
        assert_eq!(second.base(), u64::MAX - 1);
        assert_eq!(second.last(), u64::MAX);
        assert_eq!(second.bytes(), &[0x20, 0x5F]);
        assert!(dump.region(2).is_err());
        assert!(dump.range(1, 4, 1).is_err());
        assert!(dump.range(0, 3, 2).is_err());
        assert!(dump.range(0, u64::MAX, 2).is_err());
        assert!(dump.range(0, 0, 0).is_err());
    }
}

#[test]
fn elf_reports_only_present_bytes_and_skips_empty_loads() {
    for wide in [false, true] {
        let (_file, dump) = index(&elf(wide));
        let dump = dump.unwrap();
        assert_eq!(
            dump.kind(),
            if wide {
                DumpKind::Elf64
            } else {
                DumpKind::Elf32
            }
        );
        assert_eq!(dump.regions().len(), 1);
        let region = dump.regions()[0];
        assert_eq!(region.len, 8);
        assert_eq!(region.mapped_len, 4096);
        assert_eq!(region.protection(), "rw-");
        assert_eq!(dump.region(0).unwrap().bytes(), b"sample\0\0");
        assert!(dump.range(0, 0, 9).is_err());
        assert_eq!(
            region.base,
            if wide {
                0x0000_0002_1000_2000
            } else {
                0x1000_2000
            }
        );
    }
}

#[test]
fn malformed_headers_counts_ranges_and_modified_files_are_rejected() {
    for image in [minidump(false), minidump(true), elf(false), elf(true)] {
        let file = tempfile::NamedTempFile::new().unwrap();
        for size in [0, 1, 4, 6, 16, 31, 32, 40, 48, 52, 56, 62, 64, 90, 104, 130] {
            fs::write(file.path(), &image[..size]).unwrap();
            assert!(
                DumpFile::open(file.path()).is_err(),
                "accepted prefix of length {size}"
            );
        }
        fs::write(file.path(), &image).unwrap();
        let dump = DumpFile::open(file.path()).unwrap();
        file.as_file().set_len(100).unwrap();
        assert!(dump.region(0).is_err());
    }
    for (at, value) in [
        (4, 7),
        (8, u32::MAX),
        (12, u32::MAX),
        (48, 1),
        (64, 65_537),
        (88, u32::MAX),
        (104, 8),
    ] {
        let mut data = minidump(true);
        u32_at(&mut data, at, value);
        assert!(index(&data).1.is_err(), "accepted bad directory word {at}");
    }
    for (at, value) in [
        (5, 2),
        (16, 2),
        (52, 1),
        (54, 1),
        (56, 0),
        (56, 0xffff),
        (120 + 32, 9),
        (120 + 40, 7),
    ] {
        let mut data = elf(true);
        u16_at(&mut data, at, value);
        assert!(index(&data).1.is_err(), "accepted bad ELF word {at}");
    }
    let mut data = elf(false);
    u32_at(&mut data, 96 + 8, u32::MAX - 2);
    assert!(index(&data).1.is_err());
    let mut data = minidump(true);
    u64_at(&mut data, 72, u64::MAX - 1);
    assert!(index(&data).1.is_err());
}

#[test]
fn sparse_giant_dump_is_indexed_without_materializing_unselected_data() {
    let mut data = minidump(true);
    u32_at(&mut data, 64, 1);
    u64_at(&mut data, 88, MAX_SNAPSHOT_LEN as u64 + 4);
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(&data).unwrap();
    file.seek(SeekFrom::Start(MAX_SNAPSHOT_LEN as u64 + 128))
        .unwrap();
    file.write_all(b"tail").unwrap();
    let dump = DumpFile::open(file.path()).unwrap();
    assert!(dump.region(0).is_err());
    let tail = dump.range(0, MAX_SNAPSHOT_LEN as u64, 4).unwrap();
    assert_eq!(tail.bytes(), b"tail");
    assert_eq!(tail.base(), 0x0000_0002_1000_2000 + MAX_SNAPSHOT_LEN as u64);
    let query = Query {
        kind: Kind::Utf8,
        value: "tail".into(),
        ..Default::default()
    };
    let options = DumpScanOptions {
        start: Some(tail.base() - 4),
        ..Default::default()
    };
    let result = dump
        .scan(&query, &options, &DumpScanProgress::default())
        .unwrap();
    assert_eq!(result.count, 1);
    assert_eq!(result.hits[0].address, tail.base());
    let window = dump.hit_snapshot(&result.hits[0], 4, 4096).unwrap();
    assert_eq!(window.last(), tail.last());
    assert_eq!(window.len(), 4096);
    assert_eq!(window.read(tail.base(), 4).unwrap(), b"tail");
}

#[test]
fn differences_count_all_runs_but_limit_output_and_validate_layout() {
    let a = Snapshot::new(u64::MAX - 5, vec![0; 6]).unwrap();
    let b = Snapshot::new(a.base(), vec![1, 2, 0, 1, 0, 2]).unwrap();
    let diff = differences(&a, &b, 2).unwrap();
    assert_eq!(diff.total_runs, 3);
    assert_eq!(diff.bytes_changed, 4);
    assert_eq!(diff.runs[0].length, 2);
    assert_eq!(diff.runs[1].address, a.base() + 3);
    assert_eq!(
        differences(&a, &b, 3).unwrap().runs.last().unwrap().address,
        u64::MAX
    );
    assert!(differences(&a, &b, 0).unwrap().runs.is_empty());
    assert!(differences(&a, &Snapshot::new(1, vec![0; 6]).unwrap(), 32).is_err());
    assert!(differences(&a, &b, usize::MAX).is_err());
}

fn query(kind: Kind, text: &str) -> Query {
    Query {
        kind,
        value: text.into(),
        ..Default::default()
    }
}

#[test]
fn dump_scan_sees_each_start_crossing_a_block_boundary_once_and_never_spans_regions() {
    const BLOCK: usize = 2 * 1024 * 1024;
    let mut data = minidump(true);
    let length = BLOCK + 20;
    data.resize(128 + length + 4, 0);
    u64_at(&mut data, 80, 0x1003);
    u64_at(&mut data, 88, length as u64);
    let edge = 128 + BLOCK;
    data[edge - 2..edge + 3].copy_from_slice(b"AAAAA");
    data[128 + length - 3..].copy_from_slice(b"1234567");
    let (_file, dump) = index(&data);
    let dump = dump.unwrap();
    let progress = DumpScanProgress::default();
    let options = DumpScanOptions {
        limit: 2,
        ..Default::default()
    };
    let result = dump
        .scan(&query(Kind::Utf8, "AAA"), &options, &progress)
        .unwrap();
    assert_eq!(result.count, 3);
    assert_eq!(result.hits.len(), 2);
    assert!(result.truncated);
    assert_eq!(result.hits[0].offset, (BLOCK - 2) as u64);
    assert_eq!(result.hits[1].offset, (BLOCK - 1) as u64);
    assert_eq!(progress.fraction(), 1.0);
    let options = DumpScanOptions {
        start: Some(0x1003 + length as u64 - 6),
        ..Default::default()
    };
    let no_bridge = dump
        .scan(
            &query(Kind::Utf8, "12345"),
            &options,
            &DumpScanProgress::default(),
        )
        .unwrap();
    assert_eq!(no_bridge.count, 0);
    let last = dump
        .scan(
            &query(Kind::Bytes, "34 3? 36 37"),
            &options,
            &DumpScanProgress::default(),
        )
        .unwrap();
    assert_eq!(last.count, 1);
    assert_eq!(last.hits[0].address, u64::MAX - 3);
    assert_eq!(last.hits[0].region, 1);
    assert_eq!(
        dump.hit_snapshot(&last.hits[0], 4, 4).unwrap().bytes(),
        b"4567"
    );
    assert!(dump.hit_snapshot(&last.hits[0], 4, 3).is_err());
}

#[test]
fn alignment_and_inclusive_bounds_use_virtual_addresses_not_file_offsets() {
    let mut data = minidump(true);
    u64_at(&mut data, 80, 0x1001);
    for byte in &mut data[128..136] {
        *byte = 0x41;
    }
    let (_file, dump) = index(&data);
    let dump = dump.unwrap();
    let scan = |options: DumpScanOptions| {
        dump.scan(
            &query(Kind::Utf8, "AA"),
            &options,
            &DumpScanProgress::default(),
        )
        .unwrap()
    };
    let aligned = scan(DumpScanOptions {
        alignment: 2,
        ..Default::default()
    });
    assert_eq!(aligned.count, 3);
    assert_eq!(aligned.hits[0].address, 0x1002);
    assert_eq!(aligned.hits[0].offset, 1);
    assert_eq!(aligned.hits[1].address, u64::MAX - 3);
    assert_eq!(aligned.hits[2].address, u64::MAX - 1);
    let bounded = scan(DumpScanOptions {
        start: Some(0x1002),
        end: Some(0x1003),
        ..Default::default()
    });
    assert_eq!(bounded.count, 1);
    assert_eq!(bounded.regions_scanned, 1);
    let selected = scan(DumpScanOptions {
        regions: vec![1, 1],
        limit: 0,
        ..Default::default()
    });
    assert_eq!(selected.count, 3);
    assert!(selected.hits.is_empty());
    assert!(selected.truncated);
    let full = scan(DumpScanOptions {
        regions: vec![1, 0, 1],
        ..Default::default()
    });
    assert_eq!(full.count, 6);
    assert_eq!(full.hits[0].region, 0);
    assert_eq!(full.hits[5].region, 1);
}

#[test]
fn dump_scan_rejects_bad_options_cancellation_and_source_changes() {
    let (file, dump) = index(&minidump(false));
    let dump = dump.unwrap();
    let query = query(Kind::U32, "100");
    let scan = |options: DumpScanOptions| dump.scan(&query, &options, &DumpScanProgress::default());
    assert_eq!(scan(Default::default()).unwrap().hits[0].value, "100");
    for options in [
        DumpScanOptions {
            alignment: 0,
            ..Default::default()
        },
        DumpScanOptions {
            regions: vec![2],
            ..Default::default()
        },
        DumpScanOptions {
            start: Some(10),
            end: Some(9),
            ..Default::default()
        },
        DumpScanOptions {
            limit: 100001,
            ..Default::default()
        },
    ] {
        assert!(scan(options).is_err());
    }
    let progress = DumpScanProgress::default();
    progress.cancel();
    assert!(matches!(
        dump.scan(&query, &DumpScanOptions::default(), &progress),
        Err(Error::Cancelled)
    ));
    file.as_file().set_len(128).unwrap();
    assert!(scan(Default::default()).is_err());
}

#[test]
fn elf_core_search_respects_unbacked_memory_and_case_insensitive_text() {
    for wide in [false, true] {
        let (_file, dump) = index(&elf(wide));
        let dump = dump.unwrap();
        let mut text = query(Kind::Utf8, "SAMPLE");
        text.case_sensitive = false;
        let result = dump
            .scan(&text, &Default::default(), &DumpScanProgress::default())
            .unwrap();
        assert_eq!(result.count, 1);
        assert_eq!(result.hits[0].value, "sample");
        assert_eq!(result.hits[0].address, dump.regions()[0].base);
        let missing = dump
            .scan(
                &query(Kind::Bytes, "00 00 00"),
                &Default::default(),
                &DumpScanProgress::default(),
            )
            .unwrap();
        assert_eq!(missing.count, 0);
    }
}
