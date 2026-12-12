//! Only inert data is exposed. No record is activated and no CT code is evaluated.
use super::{Error, Host, Lua, MAX_CELL, MultiValue, Result, Table, Value, bind, scalar};
use crate::{MAX_TABLE_ENTRIES, TableEntry};
use std::rc::Rc;

pub(super) fn register(lua: &Lua, env: &Table, host: &Host) -> Result<()> {
    let ids = Rc::new(all_ids(host)?);
    let list = lua.create_table()?;
    list.raw_set("Count", ids.len())?;
    let meta = lua.create_table()?;
    let indices = ids.clone();
    bind(
        lua,
        &meta,
        "__index",
        host,
        move |lua, h, (_, index): (Table, Value)| {
            if let Value::Integer(index) = index {
                return get(lua, h, indices.get(index as usize).copied());
            }
            Ok(None)
        },
    )?;
    list.set_metatable(Some(meta))?;
    let indices = ids.clone();
    bind(
        lua,
        &list,
        "getMemoryRecord",
        host,
        move |lua, h, args: MultiValue| {
            get(lua, h, indices.get(number_arg(&args)? as usize).copied())
        },
    )?;
    bind(
        lua,
        &list,
        "getMemoryRecordByID",
        host,
        move |lua, h, args: MultiValue| get(lua, h, Some(number_arg(&args)?)),
    )?;
    bind(
        lua,
        &list,
        "getMemoryRecordByDescription",
        host,
        move |lua, h, args: MultiValue| {
            let Some(Value::String(name)) = args.back() else {
                return Err(Error::runtime("需要地址表描述文本"));
            };
            if name.as_bytes().len() > MAX_CELL {
                return Err(Error::runtime("描述文本过长"));
            }
            Host::charge(&h.record_reads, 1, "地址表读取次数")?;
            let name = name.to_str()?;
            let mut stack: Vec<_> = h.context.table.entries.iter().rev().collect();
            while let Some(entry) = stack.pop() {
                if entry.description == name.as_ref() {
                    return describe(lua, h, entry).map(Some);
                }
                stack.extend(entry.children.iter().rev());
            }
            Ok(None)
        },
    )?;
    bind(lua, env, "getAddressList", host, move |_, _, ()| {
        Ok(list.clone())
    })?;
    bind(
        lua,
        env,
        "stageRecord",
        host,
        |_, h, (id, value): (u64, Value)| {
            Host::charge(&h.record_reads, 1, "地址表读取次数")?;
            let ctx = &h.context;
            let patch = ctx
                .table
                .edit_patch(
                    id,
                    &ctx.image,
                    ctx.pointer_width,
                    &ctx.modules,
                    &scalar(&value)?,
                )
                .map_err(Error::external)?;
            h.stage(patch)
        },
    )
}

fn all_ids(host: &Host) -> Result<Vec<u64>> {
    let mut ids = Vec::new();
    let mut stack: Vec<_> = host.context.table.entries.iter().rev().collect();
    while let Some(entry) = stack.pop() {
        if ids.len() >= MAX_TABLE_ENTRIES {
            return Err(Error::runtime("地址表超过条目数上限"));
        }
        ids.push(entry.id);
        stack.extend(entry.children.iter().rev());
    }
    Ok(ids)
}

fn number_arg(args: &MultiValue) -> Result<u64> {
    match args.back() {
        Some(Value::Integer(n)) if *n >= 0 => Ok(*n as u64),
        _ => Err(Error::runtime("需要地址表编号或非负索引")),
    }
}

fn get(lua: &Lua, h: &Host, id: Option<u64>) -> Result<Option<Table>> {
    Host::charge(&h.record_reads, 1, "地址表读取次数")?;
    id.and_then(|id| h.context.table.entry(id))
        .map(|entry| describe(lua, h, entry))
        .transpose()
}

fn describe(lua: &Lua, h: &Host, entry: &TableEntry) -> Result<Table> {
    let out = lua.create_table()?;
    let ctx = &h.context;
    out.raw_set("ID", entry.id)?;
    if entry.description.len() > MAX_CELL {
        return Err(Error::runtime("地址表描述过长"));
    }
    out.raw_set("Description", entry.description.as_str())?;
    out.raw_set("IsGroupHeader", entry.value_type.is_none())?;
    if let Some(ty) = entry.value_type {
        out.raw_set("Type", ty.kind().to_string())?;
        if !entry.unresolved_custom() {
            out.raw_set("ByteSize", ty.width())?;
        }
        if let Some(name) = &entry.metadata.custom_name {
            out.raw_set("CustomType", name.as_str())?;
        }
    }
    if let Some(addr) = &entry.address {
        out.raw_set("Address", addr.to_string())?;
        match ctx
            .table
            .resolve(entry.id, &ctx.image, ctx.pointer_width, &ctx.modules)
        {
            Ok(address) => {
                out.raw_set("CurrentAddress", address as i64)?;
                if let Some(ty) = entry.value_type {
                    if ty.width() > MAX_CELL {
                        out.raw_set("Error", "单个值超过 4096 字节")?;
                    } else {
                        Host::charge(&h.reads, ty.width(), "累计读取数据量")?;
                        match ctx
                            .table
                            .read(entry.id, &ctx.image, ctx.pointer_width, &ctx.modules)
                        {
                            Ok(value) => out.raw_set("Value", value)?,
                            Err(error) => out.raw_set("Error", error.to_string())?,
                        }
                    }
                }
            }
            Err(error) => out.raw_set("Error", error.to_string())?,
        }
    }
    Ok(out)
}
