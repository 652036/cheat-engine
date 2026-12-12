mod debugger;
mod extensions;
mod imports;
mod inspect;
mod live_commands;
mod offline;
mod records;

use anyhow::{Context, Result, ensure};
use ce_core::{Kind, Snapshot, ValueType, parse_address};
use clap::{Args, Parser, Subcommand};
use serde_json::{Value, json};
use std::borrow::Cow;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    version,
    about = "CE Rust 快照调试工具",
    disable_help_subcommand = true
)]
struct Cli {
    /// 以 JSON 输出结果
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// 核对并迁移原版 CE 的指针结果与已保存扫描
    Import {
        #[command(subcommand)]
        command: imports::ImportCommand,
    },
    /// 管理主动发布的协作调试目标，检查断点与跟踪记录
    Debug {
        #[command(subcommand)]
        command: debugger::DebugCommand,
    },
    /// 生成可重复使用的练习快照，或发布练习缓冲区
    Demo(live_commands::DemoArgs),
    /// 离线 Lua 5.4 脚本预览，修改仅可另存新文件
    Lua(extensions::LuaArgs),
    /// 安装、审核或运行离线数据插件
    Plugin(extensions::PluginArgs),
    /// 扫描一份快照，可以继续用多份快照筛选
    Scan(offline::ScanArgs),
    /// 查看原始字节或按类型读取值
    Dump(offline::DumpArgs),
    /// 修改快照中的一个值并保存
    Edit(offline::EditArgs),
    /// 读取、修改和导出 CT 地址表的受支持条目
    Table {
        #[command(subcommand)]
        command: offline::TableCommand,
    },
    /// 比较快照和检查转储内容
    Inspect {
        #[command(subcommand)]
        command: inspect::InspectCommand,
    },
    /// 管理地址表记录、分组和多条编辑
    Records {
        #[command(subcommand)]
        command: records::RecordCommand,
    },
    /// 在离线快照中搜索指针链并复核结果
    Pointers(offline::PointerArgs),
    /// 读取或修改主机显式发布的实时缓冲区
    Live {
        #[command(subcommand)]
        command: live_commands::LiveCommand,
    },
    /// 检查可执行文件、x86 指令或结构字段
    Analyze {
        #[command(subcommand)]
        command: offline::AnalyzeCommand,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match execute(&cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            if cli.json {
                eprintln!("{}", json!({"error": format!("{error:#}")}));
            } else {
                eprintln!("错误：{}", terminal_field(&format!("{error:#}")));
            }
            ExitCode::FAILURE
        }
    }
}

fn execute(cli: &Cli) -> Result<()> {
    let output = match &cli.command {
        Command::Import { command } => imports::run(command)?,
        Command::Debug { command } => return debugger::run(command, cli.json),
        Command::Lua(args) => extensions::lua(args)?,
        Command::Plugin(args) => extensions::plugin(args)?,
        Command::Inspect { command } => inspect::run(command)?,
        Command::Records { command } => records::run(command)?,
        Command::Demo(args) => return live_commands::demo(args, cli.json),
        Command::Scan(args) => offline::scan(args)?,
        Command::Dump(args) => offline::dump(args)?,
        Command::Edit(args) => offline::edit(args)?,
        Command::Table { command } => offline::table(command)?,
        Command::Pointers(args) => offline::pointers(args)?,
        Command::Live { command } => live_commands::live(command)?,
        Command::Analyze { command } => offline::analyze(command)?,
    };
    output.write(cli.json)
}

#[derive(Args)]
struct ImageArgs {
    /// 原始快照文件
    input: PathBuf,
    /// 快照基址（十六进制）
    #[arg(long, default_value = "0", value_parser = parse_address)]
    base: u64,
}

impl ImageArgs {
    fn load(&self) -> Result<Snapshot> {
        load(&self.input, self.base)
    }
}

fn load(path: &std::path::Path, base: u64) -> Result<Snapshot> {
    Snapshot::load(path, base).with_context(|| format!("读取快照 {}", path.display()))
}

#[derive(Args)]
struct TypeArgs {
    /// 数据类型，如 u32、i64、f32、utf8、utf16、bytes、bits、u16be、i32le:2、f64be
    #[arg(long = "type", value_name = "类型", default_value = "u32")]
    kind: Kind,
    #[command(flatten)]
    formatting: FormatArgs,
}

#[derive(Args)]
struct FormatArgs {
    /// 文本编码单元数、字节数或位数
    #[arg(long)]
    len: Option<usize>,
    /// 位字段从首字节的第几位开始（0–7）
    #[arg(long, default_value_t = 0, value_parser = clap::value_parser!(u8).range(..=7))]
    bit_start: u8,
    /// 用十六进制读写整数
    #[arg(long)]
    hex: bool,
}

impl FormatArgs {
    fn value_type(&self, kind: Kind) -> Result<ValueType> {
        let width = self.len.unwrap_or_default();
        ensure!(
            kind == Kind::Bits || self.bit_start == 0,
            "--bit-start 只适用于 bits 类型"
        );
        if kind == Kind::Bits {
            Ok(ValueType::bits(self.bit_start, width)?)
        } else {
            Ok(ValueType::new(kind, width)?)
        }
    }
}

struct Output {
    plain: String,
    json: Value,
}

impl Output {
    fn new(plain: String, json: Value) -> Self {
        Self { plain, json }
    }

    fn write(self, json: bool) -> Result<()> {
        let mut stdout = io::stdout().lock();
        if json {
            serde_json::to_writer_pretty(&mut stdout, &self.json)?;
            writeln!(stdout)?;
        } else {
            stdout.write_all(self.plain.as_bytes())?;
        }
        stdout.flush()?;
        Ok(())
    }
}

fn hex_address(address: u64) -> String {
    format!("0x{address:X}")
}

fn terminal_field(text: &str) -> Cow<'_, str> {
    if !text.chars().any(char::is_control) {
        return Cow::Borrowed(text);
    }
    let mut visible = String::with_capacity(text.len());
    for character in text.chars() {
        if character.is_control() {
            visible.extend(character.escape_default());
        } else {
            visible.push(character);
        }
    }
    Cow::Owned(visible)
}
