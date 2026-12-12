//! ECMA-335 II.23.2 declaration signatures. Generic numbers are deliberately
//! local to the signature. External assemblies and TypeSpec bodies are opaque.

use super::{Reader, append, invalid};
use crate::Result;

pub(super) struct Names {
    pub(super) definitions: Vec<String>,
    pub(super) references: Vec<String>,
    pub(super) specs: usize,
}

impl Names {
    fn named(&self, token: usize, output: &mut String) -> Result<()> {
        let row = (token >> 2)
            .checked_sub(1)
            .ok_or_else(|| invalid(".NET 类型索引为零"))?;
        let name = match token & 3 {
            0 => self.definitions.get(row),
            1 => self.references.get(row),
            2 if row < self.specs => return append(output, &format!("TypeSpec#{}", row + 1)),
            _ => None,
        };
        append(
            output,
            name.ok_or_else(|| invalid(".NET 类型签名的索引无效"))?,
        )
    }

    pub(super) fn signature(&self, bytes: &[u8], method: bool) -> Result<String> {
        let mut input = Reader(bytes);
        let mut out = String::new();
        if method {
            self.method(&mut input, &mut out, 0)?;
        } else {
            if input.byte()? != 6 {
                return Err(invalid(".NET 字段签名标记无效"));
            }
            self.ty(&mut input, &mut out, 0, false)?;
        }
        if !input.0.is_empty() {
            return Err(invalid(".NET 签名尾部有多余字节"));
        }
        Ok(out)
    }

    fn method(&self, input: &mut Reader<'_>, out: &mut String, depth: usize) -> Result<()> {
        let kind = input.byte()?;
        if kind & 0x80 != 0 || !matches!(kind & 15, 0..=5 | 9 | 11) {
            return Err(invalid(".NET 方法调用约定无效"));
        }
        if kind & 0x10 != 0 {
            let args = input.compressed()?;
            append(out, &format!("<{args}>"))?;
        }
        let count = input.compressed()?;
        // Return type comes first in the blob. Append it last in the display.
        let mut result = String::new();
        self.ty(input, &mut result, depth + 1, true)?;
        self.list(input, out, depth, count, "(", ") -> ")?;
        append(out, &result)
    }

    fn list(
        &self,
        input: &mut Reader<'_>,
        out: &mut String,
        depth: usize,
        count: usize,
        start: &str,
        end: &str,
    ) -> Result<()> {
        if count > 4096 || count > input.0.len() {
            return Err(invalid(".NET 类型参数数目过多或签名截断"));
        }
        append(out, start)?;
        for i in 0..count {
            if i != 0 {
                append(out, ", ")?;
            }
            self.ty(input, out, depth + 1, false)?;
        }
        append(out, end)
    }

    fn ty(
        &self,
        input: &mut Reader<'_>,
        out: &mut String,
        depth: usize,
        void_ok: bool,
    ) -> Result<()> {
        if depth > 32 {
            return Err(invalid(".NET 类型签名嵌套过深"));
        }
        let tag = input.byte()?;
        let simple = match tag {
            1 if void_ok => "void",
            2 => "bool",
            3 => "char",
            4 => "sbyte",
            5 => "byte",
            6 => "short",
            7 => "ushort",
            8 => "int",
            9 => "uint",
            10 => "long",
            11 => "ulong",
            12 => "float",
            13 => "double",
            14 => "string",
            15 | 16 | 29 => {
                self.ty(input, out, depth + 1, tag == 15)?;
                match tag {
                    15 => "*",
                    16 => "&",
                    _ => "[]",
                }
            }
            17 | 18 => return self.named(input.compressed()?, out),
            19 | 30 => {
                append(out, if tag == 19 { "!" } else { "!!" })?;
                return append(out, &input.compressed()?.to_string());
            }
            20 => {
                self.ty(input, out, depth + 1, false)?;
                let rank = input.compressed()?;
                if !(1..=32).contains(&rank) {
                    return Err(invalid(".NET 数组维度无效"));
                }
                // Explicit lengths and signed bounds are not part of the label.
                for _ in 0..2 {
                    let n = input.compressed()?;
                    if n > rank {
                        return Err(invalid(".NET 数组边界无效"));
                    }
                    for _ in 0..n {
                        input.compressed()?;
                    }
                }
                if rank == 1 {
                    "[*]"
                } else {
                    return append(out, &format!("[{}]", ",".repeat(rank - 1)));
                }
            }
            21 => {
                if !matches!(input.byte()?, 17 | 18) {
                    return Err(invalid(".NET 泛型类型标记无效"));
                }
                self.named(input.compressed()?, out)?;
                let n = input.compressed()?;
                return self.list(input, out, depth, n, "<", ">");
            }
            22 => "typedref",
            24 => "nint",
            25 => "nuint",
            27 => {
                append(out, "fn ")?;
                return self.method(input, out, depth + 1);
            }
            28 => "object",
            31 | 32 => {
                append(out, if tag == 31 { "modreq(" } else { "modopt(" })?;
                self.named(input.compressed()?, out)?;
                append(out, ") ")?;
                return self.ty(input, out, depth + 1, void_ok);
            }
            _ => return Err(invalid(".NET 声明含有未知类型签名")),
        };
        append(out, simple)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_type_tags_and_bounds_recursive_array_types() {
        let names = Names {
            definitions: vec!["Data".into()],
            references: vec!["List".into()],
            specs: 0,
        };
        assert_eq!(
            names
                .signature(&[6, 21, 18, 5, 1, 29, 17, 4], false)
                .unwrap(),
            "List<Data[]>"
        );
        assert_eq!(
            names.signature(&[0, 1, 1, 16, 8], true).unwrap(),
            "(int&) -> void"
        );
        assert!(names.signature(&[6, 18, 9], false).is_err());
        let mut too_deep = vec![6];
        too_deep.extend([29; 64]);
        too_deep.push(2);
        assert!(names.signature(&too_deep, false).is_err());
    }
}
