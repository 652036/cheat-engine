//! Small, auditable data bridge. Reads never observe staged writes.
mod records;
mod typed;

use super::{
    Access, MAX_EDIT_BYTES, MAX_OUTPUT_BYTES, MAX_OUTPUT_ROWS, MAX_SCRIPT_EDITS, OutputRow,
    Preview, ScriptContext,
    vm::{Clock, scalar},
};
use crate::{Kind, Patch, Pattern};
use mlua::{Error, FromLuaMulti, IntoLuaMulti, Lua, MultiValue, Result, Table, Value};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    ops::Deref,
    rc::Rc,
};

const MAX_HOST_CALLS: usize = 32_768;
const MAX_READ_BYTES: usize = 16 * 1024 * 1024;
const MAX_CELL: usize = 4096;
const MAX_SEARCH_WORK: usize = 256 * 1024 * 1024;
const MAX_SEARCH_RESULTS: usize = 4096;

#[derive(Default)]
struct Batch {
    rows: Vec<OutputRow>,
    output_bytes: usize,
    edits: BTreeMap<u64, Patch>,
    edit_bytes: usize,
}

pub(super) struct State {
    context: ScriptContext,
    access: Access,
    clock: Clock,
    batch: RefCell<Batch>,
    calls: Cell<usize>,
    reads: Cell<usize>,
    record_reads: Cell<usize>,
    search_budget: Cell<usize>,
}

#[derive(Clone)]
pub(super) struct Host(Rc<State>);

