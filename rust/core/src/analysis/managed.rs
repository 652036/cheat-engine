//! Static class declarations in a single file. No loader, bytecode interpreter,
//! process access, or resolution of dependency names through the filesystem.

mod cli_image;
mod jvm;

use crate::{Error, MAX_SNAPSHOT_LEN, Result};
use serde::Serialize;

pub const MAX_MANAGED_TYPES: usize = 65_536;
pub const MAX_MANAGED_MEMBERS: usize = 131_072;
const MAX_NAME: usize = 4096;
const MAX_SIGNATURE: usize = 16 * 1024;
const TEXT_BUDGET: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ManagedFormat {
    DotNet,
    Java,
}

impl ManagedFormat {
    pub fn label(self) -> &'static str {
        match self {
            Self::DotNet => ".NET / Mono",
            Self::Java => "Java",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ManagedFile {
    pub format: ManagedFormat,
    /// CLI metadata runtime string, or JVM class file major.minor version.
    pub version: String,
    pub types: Vec<ManagedType>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ManagedType {
    pub name: String,
    pub flags: u32,
    pub fields: Vec<ManagedMember>,
    pub methods: Vec<ManagedMember>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ManagedMember {
    pub name: String,
    pub flags: u16,
    /// Declared type, or argument types and return type for a method.
    pub signature: String,
}

impl ManagedMember {
    pub fn is_static(&self, source: ManagedFormat) -> bool {
        let mask = match source {
            ManagedFormat::DotNet => 0x10,
            ManagedFormat::Java => 8,
        };
        self.flags & mask != 0
    }
}

impl ManagedFile {
    pub fn member_count(&self) -> usize {
        self.types
            .iter()
            .map(|t| t.fields.len() + t.methods.len())
            .sum()
    }
}

/// Read type definitions, declared fields and declared methods. Descriptors
/// refer to local metadata only. This is not an executable validity check.
pub fn inspect_managed(data: &[u8]) -> Result<ManagedFile> {
    if data.len() > MAX_SNAPSHOT_LEN {
        return Err(invalid("输入文件超过 512 MiB"));
    }
    if data.starts_with(b"MZ") {
        cli_image::parse(data)
    } else if data.starts_with(&[0xca, 0xfe, 0xba, 0xbe]) {
        jvm::parse(data)
    } else {
        Err(invalid("需要 .NET 托管 PE 或单个 Java .class 文件"))
    }
}

fn invalid(message: &str) -> Error {
    Error::Invalid(format!("托管类型 · {message}"))
}

/// Bound repeated references as well as individual strings. A tiny string heap
/// can otherwise expand into gigabytes of repeated member names.
#[derive(Default)]
struct Budget(usize);

impl Budget {
    fn charge(&mut self, size: usize) -> Result<()> {
        if size > TEXT_BUDGET - self.0 {
            return Err(invalid("类型、成员和签名文本总量超出限制"));
        }
        self.0 += size;
        Ok(())
    }

    fn name(&mut self, value: &str) -> Result<String> {
        validate_name(value)?;
        self.charge(value.len())?;
        Ok(value.to_owned())
    }
}

fn validate_name(value: &str) -> Result<()> {
    if value.is_empty() || value.len() > MAX_NAME
        || value.chars().any(|c| c.is_control() || matches!(c,
            '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
    {
        return Err(invalid("名称为空、过长或包含控制字符"));
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (head, tail) = self
            .0
            .split_at_checked(n)
            .ok_or_else(|| invalid("文件截断或声明长度越界"))?;
        self.0 = tail;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        self.take(N)?.try_into().map_err(|_| invalid("文件截断"))
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
}

fn append(text: &mut String, part: &str) -> Result<()> {
    if part.len() > MAX_SIGNATURE - text.len() {
        return Err(invalid("成员类型签名过长"));
    }
    text.push_str(part);
    Ok(())
}
