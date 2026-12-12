//! Lua VM policy. Only explicitly selected functions enter the script
//! environment. There is no package system, bytecode loader, FFI, debug library,
//! native catch function or coroutine on which the instruction hook is absent.

use super::{
    Access, Error, MAX_INSTRUCTIONS, MAX_LUA_HEAP, MAX_SCRIPT_SECONDS, Preview, Result,
    ScriptContext, ScriptControl, api, invalid,
};
use mlua::{
    ChunkMode, Function, HookTriggers, Lua, LuaOptions, MultiValue, StdLib, Table, Value, VmState,
};
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

const HOOK_INTERVAL: u32 = 128;
const MAX_NATIVE_STRING: usize = 16 * 1024;
const MAX_FORMAT_ARGS: usize = 32;

#[derive(Clone)]
pub(super) struct Clock {
    end: Instant,
    cancellation: ScriptControl,
}

impl Clock {
    pub(super) fn check(&self) -> mlua::Result<()> {
        if self.cancellation.is_cancelled() {
            return Err(mlua::Error::runtime("脚本运行已取消"));
        }
        if Instant::now() >= self.end {
            return Err(mlua::Error::runtime("脚本达到 2 秒时间上限"));
        }
        Ok(())
    }
}

fn lua() -> mlua::Result<Lua> {
    let lua = Lua::new_with(StdLib::MATH | StdLib::STRING, LuaOptions::default())?;
    lua.set_memory_limit(MAX_LUA_HEAP)?;
    Ok(lua)
}

fn script_error(error: mlua::Error) -> Error {
    let message = error.to_string();
    let short: String = message.chars().take(2048).collect();
    let hint = [
        (
            &["pcall", "xpcall", "coroutine"][..],
            "脚本不可自行捕获执行限额或创建新线程。",
        ),
        (
            &[
                "dofile",
                "loadfile",
                "load",
                "require",
                "package",
                "io",
                "os",
                "collectgarbage",
                "debug",
                "ffi",
                "getmetatable",
                "setmetatable",
            ][..],
            "离线环境不提供系统访问、文件读写、动态加载或运行时反射。",
        ),
        (
            &["match", "gmatch", "gsub", "dump", "pack", "unpack", "sort"][..],
            "此函数不在受限标准库内，请使用普通文本查找或 Lua 循环。",
        ),
    ]
    .iter()
    .find_map(|(names, hint)| {
        names
            .iter()
            .any(|name| {
                ["global", "method", "field"]
                    .iter()
                    .any(|role| short.contains(&format!("({role} '{name}')")))
            })
            .then_some(*hint)
    });
    invalid(format!("Lua 5.4 · {}{short}", hint.unwrap_or_default()))
}

pub(super) fn compile(source: &str) -> Result<()> {
    lua()
        .map_err(script_error)?
        .load(source)
        .set_name("snapshot.lua")
        .set_mode(ChunkMode::Text)
        .into_function()
        .map(|_| ())
        .map_err(script_error)
}

pub(super) fn run(
    context: ScriptContext,
    source: &str,
    access: Access,
    control: &ScriptControl,
) -> Result<Preview> {
    let clock = Clock {
        end: Instant::now() + Duration::from_secs(MAX_SCRIPT_SECONDS),
        cancellation: control.clone(),
    };
    let host = api::Host::new(context, access, clock.clone());
    let result = evaluate(source, &host, clock);
    if control.is_cancelled() {
        return Err(Error::Cancelled);
    }
    result.map_err(script_error)?;
    Ok(host.take_preview())
}

fn evaluate(source: &str, host: &api::Host, clock: Clock) -> mlua::Result<()> {
    let lua = lua()?;
    let env = environment(&lua)?;
    api::register(&lua, &env, host)?;
    let remaining = Cell::new(MAX_INSTRUCTIONS);
    let timer = clock.clone();
    lua.set_hook(
        HookTriggers::new().every_nth_instruction(HOOK_INTERVAL),
        move |_, _| {
            timer.check()?;
            if remaining.get() <= HOOK_INTERVAL as usize {
                return Err(mlua::Error::runtime("脚本达到指令上限"));
            }
            remaining.set(remaining.get() - HOOK_INTERVAL as usize);
            Ok(VmState::Continue)
        },
    )?;
    let results: MultiValue = lua
        .load(source)
        .set_name("snapshot.lua")
        .set_mode(ChunkMode::Text)
        .set_environment(env)
        .call(())?;
    clock.check()?;
    if results.len() > 64 {
        return Err(mlua::Error::runtime("最多返回 64 个标量"));
    }
    for value in results {
        host.output("返回值".into(), scalar(&value)?, None)?;
    }
    Ok(())
}

