//! JVM ClassFile framing (JVMS §4). Attributes, including Code and annotations,
//! are opaque length-delimited bytes. Only declaration strings are decoded.

use super::{
    Budget, ManagedFile, ManagedFormat, ManagedMember, ManagedType, Reader, append, invalid,
    validate_name,
};
use crate::Result;
use std::borrow::Cow;

impl Reader<'_> {
    fn be16(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(self.array()?))
    }

    fn be32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.array()?))
    }
}

#[derive(Clone, Copy)]
enum Constant<'a> {
    Text(&'a [u8]),
    Class(u16),
    Other,
}

struct Pool<'a>(Vec<Constant<'a>>);

impl<'a> Pool<'a> {
    fn read(input: &mut Reader<'a>) -> Result<Self> {
        let count = input.be16()? as usize;
        if count == 0 {
            return Err(invalid("Java 常量池缺少保留项"));
        }
        let mut items = vec![Constant::Other; count];
        let mut id = 1;
        while id < count {
            match input.byte()? {
                1 => {
                    let n = input.be16()? as usize;
                    items[id] = Constant::Text(input.take(n)?);
                }
                7 => items[id] = Constant::Class(input.be16()?),
                5 | 6 => {
                    input.take(8)?;
                    id += 1;
                    if id == count {
                        return Err(invalid("Java 双槽常量越界"));
                    }
                }
                tag => {
                    input.take(match tag {
                        3 | 4 | 9..=12 | 17 | 18 => 4,
                        8 | 16 | 19 | 20 => 2,
                        15 => 3,
                        _ => return Err(invalid("不支持的 Java 常量类型")),
                    })?;
                }
            }
            id += 1;
        }
        Ok(Self(items))
    }

    fn text(&self, index: u16) -> Result<&'a [u8]> {
        match self.0.get(index as usize) {
            Some(Constant::Text(bytes)) => Ok(bytes),
            _ => Err(invalid("Java 文本索引无效")),
        }
    }

    fn name(&self, index: u16) -> Result<Cow<'a, str>> {
        let bytes = self.text(index)?;
        if bytes.len() > super::MAX_SIGNATURE {
            return Err(invalid("Java 名称或描述符过长"));
        }
        let name = modified_utf8(bytes)?;
        validate_name(&name)?;
        Ok(name)
    }

    fn class_name(&self, index: u16) -> Result<Cow<'a, str>> {
        match self.0.get(index as usize) {
            Some(Constant::Class(id)) => self.name(*id),
            _ => Err(invalid("Java 类索引无效")),
        }
    }

    fn attributes(&self, input: &mut Reader<'a>, allowance: &mut usize) -> Result<()> {
        let count = input.be16()? as usize;
        *allowance = allowance
            .checked_sub(count)
            .ok_or_else(|| invalid("Java 属性数量过多"))?;
        for _ in 0..count {
            self.text(input.be16()?)?;
            let len = input.be32()? as usize;
            input.take(len)?;
        }
        Ok(())
    }

    fn members(
        &self,
        input: &mut Reader<'a>,
        methods: bool,
        budget: &mut Budget,
        attributes: &mut usize,
    ) -> Result<Vec<ManagedMember>> {
        let count = input.be16()? as usize;
        if count > input.0.len() / 8 {
            return Err(invalid("Java 成员数超过文件长度"));
        }
        let mut members = Vec::with_capacity(count);
        for _ in 0..count {
            let flags = input.be16()?;
            let name = budget.name(&self.name(input.be16()?)?)?;
            let raw = self.text(input.be16()?)?;
            if raw.len() > super::MAX_SIGNATURE {
                return Err(invalid("Java 描述符过长"));
            }
            let signature = descriptor(&modified_utf8(raw)?, methods)?;
            budget.charge(signature.len())?;
            self.attributes(input, attributes)?;
            members.push(ManagedMember {
                name,
                flags,
                signature,
            });
        }
        Ok(members)
    }
}

/// Modified UTF-8 stores Unicode supplementary characters as two UTF-16
/// surrogates, each encoded with three bytes. Literal zero is not valid.
fn modified_utf8(bytes: &[u8]) -> Result<Cow<'_, str>> {
    let reject = || invalid("Java 修改版 UTF-8 编码无效");
    if !bytes.iter().any(|&b| matches!(b, 0 | 0xc0 | 0xed | 0xf0..)) {
        return std::str::from_utf8(bytes)
            .map(Cow::Borrowed)
            .map_err(|_| reject());
    }
    let mut input = Reader(bytes);
    let mut units = Vec::with_capacity(bytes.len());
    let continuation = |input: &mut Reader<'_>| -> Result<u16> {
        let b = input.byte()?;
        if b & 0xc0 != 0x80 {
            return Err(reject());
        }
        Ok((b & 0x3f).into())
    };
    while !input.0.is_empty() {
        let first = input.byte()?;
        let unit = match first {
            1..=0x7f => u16::from(first),
            0xc0 if continuation(&mut input)? == 0 => 0,
            0xc2..=0xdf => (u16::from(first & 31) << 6) | continuation(&mut input)?,
            0xe0..=0xef => {
                let value = (u16::from(first & 15) << 12)
                    | (continuation(&mut input)? << 6)
                    | continuation(&mut input)?;
                if value < 0x800 {
                    return Err(reject());
                }
                value
            }
            _ => return Err(reject()),
        };
        units.push(unit);
    }
    String::from_utf16(&units)
        .map(Cow::Owned)
        .map_err(|_| reject())
}

