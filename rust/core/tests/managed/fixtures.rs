//! Hand-authored structural fixtures. No method bodies or external files.
pub fn java() -> Vec<u8> {
    let mut b = vec![0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 65, 0, 10];
    for name in [
        "demo/记录",
        "java/lang/Object",
        "count",
        "I",
        "values",
        "(J)[D",
        "SourceFile",
    ] {
        b.push(1);
        b.extend_from_slice(&(name.len() as u16).to_be_bytes());
        b.extend_from_slice(name.as_bytes());
    }
    b.extend([7, 0, 1, 7, 0, 2]);
    for word in [
        0x421u16, 8, 9, 0, // abstract class, name, parent, interface count
        1, 9, 3, 4, 0, // public static int count
        1, 0x401, 5, 6, 0, // public abstract double[] values(long)
        0, // class attributes
    ] {
        b.extend(word.to_be_bytes());
    }
    b
}

fn put16(data: &mut [u8], offset: usize, n: u16) {
    data[offset..offset + 2].copy_from_slice(&n.to_le_bytes());
}
fn put32(data: &mut [u8], offset: usize, n: u32) {
    data[offset..offset + 4].copy_from_slice(&n.to_le_bytes());
}

pub fn pe(wide: bool) -> Vec<u8> {
    let mut data = vec![0; 0x600];
    data[..2].copy_from_slice(b"MZ");
    put32(&mut data, 60, 128);
    data[128..132].copy_from_slice(b"PE\0\0");
    put16(&mut data, 132, if wide { 0x8664 } else { 0x14c });
    put16(&mut data, 134, 1);
    let header = if wide { 240 } else { 224 };
    put16(&mut data, 148, header as u16);
    put16(&mut data, 152, if wide { 0x20b } else { 0x10b });
    let section = 152 + header;
    put32(&mut data, section - 132, 16);
    put32(&mut data, section - 16, 0x2000);
    put32(&mut data, section - 12, 72);
    data[section..section + 5].copy_from_slice(b".meta");
    for (key, n) in [(8, 1024), (12, 0x2000), (16, 1024), (20, 0x200)] {
        put32(&mut data, section + key, n);
    }
    put32(&mut data, 0x200, 72);
    put32(&mut data, 0x208, 0x2080);
    put32(&mut data, 0x20c, 0x180);
    let md = &mut data[0x280..0x400];
    md[..4].copy_from_slice(b"BSJB");
    put16(md, 4, 1);
    put16(md, 6, 1);
    put32(md, 12, 12);
    md[16..26].copy_from_slice(b"v4.0.30319");
    put16(md, 30, 4);
    for (h, name, offset, size) in [
        (32, "#~", 96, 160),
        (44, "#Strings", 256, 96),
        (64, "#Blob", 352, 16),
        (80, "#GUID", 368, 16),
    ] {
        put32(md, h, offset);
        put32(md, h + 4, size);
        md[h + 8..h + 8 + name.len()].copy_from_slice(name.as_bytes());
    }
    let strings = b"\0Sample.dll\0<Module>\0Scene\0Demo\0Inner\0Count\0Reset\0Get\0";
    md[256..256 + strings.len()].copy_from_slice(strings);
    md[352..365].copy_from_slice(&[0, 2, 6, 8, 3, 0x20, 0, 1, 4, 0x20, 1, 14, 8]);
    let t = &mut md[96..256];
    t[4] = 2;
    t[7] = 1;
    let mask = (1_u64 << 41) | 0x55;
    t[8..16].copy_from_slice(&mask.to_le_bytes());
    for (i, count) in [1, 3, 1, 2, 1].into_iter().enumerate() {
        put32(t, 24 + 4 * i, count);
    }
    let mut at = 44;
    for word in [
        0, 1, 1, 0, 0, // Module
        0, 0, 12, 0, 0, 1, 1, // <Module>
        1, 0, 21, 27, 0, 1, 1, // Demo.Scene
        2, 0, 32, 0, 0, 2, 2, // nested Inner
        0x16, 38, 1, // static int Count
        0, 0, 0, 6, 44, 4, 1, // void Reset()
        0, 0, 0, 6, 50, 8, 1, // string Get(int)
        3, 2, // nested link
    ] {
        put16(t, at, word);
        at += 2;
    }
    data
}
