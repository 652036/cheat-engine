//! Versioned, non-executable pointer paths. A set contains only geometry and
//! root-relative addresses with signed offsets. No snapshot bytes or paths.
use std::{io::Read, path::Path};

use super::{
    MAX_POINTER_DEPTH, MAX_POINTER_RESULTS, PointerResults, recheck_pointers, validate_width,
};
use crate::{
    Address, AddressBase, Error, MAX_SNAPSHOT_LEN, Progress, Result, Snapshot,
    memory::open_regular, save_bytes,
};

const MAGIC: &[u8; 8] = b"CEPTR\x1a\r\n";
const VERSION: u16 = 1;
const HEADER: usize = 36;
const MAX_LEN: usize = HEADER + MAX_POINTER_RESULTS * (5 + 8 * MAX_POINTER_DEPTH) + 4;

#[derive(Clone, Debug)]
pub struct PointerSet {
    pub source_base: u64,
    pub source_len: usize,
    pub target: u64,
    pub pointer_width: usize,
    pub results: PointerResults,
}

impl PointerSet {
    pub fn new(
        image: &Snapshot,
        target: u64,
        pointer_width: usize,
        results: PointerResults,
    ) -> Result<Self> {
        let set = Self {
            source_base: image.base(),
            source_len: image.len(),
            target,
            pointer_width,
            results,
        };
        set.validate()?;
        Ok(set)
    }

    fn validate(&self) -> Result<()> {
        validate_width(self.pointer_width)?;
        if !(1..=MAX_SNAPSHOT_LEN).contains(&self.source_len)
            || self
                .source_base
                .checked_add((self.source_len - 1) as u64)
                .is_none()
            || self
                .target
                .checked_sub(self.source_base)
                .is_none_or(|offset| offset >= self.source_len as u64)
            || self.results.paths.len() > MAX_POINTER_RESULTS
        {
            return Err(invalid());
        }
        for path in &self.results.paths {
            let AddressBase::Absolute(root) = path.base else {
                return Err(invalid());
            };
            if root
                .checked_sub(self.source_base)
                .and_then(|offset| offset.checked_add(self.pointer_width as u64))
                .is_none_or(|end| end > self.source_len as u64)
                || !(1..=MAX_POINTER_DEPTH).contains(&path.offsets.len())
                || root == self.target
            {
                return Err(invalid());
            }
        }
        Ok(())
    }

    /// Re-evaluate every path on a new image. With rebase_roots the relative
    /// location of each root is preserved, the serialized pointer values are
    /// still read verbatim from the new snapshot.
    pub fn recheck(
        &self,
        image: &Snapshot,
        target: u64,
        rebase_roots: bool,
        progress: &Progress,
    ) -> Result<Self> {
        progress.check()?;
        self.validate()?;
        let adjusted;
        let paths = if rebase_roots && image.base() != self.source_base {
            adjusted = self
                .results
                .paths
                .iter()
                .filter_map(|path| {
                    let AddressBase::Absolute(root) = path.base else {
                        return None;
                    };
                    let address = image.base().checked_add(root - self.source_base)?;
                    Some(Address {
                        base: AddressBase::Absolute(address),
                        offsets: path.offsets.clone(),
                    })
                })
                .collect::<Vec<_>>();
            &adjusted
        } else {
            &self.results.paths
        };
        let paths = recheck_pointers(image, target, paths, self.pointer_width, progress)?;
        Self::new(
            image,
            target,
            self.pointer_width,
            PointerResults {
                paths,
                truncated: self.results.truncated,
            },
        )
    }

    pub fn save(&self, path: &Path, overwrite: bool) -> Result<()> {
        self.validate()?;
        let mut buf = Vec::with_capacity(HEADER + self.results.paths.len() * 13 + 4);
        buf.extend(MAGIC);
        buf.extend(VERSION.to_le_bytes());
        buf.extend([self.pointer_width as u8, u8::from(self.results.truncated)]);
        buf.extend(self.source_base.to_le_bytes());
        buf.extend((self.source_len as u32).to_le_bytes());
        buf.extend(self.target.to_le_bytes());
        buf.extend((self.results.paths.len() as u32).to_le_bytes());
        for path in &self.results.paths {
            let AddressBase::Absolute(root) = path.base else {
                return Err(invalid());
            };
            buf.extend(((root - self.source_base) as u32).to_le_bytes());
            buf.push(path.offsets.len() as u8);
            for value in &path.offsets {
                buf.extend(value.to_le_bytes());
            }
        }
        buf.extend(crc32fast::hash(&buf).to_le_bytes());
        save_bytes(path, &buf, overwrite)
    }

    pub fn load(path: &Path) -> Result<Self> {
        let file = open_regular(path)?;
        if !(HEADER as u64 + 4..=MAX_LEN as u64).contains(&file.metadata()?.len()) {
            return Err(invalid());
        }
        let mut bytes = Vec::new();
        file.take((MAX_LEN + 1) as u64).read_to_end(&mut bytes)?;
        if !(HEADER + 4..=MAX_LEN).contains(&bytes.len()) {
            return Err(invalid());
        }
        let (payload, crc) = bytes.split_at(bytes.len() - 4);
        if crc32fast::hash(payload).to_le_bytes() != crc {
            return Err(Error::Invalid("指针文件校验失败".into()));
        }
        let mut input = payload;
        if read::<8>(&mut input)? != *MAGIC || u16::from_le_bytes(read(&mut input)?) != VERSION {
            return Err(invalid());
        }
        let [width, flag] = read(&mut input)?;
        if flag > 1 {
            return Err(invalid());
        }
        validate_width(width as usize)?;
        let source_base = u64::from_le_bytes(read(&mut input)?);
        let source_len = u32::from_le_bytes(read(&mut input)?) as usize;
        let target = u64::from_le_bytes(read(&mut input)?);
        let count = u32::from_le_bytes(read(&mut input)?) as usize;
        if count > MAX_POINTER_RESULTS || count > input.len() / 13 {
            return Err(invalid());
        }
        let mut paths = Vec::with_capacity(count);
        for _ in 0..count {
            let root = source_base
                .checked_add(u32::from_le_bytes(read(&mut input)?) as u64)
                .ok_or_else(invalid)?;
            let [depth] = read(&mut input)?;
            if !(1..=MAX_POINTER_DEPTH).contains(&(depth as usize)) {
                return Err(invalid());
            }
            let offsets = (0..depth)
                .map(|_| read(&mut input).map(i64::from_le_bytes))
                .collect::<Result<Vec<_>>>()?;
            paths.push(Address {
                base: AddressBase::Absolute(root),
                offsets,
            });
        }
        if !input.is_empty() {
            return Err(invalid());
        }
        let set = Self {
            source_base,
            source_len,
            target,
            pointer_width: width as usize,
            results: PointerResults {
                paths,
                truncated: flag == 1,
            },
        };
        set.validate()?;
        Ok(set)
    }
}

fn invalid() -> Error {
    Error::Invalid("无效的 .ceptr 指针文件、地址范围或指针路径".into())
}

fn read<const N: usize>(input: &mut &[u8]) -> Result<[u8; N]> {
    let (head, remaining) = input.split_first_chunk::<N>().ok_or_else(invalid)?;
    *input = remaining;
    Ok(*head)
}
