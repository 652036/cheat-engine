//! Explicit Lua runs over regular snapshot files only. No script path is read
//! from an imported address table or a plugin manifest.

use super::{ImageArgs, Output, hex_address, terminal_field};
use anyhow::{Context, Result, ensure};
use ce_core::{
    Editor, Table,
    extensions::{
        Access, InstallResult, Manifest, Registry, ScriptContext, ScriptControl,
        default_registry_dir, load_script, run_script,
    },
    parse_address,
};
use clap::{Args, Subcommand};
use serde_json::json;
use std::{fmt::Write as _, path::PathBuf};

#[derive(Args)]
pub(super) struct LuaArgs {
    /// 用户选择的 UTF-8 Lua 文本文件
    script: PathBuf,
    /// 禁止脚本提出修改
    #[arg(long)]
    read_only: bool,
    #[command(flatten)]
    input: RunArgs,
}

#[derive(Args)]
struct RunArgs {
    #[command(flatten)]
    image: ImageArgs,
    /// 用作只读记录源的 CT 数据，不执行其中的代码
    #[arg(long)]
    table: Option<PathBuf>,
    /// 指针宽度（字节），取 4 或 8
    #[arg(long, default_value_t = 8)]
    pointer_width: usize,
    /// 给定模块名和基址，例如 app.bin=10000000，可多次指定
    #[arg(long, value_name = "NAME=HEX")]
    module: Vec<String>,
    /// 将预览修改写入新文件，拒绝覆盖；省略时不写入
    #[arg(long)]
    out: Option<PathBuf>,
}

#[derive(Args)]
pub(super) struct PluginArgs {
    /// 可选的独立插件存储目录
    #[arg(long, global = true)]
    dir: Option<PathBuf>,
    #[command(subcommand)]
    command: PluginCommand,
}

#[derive(Subcommand)]
enum PluginCommand {
    /// 列出插件和启用状态
    List,
    /// 只显示指定插件的说明、权限和源码
    Show { id: String },
    /// 仅检查插件包格式和语法，不安装或执行
    Check { manifest: PathBuf },
    /// 将 Lua 源文件和元数据打包成单文件插件
    Pack {
        script: PathBuf,
        #[arg(long)]
        id: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        description: String,
        #[arg(long, default_value = "1.0.0")]
        plugin_version: String,
        /// 插件可提出待审核修改，默认只读
        #[arg(long)]
        preview: bool,
        #[arg(long)]
        out: PathBuf,
    },
    /// 安装单文件插件，首次安装或替换后默认禁用
    Install {
        manifest: PathBuf,
        /// 允许替换同 ID 的旧内容
        #[arg(long)]
        replace: bool,
    },
    /// 启用指定插件，不执行
    Enable { id: String },
    /// 禁用指定插件
    Disable { id: String },
    /// 从插件库移除已注册内容，保留原始清单
    Remove { id: String },
    /// 在指定快照上执行已启用的插件
    Run {
        id: String,
        #[command(flatten)]
        input: RunArgs,
    },
}

pub(super) fn lua(args: &LuaArgs) -> Result<Output> {
    let source =
        load_script(&args.script).with_context(|| format!("读取脚本 {}", args.script.display()))?;
    let access = if args.read_only {
        Access::Inspect
    } else {
        Access::Preview
    };
    execute(&args.input, &source, access, None)
}

pub(super) fn plugin(args: &PluginArgs) -> Result<Output> {
    match &args.command {
        PluginCommand::Pack {
            script,
            id,
            name,
            description,
            plugin_version,
            preview,
            out,
        } => {
            let item = Manifest {
                format: 1,
                id: id.clone(),
                name: name.clone(),
                description: description.clone(),
                version: plugin_version.clone(),
                access: if *preview {
                    Access::Preview
                } else {
                    Access::Inspect
                },
                source: load_script(script)?,
            };
            item.save(out, false)?;
            return Ok(Output::new(
                format!(
                    "已打包 {} 到 {}\n",
                    item.id,
                    terminal_field(&out.to_string_lossy())
                ),
                json!({"id":item.id,"path":out.to_string_lossy(),"access":item.access}),
            ));
        }
        PluginCommand::Check { manifest } => {
            let item = Manifest::load(manifest)?;
            return Ok(Output::new(
                format!(
                    "{} {} {} · 格式与语法通过\n",
                    item.id,
                    item.version,
                    item.access.label()
                ),
                json!({"valid":true,"manifest":item}),
            ));
        }
        _ => (),
    }
    let dir = args
        .dir
        .clone()
        .or_else(default_registry_dir)
        .context("无法确定插件存储目录，请用 --dir 指定")?;
    let registry = Registry::new(dir);
    match &args.command {
        PluginCommand::List => {
            let plugins = registry.list()?;
            let mut text = format!(
                "插件库 {} · {} 项\n",
                terminal_field(&registry.directory().to_string_lossy()),
                plugins.len()
            );
            let mut rows = Vec::with_capacity(plugins.len());
            for installed in plugins {
                let manifest = installed.manifest;
                writeln!(
                    text,
                    "{}\t{}\t{}\t{}\t{}",
                    manifest.id,
                    manifest.version,
                    if installed.enabled {
                        "已启用"
                    } else {
                        "已禁用"
                    },
                    manifest.access.label(),
                    manifest.name
                )?;
                rows.push(json!({"id":manifest.id,"version":manifest.version,"name":manifest.name,
                    "description":manifest.description,"access":manifest.access,"enabled":installed.enabled}));
            }
            Ok(Output::new(
                text,
                json!({"directory":registry.directory().to_string_lossy(),"plugins":rows}),
            ))
        }
        PluginCommand::Show { id } => {
            let item = registry.resolve(id)?;
            let m = &item.manifest;
            let mut text = format!(
                "{} ({}) {} · {} · {}\n{}\n",
                m.name,
                m.id,
                m.version,
                m.access.label(),
                if item.enabled {
                    "已启用"
                } else {
                    "已禁用"
                },
                m.description
            );
            for line in m.source.lines() {
                writeln!(text, "{}", terminal_field(line))?;
            }
            Ok(Output::new(text, json!(item)))
        }
        PluginCommand::Install { manifest, replace } => {
            let item = Manifest::load(manifest)?;
            let id = item.id.clone();
            let (state, status) = match registry.install(item, *replace)? {
                InstallResult::Installed => ("installed", "安装成功，默认禁用"),
                InstallResult::Unchanged => ("unchanged", "内容相同，保留现有状态"),
                InstallResult::Replaced => ("replaced", "替换完成，已禁用，须审核并重新启用"),
            };
            let enabled = registry.resolve(&id)?.enabled;
            Ok(Output::new(
                format!("{id} · {status}\n"),
                json!({"id":id,"status":state,"enabled":enabled}),
            ))
        }
        PluginCommand::Enable { id } | PluginCommand::Disable { id } => {
            let enabled = matches!(args.command, PluginCommand::Enable { .. });
            registry.set_enabled(id, enabled)?;
            Ok(Output::new(
                format!("{id} · {}\n", if enabled { "已启用" } else { "已禁用" }),
                json!({"id":id,"enabled":enabled}),
            ))
        }
        PluginCommand::Remove { id } => {
            registry.remove(id)?;
            Ok(Output::new(
                format!("已从插件库移除 {id}\n"),
                json!({"id":id,"removed":true}),
            ))
        }
        PluginCommand::Run { id, input } => {
            let item = registry.resolve(id)?;
            ensure!(
                item.enabled,
                "此插件尚未启用，请先用 plugin show 审核，再明确启用"
            );
            execute(
                input,
                &item.manifest.source,
                item.manifest.access,
                Some((&registry, &item.manifest)),
            )
        }
        PluginCommand::Pack { .. } | PluginCommand::Check { .. } => unreachable!(),
    }
}

