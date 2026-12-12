use ce_core::{
    Kind, Snapshot, StructureField, ValueType, disassemble, inspect_binary, inspect_binary_file,
    read_structure,
};

#[test]
fn decodes_x86_in_both_modes_and_retains_invalid_tail() {
    let image = Snapshot::new(0x140000000, vec![0x48, 0x89, 0xd8, 0xc3, 0x0f]).unwrap();
    let rows = disassemble(&image, image.base(), image.len(), 64, 10).unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].address, image.base());
    assert_eq!(rows[0].bytes, [0x48, 0x89, 0xd8]);
    assert!(rows[0].text.starts_with("mov "));
    assert!(rows[0].text.contains("rax"));
    assert_eq!(rows[1].text, "ret");
    assert_eq!(rows[2].address, image.base() + 4);
    assert_eq!(rows[2].bytes, [0x0f]);
    assert!(!rows[2].valid);
    let rows = disassemble(&image, image.base(), image.len(), 32, 2).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].text, "dec eax");
    assert!(rows[1].text.contains("eax"));
    assert!(disassemble(&image, image.base(), image.len(), 16, 10).is_err());
    assert!(disassemble(&image, image.base(), image.len() + 1, 64, 10).is_err());
    let edge = Snapshot::new(u64::MAX, vec![0xc3]).unwrap();
    assert_eq!(
        disassemble(&edge, u64::MAX, 1, 64, 1).unwrap()[0].address,
        u64::MAX
    );
}

#[test]
fn reports_structure_values_and_errors_independently() {
    let snapshot = Snapshot::new(0x10, vec![10, 0, 0, 0, 0xff, 0xff]).unwrap();
    let fields = [
        StructureField {
            name: "编号".to_owned(),
            offset: -4,
            value_type: ValueType::new(Kind::U32, 1).unwrap(),
            show_hex: false,
        },
        StructureField {
            name: "标志".to_owned(),
            offset: 0,
            value_type: ValueType::new(Kind::U16, 1).unwrap(),
            show_hex: true,
        },
        StructureField {
            name: "范围内起点但长度不足".to_owned(),
            offset: 1,
            value_type: ValueType::new(Kind::U16, 1).unwrap(),
            show_hex: false,
        },
        StructureField {
            name: "溢出".to_owned(),
            offset: i64::MIN,
            value_type: ValueType::new(Kind::U16, 1).unwrap(),
            show_hex: false,
        },
    ];
    let rows = read_structure(&snapshot, 0x14, &fields);
    assert_eq!(rows[0].address, Some(0x10));
    assert_eq!(rows[0].value.as_deref(), Some("10"));
    assert_eq!(rows[1].value.as_deref(), Some("FFFF"));
    assert_eq!(rows[2].address, Some(0x15));
    assert!(rows[2].error.is_some());
    assert_eq!(rows[3].address, None);
    assert!(rows[3].error.is_some());
}

#[test]
fn inspects_elf_sections_without_treating_nobits_as_file_data() {
    let elf = sample_elf();
    let info = inspect_binary(&elf).unwrap();
    assert_eq!(info.format, "ELF");
    assert_eq!(info.architecture, "X86_64");
    assert_eq!(info.kind, "Relocatable");
    assert!(info.little_endian && info.is_64);
    let text = info
        .sections
        .iter()
        .find(|section| section.name == ".text")
        .unwrap();
    assert_eq!(text.address, 0x1010);
    assert_eq!(text.file_offset, Some(0x40));
    assert_eq!(text.file_size, Some(1));
    let bss = info
        .sections
        .iter()
        .find(|section| section.name == ".bss")
        .unwrap();
    assert_eq!(bss.file_offset, None);
    assert_eq!(bss.size, 4);
    let temp = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(temp.path(), &elf).unwrap();
    assert_eq!(inspect_binary_file(temp.path()).unwrap(), info);
    assert!(inspect_binary(b"arbitrary bytes").is_err());
    let mut malformed = elf;
    put_u64(&mut malformed, 0xc0 + 24, u64::MAX);
    assert!(inspect_binary(&malformed).is_err());
}

#[test]
fn maps_thin_macho_entry_to_virtual_address() {
    let mut data = vec![0; 0x100];
    put_u32(&mut data, 0, 0xfeedfacf);
    put_u32(&mut data, 4, 0x01000007);
    put_u32(&mut data, 8, 3);
    put_u32(&mut data, 12, 2);
    put_u32(&mut data, 16, 2);
    put_u32(&mut data, 20, 96);

    put_u32(&mut data, 32, 0x19);
    put_u32(&mut data, 36, 72);
    data[40..46].copy_from_slice(b"__TEXT");
    put_u64(&mut data, 56, 0x100000000);
    put_u64(&mut data, 64, 0x1000);
    put_u64(&mut data, 80, 0x100);
    put_u32(&mut data, 88, 5);
    put_u32(&mut data, 92, 5);

    put_u32(&mut data, 104, 0x80000028);
    put_u32(&mut data, 108, 24);
    put_u64(&mut data, 112, 0xe0);
    let info = inspect_binary(&data).unwrap();
    assert_eq!(info.format, "Mach-O");
    assert_eq!(info.entry_point, 0x1000000e0);
    put_u64(&mut data, 112, 0x1000);
    assert!(inspect_binary(&data).is_err());
}

fn sample_elf() -> Vec<u8> {
    let mut data = vec![0; 0x180];
    data[..7].copy_from_slice(b"\x7FELF\x02\x01\x01");
    put_u16(&mut data, 16, 1);
    put_u16(&mut data, 18, 62);
    put_u32(&mut data, 20, 1);
    put_u64(&mut data, 40, 0x80);
    put_u16(&mut data, 52, 64);
    put_u16(&mut data, 58, 64);
    put_u16(&mut data, 60, 4);
    put_u16(&mut data, 62, 3);
    data[0x40] = 0xc3;
    let names = b"\0.text\0.bss\0.shstrtab\0";
    data[0x48..0x48 + names.len()].copy_from_slice(names);

    let text = 0xc0;
    put_u32(&mut data, text, 1);
    put_u32(&mut data, text + 4, 1);
    put_u64(&mut data, text + 8, 6);
    put_u64(&mut data, text + 16, 0x1010);
    put_u64(&mut data, text + 24, 0x40);
    put_u64(&mut data, text + 32, 1);
    put_u64(&mut data, text + 48, 1);

    let bss = 0x100;
    put_u32(&mut data, bss, 7);
    put_u32(&mut data, bss + 4, 8);
    put_u64(&mut data, bss + 8, 3);
    put_u64(&mut data, bss + 16, 0x1014);
    put_u64(&mut data, bss + 24, 0x41);
    put_u64(&mut data, bss + 32, 4);
    put_u64(&mut data, bss + 48, 1);

    let strings = 0x140;
    put_u32(&mut data, strings, 12);
    put_u32(&mut data, strings + 4, 3);
    put_u64(&mut data, strings + 24, 0x48);
    put_u64(&mut data, strings + 32, names.len() as u64);
    put_u64(&mut data, strings + 48, 1);
    data
}

fn put_u16(data: &mut [u8], offset: usize, value: u16) {
    data[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(data: &mut [u8], offset: usize, value: u32) {
    data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(data: &mut [u8], offset: usize, value: u64) {
    data[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}
