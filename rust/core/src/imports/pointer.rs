//! Layout taken from pointerscancontroller.pas, pointerscanworker.pas and
//! PointerscanresultReader.pas. These files are results, not pointer maps.
use super::{LegacyFile, MAX_DATA, MAX_ROWS, byte, check_width, dword, flag, invalid, qword, take};
use crate::{
    Address, AddressBase, Error, MAX_POINTER_DEPTH, MAX_POINTER_RESULTS, PointerResults,
    PointerSet, Progress, Result, Snapshot, parse_address, recheck_pointers,
};
use std::{collections::BTreeMap, str::FromStr};

pub const MAX_PARTS: usize = 128;
const MAX_HEADER: usize = 2 * 1024 * 1024;
const MAX_MODULES: usize = 8192;
const BATCH: usize = 4096;

#[derive(Clone, Debug, serde::Serialize)]
pub struct PointerHeader {
    pub version: u8,
    pub modules: Vec<PointerModule>,
    pub depth: usize,
    pub entry_size: usize,
    pub base_range_start: Option<u64>,
    pub compressed: Option<Compression>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct PointerModule {
    /// Display only. Binding is always by numeric index, even for duplicate
    /// names or names written with an unknown legacy code page.
    pub name: String,
    pub base: u64,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Compression {
    pub aligned: bool,
    pub module_bits: u8,
    pub root_bits: u8,
    pub depth_bits: u8,
    pub offset_bits: u8,
    /// Raw CE order, last dereference first. Not shifted by the alignment flag.
    pub fixed: Vec<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModuleBase {
    pub index: usize,
    pub base: u64,
}

impl FromStr for ModuleBase {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        let bad = || invalid("模块映射应为十进制序号=十六进制基址，例如 0=400000");
        let (index, base) = text.split_once('=').ok_or_else(bad)?;
        Ok(Self {
            index: index.trim().parse().map_err(|_| bad())?,
            base: parse_address(base)?,
        })
    }
}

#[derive(Clone, Debug)]
pub struct PointerSettings {
    pub target: u64,
    pub pointer_width: usize,
    /// Explicit consent to use nonzero bases from the original result header.
    pub use_saved_bases: bool,
    pub module_bases: Vec<ModuleBase>,
}

#[derive(Debug)]
pub struct PointerImport {
    pub set: PointerSet,
    pub total: usize,
    pub header: PointerHeader,
}

impl PointerHeader {
    pub fn load(file: &LegacyFile) -> Result<Self> {
        if !file
            .path()
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("ptr"))
        {
            return Err(invalid("请选择 .PTR 结果主文件"));
        }
        let bytes = file.read(MAX_HEADER, &Progress::default())?;
        let mut input = bytes.as_slice();
        if byte(&mut input)? != 0xce {
            return Err(invalid("缺少 CE 指针结果文件标识"));
        }
        let version = byte(&mut input)?;
        if !matches!(version, 1 | 2) {
            return Err(invalid("仅支持版本 1 和 2 的 CE 指针结果"));
        }
        let count = dword(&mut input)? as usize;
        if count > MAX_MODULES || count > input.len() / 12 {
            return Err(invalid("模块表数量无效或超过 8192 项"));
        }
        let mut modules = Vec::with_capacity(count);
        for _ in 0..count {
            let size = dword(&mut input)? as usize;
            if !(1..=1024).contains(&size) {
                return Err(invalid("模块名称长度须为 1 至 1024 字节"));
            }
            let raw = take(&mut input, size)?;
            if raw.contains(&0) {
                return Err(invalid("模块名中出现了空字符"));
            }
            let name = String::from_utf8_lossy(raw)
                .chars()
                .map(|c| {
                    if c.is_control() || c == '\u{fffd}' {
                        '?'
                    } else {
                        c
                    }
                })
                .collect();
            modules.push(PointerModule {
                name,
                base: qword(&mut input)?,
            });
        }
        let depth = dword(&mut input)? as usize;
        if !(1..=MAX_POINTER_DEPTH).contains(&depth) {
            return Err(invalid(format!(
                "指针层数必须介于 1 和 {MAX_POINTER_DEPTH} 之间"
            )));
        }
        let (compressed, entry_size) = if flag(&mut input)? {
            let layout = Compression::read(&mut input, depth, count)?;
            let bits = usize::from(layout.root_bits)
                + usize::from(layout.module_bits)
                + usize::from(layout.depth_bits)
                + usize::from(layout.offset_bits) * (depth - layout.fixed.len());
            (Some(layout), bits.div_ceil(8))
        } else {
            (None, 16 + 4 * depth)
        };
        let base_range_start = if version == 2 && flag(&mut input)? {
            Some(qword(&mut input)?)
        } else {
            None
        };
        if !input.is_empty() {
            return Err(invalid("指针结果主文件包含无法识别的尾部数据"));
        }
        Ok(Self {
            version,
            modules,
            depth,
            entry_size,
            base_range_start,
            compressed,
        })
    }

    fn bases(&self, settings: &PointerSettings) -> Result<Vec<Option<u64>>> {
        let mut bases = vec![None; self.modules.len()];
        for mapping in &settings.module_bases {
            let slot = bases
                .get_mut(mapping.index)
                .ok_or_else(|| invalid("模块序号超出范围"))?;
            if slot.replace(mapping.base).is_some() {
                return Err(invalid("同一个模块序号不能指定多个基址"));
            }
        }
        if settings.use_saved_bases {
            for (slot, module) in bases.iter_mut().zip(&self.modules) {
                if slot.is_none() && module.base != 0 {
                    *slot = Some(module.base);
                }
            }
        }
        Ok(bases)
    }

    fn decode(&self, mut row: &[u8], bases: &[Option<u64>], width: usize) -> Result<Address> {
        let (module, relative, mut offsets) = if let Some(layout) = &self.compressed {
            layout.decode(row, self.depth, width)?
        } else {
            let module = dword(&mut row)? as i32;
            let relative = qword(&mut row)? as i64;
            let len = dword(&mut row)? as usize;
            check_count(len, self.depth)?;
            let mut offsets = Vec::with_capacity(len);
            for _ in 0..len {
                offsets.push(i64::from(dword(&mut row)? as i32));
            }
            // CE writes all slots, including unused stale offsets.
            (module, relative, offsets)
        };
        let root = match module {
            -1 => relative as u64,
            n if n >= 0 => {
                let base = bases
                    .get(n as usize)
                    .ok_or_else(|| invalid("指针记录引用了不存在的模块序号"))?
                    .ok_or_else(|| {
                        invalid(format!(
                            "请为模块 #{n} 指定基址，或确认使用文件内的非零基址"
                        ))
                    })?;
                base.checked_add_signed(relative)
                    .ok_or_else(|| invalid("模块基址加偏移超出地址范围"))?
            }
            _ => return Err(invalid("指针记录中的负模块序号仅允许 -1")),
        };
        if width == 4 && root > u64::from(u32::MAX) {
            return Err(invalid("根地址超出 32 位范围"));
        }
        offsets.reverse();
        Ok(Address {
            base: AddressBase::Absolute(root),
            offsets,
        })
    }
}

fn check_count(length: usize, maximum: usize) -> Result<()> {
    if !(1..=maximum).contains(&length) {
        return Err(invalid("指针记录的偏移数量不符"));
    }
    Ok(())
}

impl Compression {
    fn read(input: &mut &[u8], depth: usize, modules: usize) -> Result<Self> {
        let aligned = flag(input)?;
        let module_bits = byte(input)?;
        let root_bits = byte(input)?;
        let depth_bits = byte(input)?;
        let offset_bits = byte(input)?;
        let fixed_count = usize::from(byte(input)?);
        if fixed_count > depth
            || !matches!(root_bits, 32 | 64)
            || !(1..=32).contains(&module_bits)
            || (1_u64 << (module_bits - 1)) < modules as u64
            || u32::from(depth_bits) != usize::BITS - (depth - fixed_count).leading_zeros()
            || offset_bits > if aligned { 30 } else { 32 }
        {
            return Err(invalid("指针压缩字段位宽、模块数量或固定偏移数量无效"));
        }
        // CE uses a 32-bit sliding window. Wider fields that would cross
        // that window cannot round-trip through the original writer/reader.
        let mut bit = usize::from(module_bits) + usize::from(depth_bits);
        for _ in fixed_count..depth {
            if bit % 8 + usize::from(offset_bits) > 32 {
                return Err(invalid("压缩偏移超出原版 CE 32 位读写窗口"));
            }
            bit += usize::from(offset_bits);
        }
        let mut fixed = Vec::with_capacity(fixed_count);
        for _ in 0..fixed_count {
            fixed.push(i64::from(dword(input)? as i32));
        }
        Ok(Self {
            aligned,
            module_bits,
            root_bits,
            depth_bits,
            offset_bits,
            fixed,
        })
    }

