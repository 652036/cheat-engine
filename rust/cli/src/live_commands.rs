use crate::offline::typed_patch;
use crate::{FormatArgs, Output, TypeArgs, hex_address, terminal_field};
use anyhow::{Context, Result, bail, ensure};
use ce_core::{Demo, Editor, Error, Kind, LiveClient, LiveHost, LiveState, Patch, parse_address};
use clap::{Args, Subcommand};
use serde_json::{Value, json};
use std::fmt::Write;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

const POLL_INTERVAL: Duration = Duration::from_millis(20);
const LOCK_RETRY: Duration = Duration::from_millis(350);

#[derive(Args)]
pub struct DemoArgs {
    /// 生成 initial.bin、damaged.bin、relocated.bin 和 tutorial.CT
    #[arg(long, required_unless_present = "serve", conflicts_with = "serve")]
    out: Option<PathBuf>,
    /// 在一个新文件中发布练习缓冲区并持续处理编辑请求
    #[arg(long)]
    serve: Option<PathBuf>,
    /// 发布已经受伤的练习快照
    #[arg(long, requires = "serve")]
    start_damaged: bool,
    /// 发布后延迟指定毫秒，将生命值改为 73
    #[arg(long, requires = "serve", conflicts_with = "start_damaged")]
    damage_after_ms: Option<u64>,
    /// 指定主机运行时长（毫秒），默认持续运行
    #[arg(long, requires = "serve", value_parser = clap::value_parser!(u64).range(1..))]
    serve_for_ms: Option<u64>,
}

pub fn demo(args: &DemoArgs, json: bool) -> Result<()> {
    let demo = Demo::new()?;
    if let Some(path) = &args.out {
        demo.write(path)
            .with_context(|| format!("生成练习文件 {}", path.display()))?;
        return Output::new(
            format!("已生成练习文件 {}\n快照基址 {}\n", terminal_field(&path.to_string_lossy()), hex_address(Demo::BASE)),
            json!({
                "directory": path.display().to_string(), "base": Demo::BASE, "base_hex": hex_address(Demo::BASE),
                "files": ["initial.bin", "damaged.bin", "relocated.bin", "tutorial.CT"]
            }),
        ).write(json);
    }
    let path = args.serve.as_ref().context("缺少实时端点路径")?;
    let image = if args.start_damaged {
        demo.damaged()
    } else {
        demo.initial()
    };
    let mut host = LiveHost::create(path, image.clone(), Demo::writable_ranges())
        .with_context(|| format!("发布练习端点 {}", path.display()))?;
    let served = serve_demo(&mut host, path, args, json);
    retry_lock(|| host.retire()).context("结束练习时无法撤销缓冲区的可写范围")?;
    served
}

fn serve_demo(
    host: &mut LiveHost,
    path: &std::path::Path,
    args: &DemoArgs,
    json: bool,
) -> Result<()> {
    let mut info = state_json(host.state());
    info["path"] = json!(path.display().to_string());
    let damage = args.damage_after_ms.map(Duration::from_millis);
    let runtime = args.serve_for_ms.map(Duration::from_millis);
    let start = Instant::now();
    Output::new(
        format!(
            "已发布练习端点 {}\n快照基址 {}，按 Ctrl+C 结束主机。\n",
            terminal_field(&path.to_string_lossy()),
            hex_address(Demo::BASE)
        ),
        info,
    )
    .write(json)?;
    let mut inflicted = false;
    loop {
        let elapsed = start.elapsed();
        if runtime.is_some_and(|duration| elapsed >= duration) {
            return Ok(());
        }
        if !inflicted && damage.is_some_and(|delay| elapsed >= delay) {
            let mut editor = Editor::new(host.state().snapshot.clone());
            editor.apply(vec![Patch {
                address: Demo::HEALTH,
                bytes: Demo::DAMAGED_HEALTH.to_le_bytes().to_vec(),
            }])?;
            match host.publish(editor.image().clone()) {
                Ok(()) => inflicted = true,
                Err(error) if is_busy(&error) => {}
                Err(error) => return Err(error).context("发布生命值变化"),
            }
        }
        match host.poll() {
            Ok(_) => {}
            Err(error) if is_busy(&error) => {}
            Err(error) => return Err(error).context("处理实时编辑"),
        }
        thread::sleep(POLL_INTERVAL);
    }
}

