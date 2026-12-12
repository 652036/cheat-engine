//! Run with cargo run --offline --locked --release -p ce-core --example scan_benchmark
//!
//! Each case uses a deterministic 64 MiB owned snapshot, a warm-up and five
//! measured iterations. Counts, end addresses and row identities are asserted;
//! rank filtering is timed separately because it can reuse entire tiles.
use ce_core::{
    Kind, Mode, Progress, Query, RangeSpec, Result, ResultRows, Search, SearchOptions, Snapshot,
};
use std::hint::black_box;
use std::time::{Duration, Instant};

const MIB: usize = 1024 * 1024;
const SIZE: usize = 64 * MIB;
const BASE: u64 = 0x1001;
const ROUNDS: usize = 5;

fn measure(
    name: &str,
    expected: usize,
    first: usize,
    last: usize,
    scan: impl Fn() -> Result<Search>,
) -> Result<()> {
    black_box(scan()?);
    let mut elapsed = [Duration::ZERO; ROUNDS];
    let mut storage = 0;
    for time in &mut elapsed {
        let start = Instant::now();
        let result = black_box(scan()?);
        *time = start.elapsed();
        assert_eq!(result.len(), expected);
        assert_eq!(result.address(0), Some(BASE + first as u64));
        assert_eq!(result.address(expected - 1), Some(BASE + last as u64));
        assert_eq!(result.address(expected), None);
        storage = result.candidate_bytes();
    }
    elapsed.sort_unstable();
    let median = elapsed[ROUNDS / 2];
    let rate = (SIZE / MIB) as f64 / median.as_secs_f64();
    println!(
        "{name:12} {expected:>9} hits  median {median:.3?}  {rate:>9.1} MiB/s  {storage:>9} candidate bytes"
    );
    Ok(())
}

fn main() -> Result<()> {
    let query = Query {
        kind: Kind::U8,
        value: "127".into(),
        ..Default::default()
    };
    let range = RangeSpec::default();
    for (name, stride) in [("dense", 2), ("sparse", 65536)] {
        let mut bytes = vec![0; SIZE];
        for byte in bytes.iter_mut().step_by(stride) {
            *byte = 127;
        }
        let image = Snapshot::new(BASE, bytes)?;
        let expected = SIZE / stride;
        let search = || Search::first(&image, &query, &range, &Progress::default());
        measure(name, expected, 0, SIZE - stride, search)?;
        if stride == 2 {
            let inverse = SearchOptions {
                inverse: true,
                ..Default::default()
            };
            measure("inverse", expected, 1, SIZE - 1, || {
                Search::first_with_options(&image, &query, &range, &inverse, &Progress::default())
            })?;
            let found = search()?;
            let rows = ResultRows::from(17..expected - 17);
            let start = Instant::now();
            let middle = found.filter_rows(&rows, true, &Progress::default())?;
            let elapsed = start.elapsed();
            assert_eq!(middle.len(), expected - 34);
            for i in (0..middle.len()).step_by(4817) {
                assert_eq!(middle.address(i), Some(BASE + ((i + 17) * stride) as u64));
            }
            println!(
                "rank filter  {:>9} hits  elapsed {elapsed:.3?}  first and last partial tiles",
                middle.len()
            );
        }
        let zeros = Snapshot::new(BASE, vec![0; SIZE])?;
        let initial = Search::first(
            &zeros,
            &Query {
                kind: Kind::U8,
                mode: Mode::Unknown,
                ..Default::default()
            },
            &range,
            &Progress::default(),
        )?;
        let changed = Query {
            kind: Kind::U8,
            mode: Mode::Changed,
            ..Default::default()
        };
        measure(
            &format!("refine-{name}"),
            expected,
            0,
            SIZE - stride,
            || initial.next(&image, &changed, None, &Progress::default()),
        )?;
    }
    Ok(())
}
