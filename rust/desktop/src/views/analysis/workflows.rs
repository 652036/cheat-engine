use super::*;
use std::fs;

fn two_segments() -> Vec<u8> {
    let mut data = vec![0u8; 88];
    data[..4].copy_from_slice(b"MDMP");
    for (at, value) in [
        (4, 0xa793u32),
        (8, 1),
        (12, 32),
        (32, 5),
        (36, 36),
        (40, 44),
        (44, 2),
        (48, 0x1000),
        (56, 4),
        (60, 80),
        (64, 0x3000),
        (72, 4),
        (76, 84),
        (80, 500),
        (84, 100),
    ] {
        data[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    data
}

#[test]
fn selecting_a_later_dump_segment_obeys_the_dirty_snapshot_guard() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("demo.dmp");
    let data = two_segments();
    fs::write(&path, &data).unwrap();
    let mut ui = ViewHarness::new(920.0, 540.0);
    let mut studio = studio_with(Snapshot::new(0x20, vec![0; 8]).unwrap(), Tab::Memory);
    assert!(
        studio
            .apply_patches(vec![Patch {
                address: 0x20,
                bytes: vec![9]
            }])
            .unwrap()
    );
    studio.open_dump_file(path.clone());
    ui.wait_for(&mut studio, |ui, _| ui.contains("跨段查找"));
    ui.click(&mut studio, "0000000000003000");
    assert!(ui.contains("段 #1"));
    ui.click(&mut studio, "载入为快照");
    ui.wait_for(&mut studio, |_, studio| studio.confirmation.is_some());
    assert_eq!(studio.snapshot().unwrap().bytes()[0], 9);
    assert_eq!(studio.snapshot().unwrap().base(), 0x20);
    let confirmation = studio.confirmation.take().unwrap();
    studio.apply_change(confirmation);
    assert_eq!(studio.tab, Tab::Scan);
    assert_eq!(studio.snapshot().unwrap().base(), 0x3000);
    assert_eq!(studio.snapshot().unwrap().bytes(), 100u32.to_le_bytes());
    assert_eq!(fs::read(&path).unwrap(), data);
}

#[test]
fn guessed_structures_compare_two_samples_and_append_or_restore_ct_layout() {
    let mut data = vec![0u8; 128];
    data[..4].copy_from_slice(&375u32.to_le_bytes());
    data[64..68].copy_from_slice(&125u32.to_le_bytes());
    let mut studio = studio_with(Snapshot::new(0x1000, data).unwrap(), Tab::Analysis);
    let mut ui = ViewHarness::new(1140.0, 765.0);
    ui.click(&mut studio, "结构视图");
    ui.click(&mut studio, "逗号分隔，最多另加 7 个");
    ui.type_text(&mut studio, "1040");
    ui.click(&mut studio, "自动识别");
    assert!(ui.contains("16 个字段"));
    assert!(ui.contains("375"));
    assert!(ui.contains("125"));
    assert!(ui.contains("相同"));
    assert!(studio.has_unsaved_structure());
    ui.click(&mut studio, "只看差异");
    assert!(ui.contains("不同"));
    assert!(!ui.contains("相同"));
    ui.click(&mut studio, "字段_0000");
    ui.click(&mut studio, "移除所选字段");
    assert!(ui.contains("15 个字段"));
    ui.click(&mut studio, "撤销字段");
    assert!(ui.contains("16 个字段"));
    ui.click(&mut studio, "地址表结构");
    ui.click(&mut studio, "追加当前结构到地址表");
    assert_eq!(studio.table.structures.len(), 1);
    assert!(studio.table_dirty);
    assert!(!studio.has_unsaved_structure());
    ui.click(&mut studio, "字段_0000");
    ui.click(&mut studio, "移除所选字段");
    ui.click(&mut studio, "地址表结构");
    ui.click(&mut studio, "推测布局");
    assert!(ui.contains("载入会替换当前结构中的未保存更改"));
    ui.click(&mut studio, "替换并载入");
    assert!(ui.contains("16 个字段"));
    ui.click(&mut studio, "125");
    assert_eq!(studio.tab, Tab::Memory);
    assert_eq!(studio.views.memory.selection(), Some((0x1040, 1)));
}

#[test]
fn binary_navigation_distinguishes_raw_file_offsets_from_virtual_bases() {
    let mut object = vec![0_u8; 0x140];
    object[..7].copy_from_slice(b"\x7FELF\x02\x01\x01");
    for (offset, value) in [
        (16, 1_u16),
        (18, 62),
        (20, 1),
        (40, 0x80),
        (52, 64),
        (58, 64),
        (60, 3),
        (62, 2),
        (0xc0, 1),
        (0xc4, 1),
        (0xc8, 6),
        (0xd0, 0x1010),
        (0xd8, 0x40),
        (0xe0, 2),
        (0xf0, 1),
        (0x100, 7),
        (0x104, 3),
        (0x118, 0x48),
        (0x120, 17),
        (0x130, 1),
    ] {
        object[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }
    object[0x40..0x42].copy_from_slice(&[0x90, 0xc3]);
    object[0x48..0x59].copy_from_slice(b"\0.text\0.shstrtab\0");
    let mut studio = studio_with(Snapshot::new(0xa000, object).unwrap(), Tab::Analysis);
    let mut ui = ViewHarness::new(920.0, 550.0);
    ui.click(&mut studio, "分析当前快照");
    ui.wait_for(&mut studio, |ui, _| ui.contains("载入整个节区"));
    ui.click(&mut studio, ".text");
    assert!(ui.contains("90 C3"));
    ui.click(&mut studio, "查看原始字节");
    assert_eq!(studio.tab, Tab::Memory);
    assert_eq!(studio.views.memory.selection(), Some((0xa040, 1)));
    studio.tab = Tab::Analysis;
    ui.click(&mut studio, "载入整个节区");
    ui.wait_for(&mut studio, |_, studio| studio.tab == Tab::Scan);
    assert_eq!(studio.snapshot().unwrap().base(), 0x1010);
    assert_eq!(studio.snapshot().unwrap().bytes(), [0x90, 0xc3]);
    studio.inspect_instructions_at(0x1010, Some(2));
    ui.idle(&mut studio);
    assert!(ui.contains("nop"));
    assert!(ui.contains("ret"));
}

#[test]
fn search_across_regions_then_navigate_to_an_unaligned_hit_in_the_second_segment() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("multi.dmp");
    let mut data = two_segments();
    data[72..76].copy_from_slice(&9u32.to_le_bytes());
    data.push(0);
    data.extend(701u32.to_le_bytes());
    fs::write(&path, &data).unwrap();
    let mut studio = Studio::default();
    let mut ui = ViewHarness::new(920.0, 526.0);
    studio.open_dump_file(path.clone());
    ui.wait_for(&mut studio, |ui, _| ui.contains("跨段查找"));
    ui.click(&mut studio, "跨段查找");
    ui.click(&mut studio, "查找值或字节模式");
    ui.type_text(&mut studio, "701");
    ui.click(&mut studio, "开始查找");
    ui.wait_for(&mut studio, |ui, _| ui.contains("0 条命中"));
    ui.click(&mut studio, "全部有数据段");
    ui.click(&mut studio, "开始查找");
    ui.wait_for(&mut studio, |ui, _| ui.contains("1 条命中"));
    assert!(ui.contains("2 段 · 每项 4 字节"));
    ui.click(&mut studio, "0000000000003005");
    ui.wait_for(&mut studio, |_, studio| studio.tab == Tab::Memory);
    ui.idle(&mut studio);
    assert_eq!(studio.views.memory.selection(), Some((0x3005, 1)));
    assert_eq!(studio.snapshot().unwrap().base(), 0x3000);
    assert_eq!(
        studio.snapshot().unwrap().read(0x3005, 4).unwrap(),
        701u32.to_le_bytes()
    );
    assert_eq!(fs::read(&path).unwrap(), data);
}