#[derive(Subcommand)]
pub enum LiveCommand {
    /// 读取当前缓冲区版本，可读取指定地址或导出快照
    Read {
        endpoint: PathBuf,
        /// 查看给定地址的值（十六进制地址）
        #[arg(long, value_parser = parse_address)]
        address: Option<u64>,
        /// 读取值的类型
        #[arg(long = "type", requires = "address")]
        kind: Option<Kind>,
        #[command(flatten)]
        formatting: FormatArgs,
        /// 将缓冲区保存为原始字节快照
        #[arg(long)]
        out: Option<PathBuf>,
        /// 允许替换已有输出文件
        #[arg(long, requires = "out")]
        overwrite: bool,
    },
    /// 向主机提交给定地址的修改并查看确认结果
    Edit {
        endpoint: PathBuf,
        /// 写入地址（十六进制）
        #[arg(value_parser = parse_address)]
        address: u64,
        /// 修改后的内容
        #[arg(allow_hyphen_values = true)]
        value: String,
        #[command(flatten)]
        ty: TypeArgs,
        /// 要求缓冲区仍处于该版本，默认使用刚读取的版本
        #[arg(long)]
        generation: Option<u64>,
        /// 等待主机确认的毫秒数，0 表示只提交
        #[arg(long, default_value_t = 2500, value_parser = clap::value_parser!(u64).range(..=30_000))]
        wait_ms: u64,
    },
}

pub fn live(command: &LiveCommand) -> Result<Output> {
    match command {
        LiveCommand::Read {
            endpoint,
            address,
            kind,
            formatting,
            out,
            overwrite,
        } => {
            let (client, state) = LiveClient::connect_snapshot(endpoint)
                .with_context(|| format!("连接实时端点 {}", endpoint.display()))?;
            let mut info = state_json(&state);
            let writable = client.can_submit() && !state.writable.is_empty();
            info["can_submit"] = json!(writable);
            let mut plain = format!(
                "缓冲区版本 {} · 基址 {} · {} 字节\n",
                state.generation,
                hex_address(state.snapshot.base()),
                state.snapshot.len()
            );
            if !writable {
                writeln!(plain, "当前缓冲区为只读。")?;
            }
            for range in &state.writable {
                writeln!(
                    plain,
                    "可写范围 {}，{} 字节",
                    hex_address(range.address),
                    range.len
                )?;
            }
            if let Some(receipt) = state.receipt {
                writeln!(
                    plain,
                    "最近请求 {}：{}",
                    receipt.request_id,
                    if receipt.accepted {
                        "已接受"
                    } else {
                        "已拒绝"
                    }
                )?;
            }
            if let Some(address) = address {
                let ty = formatting.value_type(kind.unwrap_or(Kind::U32))?;
                let value =
                    ty.format(state.snapshot.read(*address, ty.width())?, formatting.hex)?;
                writeln!(
                    plain,
                    "{}  {}",
                    hex_address(*address),
                    terminal_field(&value)
                )?;
                info["address"] = json!(address);
                info["value"] = json!(value);
                info["type"] = json!(ty.kind().to_string());
            }
            if let Some(path) = out {
                ensure!(
                    !ce_core::same_destination(path, endpoint)?,
                    "不能将快照写入协作缓冲区文件"
                );
                state
                    .snapshot
                    .save(path, *overwrite)
                    .with_context(|| format!("保存快照 {}", path.display()))?;
                writeln!(
                    plain,
                    "已保存快照 {}",
                    terminal_field(&path.to_string_lossy())
                )?;
                info["path"] = json!(path.display().to_string());
            }
            Ok(Output::new(plain, info))
        }
        LiveCommand::Edit {
            endpoint,
            address,
            value,
            ty,
            generation,
            wait_ms,
        } => {
            let (client, state) = LiveClient::connect_snapshot(endpoint)
                .with_context(|| format!("连接实时端点 {}", endpoint.display()))?;
            let expected = generation.unwrap_or(state.generation);
            ensure!(
                expected == state.generation,
                "实时缓冲区版本已变化，当前为 {}，预期为 {expected}",
                state.generation
            );
            let patch = typed_patch(
                &state.snapshot,
                *address,
                ty.formatting.value_type(ty.kind)?,
                ty.formatting.hex,
                value,
            )?;
            let request_id = retry_lock(|| client.submit(expected, std::slice::from_ref(&patch)))?;
            if *wait_ms == 0 {
                return Ok(Output::new(
                    format!("已提交请求 {request_id}，等待主机处理。\n"),
                    json!({"request_id": request_id, "generation": expected, "accepted": null}),
                ));
            }
            let updated = wait_receipt(&client, request_id, Duration::from_millis(*wait_ms))?;
            Ok(Output::new(
                format!(
                    "主机已接受请求 {request_id}，缓冲区版本 {}。\n",
                    updated.generation
                ),
                json!({"request_id": request_id, "generation": updated.generation, "accepted": true}),
            ))
        }
    }
}

