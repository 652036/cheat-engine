//! Fixed-width text fields used by older Windows files.
//!
//! None of these conversions use the machine's locale or silently insert
//! replacement characters. GBK is checked separately because WHATWG decoders
//! intentionally support GB18030 sequences when decoding a GBK label.
use crate::{Error, Result};
use std::{borrow::Cow, fmt, str::FromStr};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum LegacyEncoding {
    Gbk,
    Gb18030,
    Big5,
    Windows1252,
    ShiftJis,
}

impl LegacyEncoding {
    pub const ALL: [Self; 5] = [
        Self::Gbk,
        Self::Gb18030,
        Self::Big5,
        Self::Windows1252,
        Self::ShiftJis,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Gbk => "GBK",
            Self::Gb18030 => "GB18030",
            Self::Big5 => "Big5",
            Self::Windows1252 => "Windows-1252",
            Self::ShiftJis => "Shift_JIS",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Gbk => "gbk",
            Self::Gb18030 => "gb18030",
            Self::Big5 => "big5",
            Self::Windows1252 => "windows-1252",
            Self::ShiftJis => "shift_jis",
        }
    }

    pub const fn code_page(self) -> u32 {
        match self {
            Self::Gbk => 936,
            Self::Gb18030 => 54936,
            Self::Big5 => 950,
            Self::Windows1252 => 1252,
            Self::ShiftJis => 932,
        }
    }

    fn codec(self) -> &'static encoding_rs::Encoding {
        match self {
            Self::Gbk => encoding_rs::GBK,
            Self::Gb18030 => encoding_rs::GB18030,
            Self::Big5 => encoding_rs::BIG5,
            Self::Windows1252 => encoding_rs::WINDOWS_1252,
            Self::ShiftJis => encoding_rs::SHIFT_JIS,
        }
    }

    /// Decode the exact supplied byte slice; callers choose any NUL boundary.
    pub fn decode(self, data: &[u8]) -> Option<Cow<'_, str>> {
        if self == Self::Gbk && !valid_gbk_units(data) {
            return None;
        }
        self.codec()
            .decode_without_bom_handling_and_without_replacement(data)
    }

    /// Round-trip validation also catches ambiguous mappings such as Shift_JIS
    /// encoding a yen sign to the byte used to decode a backslash.
    pub fn encode(self, text: &str) -> Result<Vec<u8>> {
        super::check_value_text_len(text)?;
        let (encoded, _, errors) = self.codec().encode(text);
        if errors || self.decode(&encoded).as_deref() != Some(text) {
            return Err(Error::Invalid(format!(
                "文本无法无损转换为 {}，请检查字符或更换编码",
                self.label()
            )));
        }
        Ok(encoded.into_owned())
    }
}

fn valid_gbk_units(mut data: &[u8]) -> bool {
    while let Some((&first, rest)) = data.split_first() {
        data = rest;
        if first <= 0x80 {
            continue;
        }
        if first == 0xff {
            return false;
        }
        let Some((&trail, rest)) = data.split_first() else {
            return false;
        };
        if !matches!(trail,0x40..=0x7e|0x80..=0xfe) {
            return false;
        }
        data = rest;
    }
    true
}

impl fmt::Display for LegacyEncoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for LegacyEncoding {
    type Err = Error;
    fn from_str(text: &str) -> Result<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "gbk" | "cp936" | "936" => Ok(Self::Gbk),
            "gb18030" | "gb-18030" | "cp54936" | "54936" => Ok(Self::Gb18030),
            "big5" | "big-5" | "cp950" | "950" => Ok(Self::Big5),
            "windows-1252" | "windows1252" | "cp1252" | "1252" => Ok(Self::Windows1252),
            "shift_jis" | "shift-jis" | "sjis" | "cp932" | "932" => Ok(Self::ShiftJis),
            _ => Err(Error::Invalid(format!("不支持的代码页：{text}"))),
        }
    }
}
