//! `cargo run --offline --locked --release -p ce-core --example scan_benchmark`
//!
//! 基准使用 64 MiB 的本地快照。精确搜索 U8 数值 127。
//! 密集快照每 2 字节命中一次，稀疏快照每 65,536 字节命中一次。
//! 每种情况先预热一次，再报告五轮扫描中位数和以 MiB/s 计的吞吐量。

use std::hint::black_box;
use std::time::{Duration, Instant};

use ce_core::{Kind, Mode, Progress, Query, RangeSpec, Scan, Snapshot};

const MIB: usize = 1024 * 1024;
const SIZE: usize = 64 * MIB;
const ROUNDS: usize = 5;

fn main() -> ce_core::Result<()> {
    let query = Query {
        kind: Kind::U8,
        mode: Mode::Exact,
        value: "127".into(),
        ..Query::default()
    };
    let scenarios = [("dense", 2), ("sparse", 65536)];
    for (scenario, stride) in scenarios {
        let mut bytes = vec![0; SIZE];
        for byte in bytes.iter_mut().step_by(stride) {
            *byte = 127;
        }
        let image = Snapshot::new(0x1001, bytes)?;
        let expected = SIZE / stride;
        let search = || Scan::first(&image, &query, &RangeSpec::default(), &Progress::default());
        black_box(search()?);
        let mut elapsed = [Duration::ZERO; ROUNDS];
        for time in &mut elapsed {
            let start = Instant::now();
            let scan = black_box(search()?);
            *time = start.elapsed();
            assert_eq!(scan.len(), expected);
            assert_eq!(
                scan.address(expected - 1),
                Some(0x1001 + (SIZE - stride) as u64)
            );
        }
        elapsed.sort_unstable();
        let median = elapsed[ROUNDS / 2];
        let rate = (SIZE / MIB) as f64 / median.as_secs_f64();
        println!("{scenario:6}  {expected:>9} hits  median {median:.3?}  {rate:>9.1} MiB/s");
    }
    Ok(())
}
