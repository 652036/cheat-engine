use super::{Error, Host, Lua, MAX_CELL, MultiValue, Result, Table, Value, bind, scalar};
use crate::{Kind, Number, Patch, ValueType};

pub(super) fn register(lua: &Lua, env: &Table, host: &Host) -> Result<()> {
    for (name, unsigned, signed) in [
        ("Byte", Kind::U8, Kind::I8),
        ("SmallInteger", Kind::U16, Kind::I16),
        ("Integer", Kind::U32, Kind::I32),
        ("Qword", Kind::U64, Kind::I64),
        ("Float", Kind::F32, Kind::F32),
        ("Double", Kind::F64, Kind::F64),
    ] {
        bind(
            lua,
            env,
            &format!("read{name}"),
            host,
            move |_, h, (arg, sign): (Value, Option<bool>)| {
                number(
                    h,
                    h.address(&arg)?,
                    if sign.unwrap_or(false) {
                        signed
                    } else {
                        unsigned
                    },
                )
            },
        )?;
        bind(
            lua,
            env,
            &format!("write{name}"),
            host,
            move |_, h, (arg, value): (Value, Value)| {
                let address = h.address(&arg)?;
                let text = scalar(&value)?;
                let kind = if text.starts_with('-') {
                    signed
                } else {
                    unsigned
                };
                let ty = ValueType::new(kind, 0).map_err(Error::external)?;
                let bytes = ty.encode(&text, &[], false).map_err(Error::external)?;
                h.stage(Patch { address, bytes })
            },
        )?;
    }
    bind(lua, env, "readPointer", host, |_, h, arg: Value| {
        let kind = if h.context.pointer_width == 4 {
            Kind::U32
        } else {
            Kind::U64
        };
        number(h, h.address(&arg)?, kind)
    })?;
    bind(lua, env, "readBytes", host, read_bytes)?;
    bind(lua, env, "writeBytes", host, write_bytes)?;
    bind(lua, env, "readString", host, read_string)?;
    bind(lua, env, "writeString", host, write_string)?;
    bind(lua, env, "readValue", host, read_value)?;
    bind(lua, env, "writeValue", host, write_value)?;
    Ok(())
}

fn number(host: &Host, address: u64, kind: Kind) -> Result<Value> {
    let ty = ValueType::new(kind, 0).map_err(Error::external)?;
    let bytes = host.read(address, ty.width())?;
    Ok(match ty.number(bytes).map_err(Error::external)? {
        // Lua integers are signed, but all 64 bits round-trip, including pointers.
        Number::Int(v) => Value::Integer(v as i64),
        Number::Float(v) => Value::Number(v),
    })
}

fn read_bytes(
    lua: &Lua,
    h: &Host,
    (arg, n, as_table): (Value, Option<usize>, Option<bool>),
) -> Result<MultiValue> {
    let data = h.read(h.address(&arg)?, n.unwrap_or(1))?;
    if as_table.unwrap_or(false) {
        let table = lua.create_sequence_from(data.iter().copied())?;
        Ok(MultiValue::from_vec(vec![Value::Table(table)]))
    } else {
        if data.len() > 256 {
            return Err(Error::runtime("读取超过 256 字节时请传入 true 返回数组"));
        }
        Ok(data
            .iter()
            .map(|&byte| Value::Integer(byte.into()))
            .collect())
    }
}

fn write_bytes(_: &Lua, h: &Host, mut args: MultiValue) -> Result<bool> {
    let address = h.address(&args.pop_front().unwrap_or_default())?;
    let error = || Error::runtime("writeBytes 需要 1 至 4096 个 0 到 255 之间的整数");
    let to_byte = |v: Value| match v {
        Value::Integer(n) => u8::try_from(n).map_err(|_| error()),
        _ => Err(error()),
    };
    let bytes = if let Some(Value::Table(t)) = args.front() {
        let len = t.raw_len();
        if args.len() != 1 || !(1..=MAX_CELL).contains(&len) {
            return Err(error());
        }
        let mut bytes = vec![0; len];
        let mut count = 0;
        for item in t.clone().pairs::<Value, Value>() {
            let (Value::Integer(index), value) = item? else {
                return Err(error());
            };
            if !(1..=len as i64).contains(&index) {
                return Err(error());
            }
            bytes[index as usize - 1] = to_byte(value)?;
            count += 1;
        }
        if count != len {
            return Err(error());
        }
        bytes
    } else {
        if !(1..=MAX_CELL).contains(&args.len()) {
            return Err(error());
        }
        args.into_iter().map(to_byte).collect::<Result<Vec<_>>>()?
    };
    h.stage(Patch { address, bytes })
}

fn read_string(
    _: &Lua,
    h: &Host,
    (arg, units, wide): (Value, Option<usize>, Option<bool>),
) -> Result<String> {
    let address = h.address(&arg)?;
    let wide = wide.unwrap_or(false);
    let kind = if wide { Kind::Utf16 } else { Kind::Utf8 };
    let available =
        h.context.image.len() - h.context.image.offset(address).map_err(Error::external)?;
    let count = units
        .unwrap_or(256)
        .min(available / (if wide { 2 } else { 1 }));
    let ty = ValueType::new(kind, count).map_err(Error::external)?;
    ty.format(h.read(address, ty.width())?, false)
        .map_err(Error::external)
}

fn write_string(
    _: &Lua,
    h: &Host,
    (arg, text, wide): (Value, mlua::String, Option<bool>),
) -> Result<bool> {
    let address = h.address(&arg)?;
    if text.as_bytes().len() > MAX_CELL {
        return Err(Error::runtime("字符串太长"));
    }
    let text = text.to_str()?;
    let bytes = if wide.unwrap_or(false) {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    } else {
        text.as_bytes().to_vec()
    };
    h.stage(Patch { address, bytes })
}

fn field(kind: mlua::String, len: Option<usize>, start: Option<u8>) -> Result<ValueType> {
    if kind.as_bytes().len() > 16 {
        return Err(Error::runtime("类型名称过长"));
    }
    let kind = kind.to_str()?.parse::<Kind>().map_err(Error::external)?;
    if kind == Kind::Bits {
        ValueType::bits(start.unwrap_or(0), len.unwrap_or(1)).map_err(Error::external)
    } else if start.unwrap_or(0) == 0 {
        ValueType::new(kind, len.unwrap_or(0)).map_err(Error::external)
    } else {
        Err(Error::runtime("只有 bits 类型允许指定位偏移"))
    }
}

type ReadArgs = (Value, mlua::String, Option<usize>, Option<bool>, Option<u8>);
type WriteArgs = (
    Value,
    mlua::String,
    Value,
    Option<usize>,
    Option<bool>,
    Option<u8>,
);

fn read_value(_: &Lua, h: &Host, (arg, kind, len, hex, start): ReadArgs) -> Result<String> {
    let ty = field(kind, len, start)?;
    ty.format(h.read(h.address(&arg)?, ty.width())?, hex.unwrap_or(false))
        .map_err(Error::external)
}

fn write_value(_: &Lua, h: &Host, (arg, kind, value, len, hex, start): WriteArgs) -> Result<bool> {
    let ty = field(kind, len, start)?;
    let address = h.address(&arg)?;
    let old = h.read(address, ty.width())?;
    let bytes = ty
        .encode(&scalar(&value)?, old, hex.unwrap_or(false))
        .map_err(Error::external)?;
    h.stage(Patch { address, bytes })
}
