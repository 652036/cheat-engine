//! A standalone Rust program that volunteers only its two counters and a
//! two-frame source stack. It does not expose writable data or start a listener.
use anyhow::{Context, Result};
use ce_core::debugger::{Checkpoint, DebugHost, Frame, HostOptions};
use std::path::PathBuf;

#[track_caller]
fn frame(function: &str) -> Result<Frame> {
    Ok(Frame::here(function).with_source(include_str!("publish_debug.rs"), 3, 7)?)
}

fn add(host: &mut DebugHost, total: &mut u64, turn: u64, caller: Frame) -> Result<()> {
    host.wait_at(
        Checkpoint::new("add", frame("add")?)
            .caller(caller)
            .variable("turn", turn)
            .variable("total", *total),
    )?;
    *total += turn;
    Ok(())
}

fn main() -> Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .context("请提供新的本地 .cedbg 端点文件路径")?;
    let options = HostOptions {
        pause_on_entry: true,
        interval_ms: Some(250),
        ..HostOptions::new("求和示例")
    };
    let mut host = DebugHost::publish(&path, options, None)?;
    println!("已发布 {}，可在 CE Rust 调试器中打开。", path.display());
    let mut total = 0_u64;
    for turn in 1_u64..=20 {
        host.wait_at(
            Checkpoint::new("loop", frame("main")?)
                .variable("turn", turn)
                .variable("total", total),
        )?;
        add(&mut host, &mut total, turn, frame("main")?)?;
    }
    host.wait_at(Checkpoint::new("done", frame("main")?).variable("total", total))?;
    host.finish()?;
    println!("求和完成，结果为 {total}。");
    Ok(())
}