fn context(args: &RunArgs) -> Result<(ScriptContext, Vec<String>)> {
    ensure!(
        matches!(args.pointer_width, 4 | 8),
        "指针宽度须为 4 或 8 字节"
    );
    let mut context = ScriptContext::new(args.image.load()?);
    context.pointer_width = args.pointer_width;
    for definition in &args.module {
        let (name, address) = definition
            .split_once('=')
            .context("请按 NAME=HEX 指定模块")?;
        let name = name.trim();
        ensure!(!name.is_empty() && name.len() <= 512, "模块名为空或太长");
        ensure!(
            !context
                .modules
                .keys()
                .any(|key| key.eq_ignore_ascii_case(name)),
            "模块名重复"
        );
        context
            .modules
            .insert(name.to_owned(), parse_address(address)?);
    }
    let warnings = if let Some(path) = &args.table {
        let loaded = Table::load(path)?;
        context.table = loaded.table.into();
        loaded.warnings
    } else {
        Vec::new()
    };
    Ok((context, warnings))
}

fn execute(
    args: &RunArgs,
    source: &str,
    access: Access,
    plugin: Option<(&Registry, &Manifest)>,
) -> Result<Output> {
    ensure!(
        access == Access::Preview || args.out.is_none(),
        "只读脚本不能指定 --out"
    );
    let (context, warnings) = context(args)?;
    let mut editor = Editor::new(context.image.clone());
    if let Some((registry, manifest)) = plugin {
        registry.check_enabled(manifest)?;
    }
    let report = run_script(context, source, access, &ScriptControl::default())?;
    let mut plain = String::new();
    for warning in &warnings {
        writeln!(plain, "警告 {}", terminal_field(warning))?;
    }
    for row in report.rows() {
        writeln!(
            plain,
            "{}\t{}\t{}",
            row.address.map(hex_address).unwrap_or_default(),
            terminal_field(&row.label),
            terminal_field(&row.value)
        )?;
    }
    let mut changes = Vec::with_capacity(report.changes().len());
    for patch in report.changes() {
        let before = report.original().read(patch.address, patch.bytes.len())?;
        let as_hex = |bytes: &[u8]| {
            bytes
                .iter()
                .map(|byte| format!("{byte:02X}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        let old = as_hex(before);
        let new = as_hex(&patch.bytes);
        let address = hex_address(patch.address);
        writeln!(plain, "{address}\t{old} -> {new}")?;
        changes
            .push(json!({"address":patch.address,"address_hex":address,"before":old,"after":new}));
    }
    let result = json!({
        "access":access,"plugin":plugin.map(|(_,m)|&m.id),"rows":report.rows(),"warnings":warnings,
        "changes":changes,"output":args.out.as_ref().map(|p|p.to_string_lossy()),
    });
    if let Some(path) = &args.out {
        ensure!(
            !report.changes().is_empty(),
            "没有需要保存的修改，未创建输出文件"
        );
        if let Some((registry, manifest)) = plugin {
            registry.check_enabled(manifest)?;
        }
        report.apply(&mut editor)?;
        editor.image().save(path, false)?;
        writeln!(plain, "已另存 {}", terminal_field(&path.to_string_lossy()))?;
    } else {
        writeln!(
            plain,
            "共 {} 项修改建议，未写入文件",
            report.changes().len()
        )?;
    }
    Ok(Output::new(plain, result))
}
