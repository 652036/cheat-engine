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
            reference: None,
            custom_name: None,
            name: "编号".to_owned(),
            offset: -4,
            value_type: ValueType::new(Kind::U32, 1).unwrap(),
            show_hex: false,
        },
        StructureField {
            reference: None,
            custom_name: None,
            name: "标志".to_owned(),
            offset: 0,
            value_type: ValueType::new(Kind::U16, 1).unwrap(),
            show_hex: true,
        },
        StructureField {
            reference: None,
            custom_name: None,
            name: "范围内起点但长度不足".to_owned(),
            offset: 1,
            value_type: ValueType::new(Kind::U16, 1).unwrap(),
            show_hex: false,
        },
        StructureField {
            reference: None,
            custom_name: None,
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

#[test]
fn embedded_symbols_map_to_only_their_backing_bytes_and_escape_control_names() {
    let mut data = sample_elf();
    data.resize(0x260, 0);
    put_u16(&mut data, 60, 6);
    let names = b"\0.text\0.bss\0.shstrtab\0.symtab\0.strtab\0";
    data[0x48..0x48 + names.len()].copy_from_slice(names);
    put_u64(&mut data, 0x140 + 32, names.len() as u64);
    let sym = 0x180;
    put_u32(&mut data, sym, 22);
    put_u32(&mut data, sym + 4, 2);
    put_u64(&mut data, sym + 24, 0x200);
    put_u64(&mut data, sym + 32, 72);
    put_u32(&mut data, sym + 40, 5);
    put_u32(&mut data, sym + 44, 1);
    put_u64(&mut data, sym + 48, 8);
    put_u64(&mut data, sym + 56, 24);
    let strings = 0x1c0;
    let labels = b"\0func\nentry\0data\0";
    put_u32(&mut data, strings, 30);
    put_u32(&mut data, strings + 4, 3);
    put_u64(&mut data, strings + 24, 0x248);
    put_u64(&mut data, strings + 32, labels.len() as u64);
    put_u64(&mut data, strings + 48, 1);
    data[0x248..0x248 + labels.len()].copy_from_slice(labels);
    for (at, name, kind, index, va) in [(0x218, 1, 0x12, 1, 0x1010), (0x230, 12, 0x11, 2, 0x1014)] {
        put_u32(&mut data, at, name);
        data[at + 4] = kind;
        put_u16(&mut data, at + 6, index);
        put_u64(&mut data, at + 8, va);
        put_u64(&mut data, at + 16, 1);
    }
    let symbols = ce_core::inspect_symbols(&data).unwrap();
    assert_eq!(symbols.entries.len(), 2);
    assert_eq!(symbols.entries[0].name, r"func\nentry");
    assert_eq!(symbols.entries[0].file_offset, Some(0x40));
    assert_eq!(symbols.entries[1].name, "data");
    assert_eq!(symbols.entries[1].file_offset, None);
    assert!(!symbols.truncated);
    assert_eq!(symbols.omitted_names, 0);
    assert!(ce_core::inspect_symbols(b"not an object").is_err());
}

#[test]
fn ambiguous_section_mappings_are_rejected_in_both_directions() {
    let bytes = sample_elf();
    let mut info = inspect_binary(&bytes).unwrap();
    let text = info
        .sections
        .iter()
        .find(|section| section.name == ".text")
        .unwrap()
        .clone();
    let bss = info
        .sections
        .iter()
        .find(|section| section.name == ".bss")
        .unwrap();
    let extracted = text.snapshot(&bytes).unwrap();
    assert_eq!(extracted.base(), 0x1010);
    assert_eq!(extracted.bytes(), [0xc3]);
    assert!(bss.snapshot(&bytes).is_err());
    assert!(text.snapshot(&bytes[..0x40]).is_err());
    assert_eq!(info.address_for_offset(0x40).unwrap(), 0x1010);
    assert_eq!(info.offset_for_address(0x1010).unwrap(), 0x40);
    assert!(info.address_for_offset(0x41).is_err());
    assert!(info.offset_for_address(0x1014).is_err());
    let mut duplicate = text.clone();
    duplicate.file_offset = Some(0x42);
    info.sections.push(duplicate);
    assert!(info.offset_for_address(0x1010).is_err());
    let mut shifted = text;
    shifted.address += 1;
    info.sections.push(shifted);
    assert!(info.address_for_offset(0x40).is_err());
}

#[test]
fn file_only_elf_metadata_cannot_shadow_an_allocated_entry_point() {
    let mut data = sample_elf();
    // A non-allocated string table with the same numeric address must not be
    // mistaken for a second virtual mapping of .text.
    put_u64(&mut data, 0x140 + 16, 0x1010);
    let info = inspect_binary(&data).unwrap();
    assert_eq!(info.offset_for_address(0x1010).unwrap(), 0x40);
    assert!(info.address_for_offset(0x48).is_err());
}

#[test]
fn embedded_named_pe_exports_are_visible_but_forwarders_are_never_followed() {
    // Minimal inert PE32+ with two data sections. No executable bytes or entry point.
    let mut data = vec![0u8; 0x600];
    data[..2].copy_from_slice(b"MZ");
    put_u32(&mut data, 0x3c, 0x80);
    data[0x80..0x84].copy_from_slice(b"PE\0\0");
    put_u16(&mut data, 0x84, 0x8664);
    put_u16(&mut data, 0x86, 2);
    put_u16(&mut data, 0x94, 240);
    put_u16(&mut data, 0x96, 0x2022);
    let opt = 0x98;
    put_u16(&mut data, opt, 0x20b);
    put_u64(&mut data, opt + 24, 0x180000000);
    for (offset, value) in [
        (32, 0x1000),
        (36, 0x200),
        (56, 0x3000),
        (60, 0x200),
        (108, 16),
        (112, 0x2000),
        (116, 0x100),
    ] {
        put_u32(&mut data, opt + offset, value);
    }
    let header = opt + 240;
    data[header..header + 5].copy_from_slice(b".data");
    data[header + 40..header + 46].copy_from_slice(b".edata");
    for (index, rva, offset) in [(0, 0x1000, 0x200), (1, 0x2000, 0x400)] {
        let at = header + index * 40;
        put_u32(&mut data, at + 8, 0x200);
        put_u32(&mut data, at + 12, rva);
        put_u32(&mut data, at + 16, 0x200);
        put_u32(&mut data, at + 20, offset);
        put_u32(&mut data, at + 36, 0x40000040);
    }
    for (offset, value) in [
        (16, 1),
        (20, 2),
        (24, 2),
        (28, 0x2040),
        (32, 0x2048),
        (36, 0x2050),
        (0x40, 0x1008),
        (0x44, 0x2080),
        (0x48, 0x2060),
        (0x4c, 0x2070),
    ] {
        put_u32(&mut data, 0x400 + offset, value);
    }
    put_u16(&mut data, 0x452, 1);
    data[0x460..0x464].copy_from_slice(b"Data");
    data[0x470..0x473].copy_from_slice(b"Ref");
    data[0x480..0x48c].copy_from_slice(b"example.Data");
    let symbols = ce_core::inspect_symbols(&data).unwrap();
    assert_eq!(symbols.entries.len(), 1);
    let item = &symbols.entries[0];
    assert_eq!(item.name, "Data");
    assert_eq!(item.file_offset, Some(0x208));
    assert_eq!(item.address, 0x180001008);
    assert_eq!(item.kind, "Export");
    put_u16(&mut data, 0x450, 20);
    assert!(ce_core::inspect_symbols(&data).is_err());
}
