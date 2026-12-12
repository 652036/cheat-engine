//! 把应用自行创建的四字节 Debug 缓冲区发布给 CE Rust。

use anyhow::{Context, Result};
use ce_core::{Error, LiveHost, LiveRange, Snapshot};
use std::io::ErrorKind;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

fn main() -> Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .context("请提供新的本地端点文件路径")?;
    let base = 0x2000;
    let image = Snapshot::new(base, 100_u32.to_le_bytes().to_vec())?;
    let mut host = LiveHost::create(
        &path,
        image,
        vec![LiveRange {
            address: base,
            len: 4,
        }],
    )?;
    println!("已发布 {}，按 Ctrl+C 结束主机。", path.display());
    loop {
        match host.poll() {
            Ok(Some(receipt)) if receipt.accepted => {
                let bytes = host.state().snapshot.read(base, 4)?.try_into()?;
                let value = u32::from_le_bytes(bytes);
                println!("已接受请求 {}，调试值为 {value}", receipt.request_id);
            }
            Ok(_) => {}
            Err(Error::Io(error)) if error.kind() == ErrorKind::WouldBlock => {}
            Err(error) => return Err(error.into()),
        }
        thread::sleep(Duration::from_millis(25));
    }
}