impl Deref for Host {
    type Target = State;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Host {
    pub(super) fn new(context: ScriptContext, access: Access, clock: Clock) -> Self {
        Self(Rc::new(State {
            context,
            access,
            clock,
            batch: RefCell::default(),
            calls: Cell::new(MAX_HOST_CALLS),
            reads: Cell::new(MAX_READ_BYTES),
            record_reads: Cell::new(512),
            search_budget: Cell::new(MAX_SEARCH_WORK),
        }))
    }

    pub(super) fn take_preview(self) -> Preview {
        let mut batch = self.batch.take();
        Preview {
            source: self.context.image.clone(),
            rows: std::mem::take(&mut batch.rows),
            changes: batch.edits.into_values().collect(),
        }
    }

    fn address(&self, arg: &Value) -> Result<u64> {
        match arg {
            Value::Integer(address) => Ok(*address as u64),
            Value::String(text) if text.as_bytes().len() <= 1024 => self
                .context
                .table
                .resolve_expression(
                    &text.to_str()?,
                    &self.context.image,
                    self.context.pointer_width,
                    &self.context.modules,
                )
                .map_err(Error::external),
            _ => Err(Error::runtime("地址需要 Lua 整数或十六进制文本")),
        }
    }

    fn charge(limit: &Cell<usize>, amount: usize, name: &str) -> Result<()> {
        let next = limit
            .get()
            .checked_sub(amount)
            .ok_or_else(|| Error::runtime(format!("{name}超出本次脚本限额")))?;
        limit.set(next);
        Ok(())
    }

    fn enter(&self) -> Result<()> {
        self.clock.check()?;
        Self::charge(&self.calls, 1, "数据 API 调用次数")
    }

    fn read(&self, address: u64, n: usize) -> Result<&[u8]> {
        if n == 0 || n > MAX_CELL {
            return Err(Error::runtime("单次读取需为 1 至 4096 字节"));
        }
        Self::charge(&self.reads, n, "累计读取数据量")?;
        self.context.image.read(address, n).map_err(Error::external)
    }

    fn stage(&self, patch: Patch) -> Result<bool> {
        if self.access != Access::Preview {
            return Err(Error::runtime("只读脚本不能提出修改"));
        }
        let address = patch.address;
        let size = patch.bytes.len();
        let before = self.read(address, size)?;
        let end = address + (size - 1) as u64; // read already validated the inclusive range
        let mut batch = self.batch.borrow_mut();
        if let Some((_, prior)) = batch.edits.range(..=end).next_back()
            && prior.address + (prior.bytes.len() - 1) as u64 >= address
        {
            return Err(Error::runtime("多次修改存在地址重叠，请合并为一次写入"));
        }
        if before == patch.bytes {
            return Ok(true);
        }
        if batch.edits.len() >= MAX_SCRIPT_EDITS || batch.edit_bytes + size > MAX_EDIT_BYTES {
            return Err(Error::runtime("一批修改最多 4096 项、64 KiB"));
        }
        batch.edit_bytes += size;
        batch.edits.insert(address, patch);
        Ok(true)
    }

    pub(super) fn output(&self, label: String, value: String, address: Option<u64>) -> Result<()> {
        if let Some(address) = address {
            self.context
                .image
                .offset(address)
                .map_err(Error::external)?;
        }
        let mut batch = self.batch.borrow_mut();
        let size = label.len() + value.len();
        if batch.rows.len() >= MAX_OUTPUT_ROWS || batch.output_bytes + size > MAX_OUTPUT_BYTES {
            return Err(Error::runtime("脚本输出超过 1024 条或 64 KiB"));
        }
        batch.output_bytes += size;
        batch.rows.push(OutputRow {
            label,
            value,
            address,
        });
        Ok(())
    }
}

fn bind<A, R>(
    lua: &Lua,
    env: &Table,
    name: &str,
    host: &Host,
    function: impl Fn(&Lua, &Host, A) -> Result<R> + 'static,
) -> Result<()>
where
    A: FromLuaMulti + 'static,
    R: IntoLuaMulti + 'static,
{
    let host = host.clone();
    env.raw_set(
        name,
        lua.create_function(move |lua, args: A| {
            host.enter()?;
            function(lua, &host, args)
        })?,
    )
}

pub(super) fn register(lua: &Lua, env: &Table, host: &Host) -> Result<()> {
    bind(lua, env, "snapshotBase", host, |_, h, ()| {
        Ok(h.context.image.base() as i64)
    })?;
    bind(lua, env, "snapshotSize", host, |_, h, ()| {
        Ok(h.context.image.len())
    })?;
    bind(lua, env, "pointerSize", host, |_, h, ()| {
        Ok(h.context.pointer_width)
    })?;
    bind(lua, env, "canProposeChanges", host, |_, h, ()| {
        Ok(h.access == Access::Preview)
    })?;
    bind(lua, env, "getAddress", host, |_, h, arg: Value| {
        Ok(h.address(&arg)? as i64)
    })?;
    bind(lua, env, "addressHex", host, |_, h, arg: Value| {
        Ok(format!("{:X}", h.address(&arg)?))
    })?;
    bind(lua, env, "print", host, |_, h, values: MultiValue| {
        let mut text = String::new();
        for (index, value) in values.iter().enumerate() {
            if index > 0 {
                text.push('\t');
            }
            text.push_str(&scalar(value)?);
            if text.len() > MAX_OUTPUT_BYTES {
                return Err(Error::runtime("单条输出超过 64 KiB"));
            }
        }
        h.output("输出".to_owned(), text, None)
    })?;
    bind(
        lua,
        env,
        "emit",
        host,
        |_, h, (label, value, address): (Value, Value, Option<Value>)| {
            let address = address.as_ref().map(|a| h.address(a)).transpose()?;
            h.output(scalar(&label)?, scalar(&value)?, address)
        },
    )?;
    bind(lua, env, "AOBScan", host, scan_bytes)?;
    bind(lua, env, "findValue", host, scan_value)?;
    typed::register(lua, env, host)?;
    records::register(lua, env, host)
}

type ScanArgs = (mlua::String, Option<Value>, Option<Value>, Option<usize>);
type TypedScanArgs = (
    mlua::String,
    Value,
    Option<Value>,
    Option<Value>,
    Option<usize>,
);

/// CE-style zero-based results with explicit truncation. No partial scan
/// is silently returned when the requested address range exceeds the budget.
fn scan_bytes(
    lua: &Lua,
    host: &Host,
    (query, start, end, limit): ScanArgs,
) -> Result<Option<Table>> {
    if query.as_bytes().len() > 1024 {
        return Err(Error::runtime("AOB 文本最多 1024 字节"));
    }
    let pattern = Pattern::parse(Kind::Bytes, &query.to_str()?, true).map_err(Error::external)?;
    search(lua, host, pattern, start, end, limit)
}

fn scan_value(
    lua: &Lua,
    host: &Host,
    (name, value, start, end, limit): TypedScanArgs,
) -> Result<Option<Table>> {
    if name.as_bytes().len() > 16 {
        return Err(Error::runtime("类型名称过长"));
    }
    let kind = name.to_str()?.parse::<Kind>().map_err(Error::external)?;
    if kind == Kind::Group {
        return Err(Error::runtime("请在扫描页面执行分组查询"));
    }
    let text = scalar(&value)?;
    if text.len() > 1024 {
        return Err(Error::runtime("查询文本最多 1024 字节"));
    }
    let pattern = Pattern::parse(kind, &text, true).map_err(Error::external)?;
    search(lua, host, pattern, start, end, limit)
}

fn search(
    lua: &Lua,
    host: &Host,
    pattern: Pattern,
    start: Option<Value>,
    end: Option<Value>,
    limit: Option<usize>,
) -> Result<Option<Table>> {
    let width = pattern.ty().width();
    let image = &host.context.image;
    let first = start
        .as_ref()
        .map(|x| host.address(x))
        .transpose()?
        .unwrap_or(image.base());
    let last = end
        .as_ref()
        .map(|x| host.address(x))
        .transpose()?
        .unwrap_or(image.last());
    let lo = image.offset(first).map_err(Error::external)?;
    let hi = image.offset(last).map_err(Error::external)?;
    let limit = limit.unwrap_or(MAX_SEARCH_RESULTS);
    if lo > hi || !(1..=MAX_SEARCH_RESULTS).contains(&limit) || width > 256 {
        return Err(Error::runtime(
            "请检查范围，扫描模式最多 256 字节，结果上限需为 1 至 4096",
        ));
    }
    let data = &image.bytes()[lo..=hi];
    Host::charge(
        &host.search_budget,
        data.len().saturating_mul(width),
        "字节扫描范围 × 模式长度",
    )?;
    let list = lua.create_table()?;
    let mut count = 0;
    let mut truncated = false;
    for (position, window) in data.windows(width).enumerate() {
        if position.is_multiple_of(1024) {
            host.clock.check()?;
        }
        if pattern.matches(window) {
            if count == limit {
                truncated = true;
                break;
            }
            list.raw_set(count, format!("{:X}", first + position as u64))?;
            count += 1;
        }
    }
    if count == 0 {
        return Ok(None);
    }
    list.raw_set("Count", count)?;
    list.raw_set("Truncated", truncated)?;
    Ok(Some(list))
}
