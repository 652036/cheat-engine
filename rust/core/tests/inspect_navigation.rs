use ce_core::{
    ByteMatch, Error, FindOptions, Kind, Pattern, Progress, Snapshot, differences, find_difference,
    find_pattern,
};

#[test]
fn pattern_navigation_supports_overlaps_reverse_wrap_and_cancellation() {
    let image = Snapshot::new(u64::MAX - 3, b"AAAB".to_vec()).unwrap();
    let pattern = Pattern::parse(Kind::Bytes, "41 4?", true).unwrap();
    let progress = Progress::default();
    let find = |offset, backwards, wrap, skip_current| {
        find_pattern(
            &image,
            &pattern,
            FindOptions {
                start: Some(image.base() + offset),
                backwards,
                wrap,
                skip_current,
            },
            &progress,
        )
    };
    let hit = |offset, wrapped| {
        Some(ByteMatch {
            address: image.base() + offset,
            length: 2,
            wrapped,
        })
    };
    assert_eq!(find(0, false, false, false).unwrap(), hit(0, false));
    assert_eq!(find(0, false, false, true).unwrap(), hit(1, false));
    assert_eq!(find(0, true, true, true).unwrap(), hit(2, true));
    assert_eq!(find(3, true, false, false).unwrap(), hit(2, false));
    assert_eq!(find(3, false, false, false).unwrap(), None);
    assert_eq!(find(3, false, true, false).unwrap(), hit(0, true));
    assert_eq!(find(2, false, true, true).unwrap(), hit(0, true));
    progress.cancel();
    assert!(matches!(find(1, false, true, true), Err(Error::Cancelled)));
}

#[test]
fn skip_current_does_not_rediscover_a_unique_match_when_wrapping() {
    let image = Snapshot::new(0x1000, b"123456".to_vec()).unwrap();
    for backwards in [false, true] {
        let options = FindOptions {
            start: Some(0x1002),
            backwards,
            wrap: true,
            skip_current: true,
        };
        for text in ["34", "6123", "1234567"] {
            let pattern = Pattern::parse(Kind::Utf8, text, true).unwrap();
            assert_eq!(
                find_pattern(&image, &pattern, options, &Progress::default()).unwrap(),
                None
            );
        }
        let pattern = Pattern::parse(Kind::Utf8, "34", true).unwrap();
        assert!(
            find_pattern(
                &image,
                &pattern,
                FindOptions {
                    start: Some(0xfff),
                    ..options
                },
                &Progress::default()
            )
            .is_err()
        );
    }
}

#[test]
fn difference_cursor_skips_an_entire_run_and_retains_the_full_count() {
    let before = Snapshot::new(0x1000, vec![0; 8]).unwrap();
    let after = Snapshot::new(0x1000, vec![1, 2, 0, 3, 4, 5, 0, 1]).unwrap();
    let summary = differences(&before, &after, 1).unwrap();
    assert_eq!((summary.total_runs, summary.bytes_changed), (3, 6));
    assert_eq!(summary.runs.len(), 1);
    assert_eq!(summary.runs[0].length, 2);
    let find = |offset, backwards, skip_current| {
        let options = FindOptions {
            start: Some(0x1000_u64 + offset),
            backwards,
            skip_current,
            wrap: true,
        };
        find_difference(&before, &after, options, &Progress::default())
            .unwrap()
            .unwrap()
    };
    assert_eq!(
        find(4, true, false),
        ByteMatch {
            address: 0x1003,
            length: 3,
            wrapped: false
        }
    );
    assert_eq!(
        find(4, false, true),
        ByteMatch {
            address: 0x1007,
            length: 1,
            wrapped: false
        }
    );
    assert_eq!(
        find(4, true, true),
        ByteMatch {
            address: 0x1000,
            length: 2,
            wrapped: false
        }
    );
    assert_eq!(
        find(7, false, true),
        ByteMatch {
            address: 0x1000,
            length: 2,
            wrapped: true
        }
    );
    assert_eq!(
        find(0, true, true),
        ByteMatch {
            address: 0x1007,
            length: 1,
            wrapped: true
        }
    );
    let all = Snapshot::new(0x1000, vec![1; 8]).unwrap();
    let options = FindOptions {
        start: Some(0x1004),
        skip_current: true,
        wrap: true,
        ..Default::default()
    };
    assert_eq!(
        find_difference(&before, &all, options, &Progress::default()).unwrap(),
        None
    );
    let shifted = Snapshot::new(0x1001, vec![1; 8]).unwrap();
    assert!(find_difference(&before, &shifted, options, &Progress::default()).is_err());
    assert!(differences(&before, &all, 100_001).is_err());
    let cancelled = Progress::default();
    cancelled.cancel();
    assert!(matches!(
        find_difference(&before, &all, options, &cancelled),
        Err(Error::Cancelled)
    ));
}