    fn decode(&self, mut row: &[u8], depth: usize, width: usize) -> Result<(i32, i64, Vec<i64>)> {
        let mut relative = if self.root_bits == 32 {
            i64::from(dword(&mut row)? as i32)
        } else {
            qword(&mut row)? as i64
        };
        let mut bits = Bits { row, position: 0 };
        let id = bits.read(self.module_bits)?;
        let module = if u64::from(id) == (1_u64 << self.module_bits) - 1 {
            if self.root_bits == 32 && width == 4 {
                relative = i64::from(relative as u32);
            }
            -1
        } else if id >> (self.module_bits - 1) != 0 {
            return Err(invalid("压缩记录使用了未知的负模块序号"));
        } else {
            id as i32
        };
        let length = bits.read(self.depth_bits)? as usize + self.fixed.len();
        check_count(length, depth)?;
        let mut offsets = self.fixed.clone();
        for _ in self.fixed.len()..length {
            let units = bits.read(self.offset_bits)?;
            let value = if self.aligned { units << 2 } else { units };
            offsets.push(i64::from(value as i32));
        }
        Ok((module, relative, offsets))
    }
}

/// The fields within an entry are packed least-significant bit first. End
/// padding is unspecified. Never read through it into the following entry.
struct Bits<'a> {
    row: &'a [u8],
    position: usize,
}