pub(super) fn scalar(value: &Value) -> mlua::Result<String> {
    Ok(match value {
        Value::Nil => "nil".to_owned(),
        Value::Boolean(value) => value.to_string(),
        Value::Integer(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::String(value) if value.as_bytes().len() <= MAX_NATIVE_STRING => value
            .to_str()
            .map_err(|_| mlua::Error::runtime("文本须为有效 UTF-8，原始字节请通过字节数组传递"))?
            .to_string(),
        Value::String(_) => return Err(mlua::Error::runtime("单个文本参数超过 16 KiB")),
        _ => {
            return Err(mlua::Error::runtime(
                "此操作仅支持字符串、数值、布尔值和 nil",
            ));
        }
    })
}

fn environment(lua: &Lua) -> mlua::Result<Table> {
    let env = lua.create_table()?;
    let globals = lua.globals();
    for name in [
        "assert", "error", "ipairs", "next", "pairs", "select", "type", "tonumber", "_VERSION",
    ] {
        env.raw_set(name, globals.raw_get::<Value>(name)?)?;
    }
    env.raw_set("_G", env.clone())?;
    env.raw_set(
        "tostring",
        lua.create_function(|_, value: Value| scalar(&value))?,
    )?;
    let math = globals.raw_get::<Table>("math")?;
    math.raw_set("randomseed", Value::Nil)?;
    math.raw_set("random", Value::Nil)?;
    env.raw_set("math", math)?;
    // Lua strings also dispatch colon calls via the string metatable, so
    // restrict the original method table instead of masking just its name.
    let strings = globals.raw_get::<Table>("string")?;
    let methods = strings
        .clone()
        .pairs::<String, Function>()
        .collect::<mlua::Result<Vec<_>>>()?;
    for (name, function) in methods {
        strings.raw_set(name.as_str(), Value::Nil)?;
        match name.as_str() {
            "len" | "sub" | "upper" | "lower" | "reverse" | "byte" | "char" | "format" | "rep"
            | "find" => {
                let wrapper = short_string_call(lua, name.clone(), function)?;
                strings.raw_set(name, wrapper)?;
            }
            _ => (),
        }
    }
    env.raw_set("string", strings)?;
    // Supply simple table helpers as ordinary Lua loops. A native sort,
    // unrestricted unpack or patterns with backtracking can bypass a VM hook.
    lua.load(include_str!("helpers.lua"))
        .set_name("helpers.lua")
        .set_mode(ChunkMode::Text)
        .set_environment(env.clone())
        .exec()?;
    Ok(env)
}

// Lua 5.4 accepts %p with flags and widths. Reject it before the native
// formatter can expose the address of a VM object, including Lua strings.
fn pointer_format(format: &[u8]) -> bool {
    let mut chars = format.iter().copied();
    while let Some(c) = chars.next() {
        if c == b'%' && chars.find(|ch| !b"-+#0 123456789.".contains(ch)) == Some(b'p') {
            return true;
        }
    }
    false
}

fn short_string_call(lua: &Lua, name: String, function: Function) -> mlua::Result<Function> {
    lua.create_function(move |_, mut args: MultiValue| -> mlua::Result<MultiValue> {
        let mut total = 0;
        for arg in args.iter() {
            match arg {
                Value::String(value) => total += value.as_bytes().len(),
                Value::Integer(_) | Value::Number(_) | Value::Boolean(_) | Value::Nil => (),
                _ => return Err(mlua::Error::runtime("字符串操作只接受标量")),
            }
        }
        if total > MAX_NATIVE_STRING || args.len() > 1024 {
            return Err(mlua::Error::runtime("字符串操作的参数过大"));
        }
        match name.as_str() {
            "byte" if total > 1024 => {
                return Err(mlua::Error::runtime("string.byte 输入最多 1024 字节"));
            }
            "format" if args.len() > MAX_FORMAT_ARGS => {
                return Err(mlua::Error::runtime("string.format 参数过多"));
            }
            "format" => {
                if let Some(Value::String(format)) = args.front()
                    && pointer_format(&format.as_bytes())
                {
                    return Err(mlua::Error::runtime("不允许使用 %p 显示运行时对象地址"));
                }
            }
            "find" => {
                if args.len() < 2 || args.len() > 4 {
                    return Err(mlua::Error::runtime("string.find 需要文本和查找值"));
                }
                if !matches!(args.get(3), None | Some(Value::Nil | Value::Boolean(true))) {
                    return Err(mlua::Error::runtime("string.find 仅支持普通文本查找"));
                }
                args.truncate(3);
                if args.len() == 2 {
                    args.push_back(Value::Integer(1));
                }
                args.push_back(Value::Boolean(true));
            }
            "rep" => {
                let Some(Value::Integer(n)) = args.get(1) else {
                    return Err(mlua::Error::runtime("string.rep 需要整数次数"));
                };
                let Some(Value::String(_)) = args.front() else {
                    return Err(mlua::Error::runtime("string.rep 需要字符串"));
                };
                if !matches!(args.get(2), None | Some(Value::String(_) | Value::Nil))
                    || *n < 0
                    || *n > MAX_NATIVE_STRING as i64
                    || total.saturating_mul(*n as usize) > MAX_NATIVE_STRING
                {
                    return Err(mlua::Error::runtime("string.rep 结果超过 16 KiB"));
                }
            }
            _ => (),
        }
        function.call(args)
    })
}