fn descriptor(text: &str, method: bool) -> Result<String> {
    let mut input = Reader(text.as_bytes());
    let mut result = String::new();
    if method {
        if input.byte()? != b'(' {
            return Err(invalid("Java 方法描述符缺少参数"));
        }
        result.push('(');
        let mut params = 0;
        while input.0.first() != Some(&b')') {
            if params > 0 {
                append(&mut result, ", ")?;
            }
            params += java_type(&mut input, &mut result, false)?;
            if params > 255 {
                return Err(invalid("Java 方法参数槽超出上限"));
            }
        }
        input.take(1)?;
        append(&mut result, ") -> ")?;
    }
    java_type(&mut input, &mut result, method)?;
    if !input.0.is_empty() {
        return Err(invalid("Java 描述符存在多余内容"));
    }
    Ok(result)
}

fn java_type(input: &mut Reader<'_>, out: &mut String, allow_void: bool) -> Result<usize> {
    let mut depth = 0;
    while input.0.first() == Some(&b'[') {
        input.take(1)?;
        depth += 1;
        if depth > 255 {
            return Err(invalid("Java 数组维数超出上限"));
        }
    }
    let tag = input.byte()?;
    let ty = match tag {
        b'V' if allow_void && depth == 0 => "void",
        b'B' => "byte",
        b'C' => "char",
        b'D' => "double",
        b'F' => "float",
        b'I' => "int",
        b'J' => "long",
        b'S' => "short",
        b'Z' => "boolean",
        b'L' => {
            let n = input
                .0
                .iter()
                .position(|&b| b == b';')
                .ok_or_else(|| invalid("Java 对象类型不完整"))?;
            let name =
                std::str::from_utf8(input.take(n)?).map_err(|_| invalid("Java 对象名称无效"))?;
            validate_name(name)?;
            if name.contains(['.', '[']) || name.split('/').any(str::is_empty) {
                return Err(invalid("Java 对象名称无效"));
            }
            append(out, &name.replace('/', "."))?;
            input.take(1)?;
            ""
        }
        _ => return Err(invalid("Java 成员类型描述符无效")),
    };
    append(out, ty)?;
    for _ in 0..depth {
        append(out, "[]")?;
    }
    Ok(if depth == 0 && matches!(tag, b'J' | b'D') {
        2
    } else {
        1
    })
}

pub(super) fn parse(data: &[u8]) -> Result<ManagedFile> {
    let mut input = Reader(data);
    input.take(4)?;
    let minor = input.be16()?;
    let major = input.be16()?;
    if major < 45 {
        return Err(invalid("Java class 版本无效"));
    }
    let pool = Pool::read(&mut input)?;
    let mut budget = Budget::default();
    let mut allowance = 1_048_576;
    let flags = u32::from(input.be16()?);
    let internal = pool.class_name(input.be16()?)?;
    let name = budget.name(&internal.replace('/', "."))?;
    let parent = input.be16()?;
    if parent != 0 {
        pool.class_name(parent)?;
    } else if internal != "java/lang/Object" && flags & 0x8000 == 0 {
        return Err(invalid("Java 父类索引无效"));
    }
    for _ in 0..input.be16()? {
        let reference = pool.class_name(input.be16()?)?;
        budget.charge(reference.len())?;
    }
    let fields = pool.members(&mut input, false, &mut budget, &mut allowance)?;
    let methods = pool.members(&mut input, true, &mut budget, &mut allowance)?;
    pool.attributes(&mut input, &mut allowance)?;
    if !input.0.is_empty() {
        return Err(invalid("Java class 尾部有多余字节"));
    }
    Ok(ManagedFile {
        format: ManagedFormat::Java,
        version: format!("{major}.{minor}"),
        types: vec![ManagedType {
            name,
            flags,
            fields,
            methods,
        }],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_and_descriptors() {
        assert_eq!(
            modified_utf8(&[0xed, 0xa0, 0xbd, 0xed, 0xb8, 0x80]).unwrap(),
            "😀"
        );
        assert_eq!(modified_utf8(&[0xc0, 0x80]).unwrap(), "\0");
        assert!(modified_utf8(&[0xed, 0xac, 0x80]).is_err());
        assert!(modified_utf8(&[0xf0, 0x9f, 0x98, 0x80]).is_err());
        assert_eq!(
            descriptor("(JZ[L数据/记录;)[[I", true).unwrap(),
            "(long, boolean, 数据.记录[]) -> int[][]"
        );
        for bad in [
            "(IJ",
            "(V)I",
            "()[V",
            "(L;)V",
            "()VV",
            "([[I)V(",
            "(Lx//y;)V",
        ] {
            assert!(descriptor(bad, true).is_err());
        }
        assert!(descriptor(&format!("({})I", "J".repeat(128)), true).is_err());
    }
}