impl Bits<'_> {
    fn read(&mut self, count: u8) -> Result<u32> {
        let mut value = 0u32;
        for index in 0..count {
            let byte = self
                .row
                .get(self.position / 8)
                .ok_or_else(|| invalid("压缩记录不完整"))?;
            value |= u32::from((byte >> (self.position % 8)) & 1) << index;
            self.position += 1;
        }
        Ok(value)
    }
}

fn ordered_parts<'a>(
    main: &LegacyFile,
    parts: &'a [LegacyFile],
    entry_size: usize,
) -> Result<(Vec<&'a LegacyFile>, usize)> {
    if !(1..=MAX_PARTS).contains(&parts.len()) {
        return Err(invalid(format!(
            "请明确选择 1 至 {MAX_PARTS} 个配套 .results 分片"
        )));
    }
    let prefix = format!("{}.results.", main.name()?);
    let mut ordered = BTreeMap::new();
    let mut bytes = 0;
    for (i, part) in parts.iter().enumerate() {
        main.require_sibling(part)?;
        let bad =
            || invalid("分片名称应为主文件名加 .results.十六进制编号 或 .results.child十进制编号");
        let suffix = part.name()?.strip_prefix(&prefix).ok_or_else(bad)?;
        let (group, digits, radix) = suffix
            .strip_prefix("child")
            .map_or((1, suffix, 16), |s| (0, s, 10));
        if digits.is_empty() || digits.len() > 16 || !digits.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(bad());
        }
        let id = u64::from_str_radix(digits, radix).map_err(|_| bad())?;
        if ordered.insert((group, id), part).is_some()
            || parts[..i].iter().any(|prior| part.same_file(prior))
        {
            return Err(invalid("不能重复选取同一分片文件或分片编号"));
        }
        if !part.size().is_multiple_of(entry_size as u64) {
            return Err(invalid("分片末尾存在不完整的指针记录"));
        }
        if part.size() > MAX_DATA as u64 - bytes {
            return Err(invalid("指针分片总计不能超过 128 MiB"));
        }
        bytes += part.size();
    }
    let total = (bytes as usize) / entry_size;
    if total > MAX_ROWS {
        return Err(invalid("指针输入超过 100 万行"));
    }
    Ok((ordered.into_values().collect(), total))
}

/// Verify only the caller's explicit parts. The pointer header never records
/// their total number, so this does not claim to have located the entire set.
pub fn import_pointers(
    image: &Snapshot,
    main: &LegacyFile,
    parts: &[LegacyFile],
    settings: &PointerSettings,
    progress: &Progress,
) -> Result<PointerImport> {
    progress.check()?;
    check_width(image, settings.pointer_width)?;
    image.offset(settings.target)?;
    let header = PointerHeader::load(main)?;
    let bases = header.bases(settings)?;
    let (ordered, total) = ordered_parts(main, parts, header.entry_size)?;
    progress.begin(total)?;
    let mut results = PointerResults::default();
    for part in ordered {
        let data = part.read(MAX_DATA, progress)?;
        for block in data.chunks(BATCH * header.entry_size) {
            progress.check()?;
            let candidates = block
                .chunks_exact(header.entry_size)
                .map(|row| header.decode(row, &bases, settings.pointer_width))
                .collect::<Result<Vec<_>>>()?;
            let verified = recheck_pointers(
                image,
                settings.target,
                &candidates,
                settings.pointer_width,
                &Progress::default(),
            )?;
            if results.paths.len() + verified.len() > MAX_POINTER_RESULTS {
                return Err(invalid(format!(
                    "有效链超过 {MAX_POINTER_RESULTS} 条，请减少所选分片"
                )));
            }
            results.paths.extend(verified);
            progress.advance(candidates.len());
        }
    }
    let set = PointerSet::new(image, settings.target, settings.pointer_width, results)?;
    main.verify()?;
    for part in parts {
        part.verify()?;
    }
    progress.finish()?;
    Ok(PointerImport { set, total, header })
}