fn state_json(state: &LiveState) -> Value {
    json!({
        "generation": state.generation, "base": state.snapshot.base(), "length": state.snapshot.len(),
        "writable": state.writable.iter().map(|range| json!({"address": range.address, "length": range.len})).collect::<Vec<_>>(),
        "receipt": state.receipt.map(|receipt| json!({"request_id": receipt.request_id, "accepted": receipt.accepted})),
    })
}

fn is_busy(error: &Error) -> bool {
    matches!(error, Error::Io(error) if error.kind() == ErrorKind::WouldBlock)
}

fn retry_lock<T>(mut operation: impl FnMut() -> ce_core::Result<T>) -> ce_core::Result<T> {
    let start = Instant::now();
    loop {
        match operation() {
            Err(error) if is_busy(&error) && start.elapsed() < LOCK_RETRY => {
                thread::sleep(POLL_INTERVAL);
            }
            result => return result,
        }
    }
}

fn wait_receipt(client: &LiveClient, request: u64, timeout: Duration) -> Result<LiveState> {
    let start = Instant::now();
    loop {
        match client.read() {
            Ok(state) => {
                if let Some(receipt) = state.receipt {
                    if receipt.request_id == request {
                        ensure!(
                            receipt.accepted,
                            "主机已拒绝请求 {request}，请刷新缓冲区再试"
                        );
                        return Ok(state);
                    }
                    ensure!(
                        receipt.request_id < request,
                        "主机已处理更新的请求，无法确认请求 {request}"
                    );
                }
            }
            Err(error) if is_busy(&error) => {}
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("请求 {request} 已提交，读取确认时出错"));
            }
        }
        let remaining = timeout.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            bail!("请求 {request} 已提交，等待主机确认超时。可以用 live read 查看最新回执");
        }
        thread::sleep(POLL_INTERVAL.min(remaining));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ce_core::{LiveRange, Snapshot};

    #[test]
    fn a_newer_receipt_cannot_confirm_an_earlier_edit() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("receipts.ce-debug");
        let snapshot = Snapshot::new(0x1000, vec![0]).unwrap();
        let ranges = vec![LiveRange {
            address: 0x1000,
            len: 1,
        }];
        let mut host = LiveHost::create(&path, snapshot, ranges).unwrap();
        let first = LiveClient::connect(&path).unwrap();
        let second = LiveClient::connect(&path).unwrap();
        let patch = |byte| Patch {
            address: 0x1000,
            bytes: vec![byte],
        };
        let earlier = first.submit(1, &[patch(1)]).unwrap();
        assert!(host.poll().unwrap().unwrap().accepted);
        let later = second.submit(2, &[patch(2)]).unwrap();
        assert!(host.poll().unwrap().unwrap().accepted);
        let error = wait_receipt(&first, earlier, Duration::ZERO).unwrap_err();
        assert!(error.to_string().contains("无法确认"));
        assert_eq!(
            wait_receipt(&second, later, Duration::ZERO)
                .unwrap()
                .snapshot
                .bytes(),
            &[2]
        );
        assert!(host.poll().unwrap().is_none());
    }
}
