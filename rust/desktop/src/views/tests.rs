use std::{thread, time::Duration};

use ce_core::{Demo, Editor, Kind, LiveHost, LiveRange, ModuleMap, Patch, Snapshot, ValueType};
use ce_core::{StructureField, StructureLayout};
use eframe::egui::{
    self, Event, FullOutput, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, Vec2,
};

use crate::{Studio, Tab, theme};

struct ViewHarness {
    ctx: egui::Context,
    screen: Vec2,
    time: f64,
    painted: Vec<(String, Rect)>,
}

impl ViewHarness {
    fn new(width: f32, height: f32) -> Self {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        Self {
            ctx,
            screen: egui::vec2(width, height),
            time: 0.0,
            painted: Vec::new(),
        }
    }

    fn frame(&mut self, studio: &mut Studio, events: Vec<Event>) {
        self.time += 0.08;
        studio.poll_file_job();
        let output = self.ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.screen)),
                time: Some(self.time),
                events,
                ..RawInput::default()
            },
            |ctx| {
                studio.poll_structure_job(ctx);
                egui::CentralPanel::default().show(ctx, |ui| match studio.tab {
                    Tab::Memory => studio.memory_view(ui),
                    Tab::Table => studio.table_view(ui),
                    Tab::Pointers => studio.pointers_view(ui),
                    Tab::Analysis => studio.analysis_view(ui),
                    _ => {}
                });
                studio.file_dialog_ui(ctx);
            },
        );
        self.painted = Self::painted(output);
    }

    fn painted(output: FullOutput) -> Vec<(String, Rect)> {
        fn collect(shape: &Shape, clip: Rect, text: &mut Vec<(String, Rect)>) {
            match shape {
                Shape::Text(shape) => {
                    let bounds = shape.visual_bounding_rect().intersect(clip);
                    if bounds.is_positive() {
                        text.push((shape.galley.text().to_owned(), bounds));
                    }
                }
                Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, clip, text)),
                _ => {}
            }
        }
        let mut text = Vec::new();
        for shape in output.shapes {
            collect(&shape.shape, shape.clip_rect, &mut text);
        }
        text
    }

    fn idle(&mut self, studio: &mut Studio) {
        self.frame(studio, vec![]);
    }

    fn contains(&self, text: &str) -> bool {
        self.painted.iter().any(|(label, _)| label.contains(text))
    }

    fn click(&mut self, studio: &mut Studio, label: &str) {
        self.click_where(studio, |text| text == label, label);
    }

    fn click_where(&mut self, studio: &mut Studio, matches: impl Fn(&str) -> bool, label: &str) {
        self.idle(studio);
        let position = self
            .painted
            .iter()
            .rev()
            .find(|(text, _)| matches(text))
            .map(|(_, rect)| rect.center())
            .unwrap_or_else(|| {
                panic!(
                    "{label:?} not visible. Painted labels: {:?}",
                    self.painted
                        .iter()
                        .map(|(text, _)| text)
                        .collect::<Vec<_>>()
                )
            });
        self.frame(
            studio,
            vec![
                Event::PointerMoved(position),
                Event::PointerButton {
                    pos: position,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        self.frame(
            studio,
            vec![Event::PointerButton {
                pos: position,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
        );
        self.idle(studio);
    }

    fn press(&mut self, studio: &mut Studio, modifiers: Modifiers, key: egui::Key) {
        self.idle(studio);
        for pressed in [true, false] {
            self.frame(
                studio,
                vec![Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers,
                }],
            );
        }
        self.idle(studio);
    }

    fn type_text(&mut self, studio: &mut Studio, value: &str) {
        self.frame(studio, vec![Event::Text(value.to_owned())]);
    }

    fn wait_for(&mut self, studio: &mut Studio, done: impl Fn(&Self, &Studio) -> bool) {
        for _ in 0..200 {
            self.idle(studio);
            if done(self, studio) {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!(
            "background work did not complete. Status: {}",
            studio.status.message
        );
    }
}

fn studio_with(image: Snapshot, tab: Tab) -> Studio {
    Studio {
        editor: Some(Editor::new(image)),
        tab,
        ..Studio::default()
    }
}

#[test]
fn hex_view_rejects_an_out_of_range_patch_atomically_and_accepts_a_valid_patch() {
    let mut studio = studio_with(
        Snapshot::new(0x1000, vec![1, 2, 3, 4]).unwrap(),
        Tab::Memory,
    );
    let mut ui = ViewHarness::new(1140.0, 770.0);
    ui.click(&mut studio, "例如 64 00 00 00");
    ui.type_text(&mut studio, "AA BB CC DD EE");
    ui.click(&mut studio, "写入字节");
    assert_eq!(studio.snapshot().unwrap().bytes(), [1, 2, 3, 4]);
    assert!(ui.contains("无法写入"));

    studio.open_memory_at(0x1001);
    ui.click(&mut studio, "例如 64 00 00 00");
    ui.type_text(&mut studio, "E8 03");
    ui.click(&mut studio, "写入字节");
    assert_eq!(studio.snapshot().unwrap().bytes(), [1, 0xE8, 3, 4]);

    studio.replace_target(Snapshot::new(0x10, vec![0xA0]).unwrap(), None, false);
    ui.screen = egui::vec2(920.0, 640.0);
    ui.idle(&mut studio);
    assert!(ui.contains("0000000000000010"));
    assert!(!ui.contains("0000000000001001"));
}

#[test]
fn table_edits_freezes_and_clears_state_on_target_replacement() {
    let mut studio = studio_with(
        Snapshot::new(0x1000, vec![100, 0, 0, 0]).unwrap(),
        Tab::Table,
    );
    studio.add_scan_entry(0x1000, ValueType::new(Kind::U32, 1).unwrap(), false);
    studio.table.entries[0].description = "很长的地址表标题".repeat(120);
    let description = studio.table.entries[0].description.clone();
    let mut ui = ViewHarness::new(920.0, 640.0);
    ui.idle(&mut studio);
    assert!(
        ui.painted
            .iter()
            .all(|(text, _)| text.chars().count() <= 180)
    );
    assert_eq!(studio.table.entries[0].description, description);
    ui.click(&mut studio, "输入数值或文本");
    ui.type_text(&mut studio, "1000");
    ui.click(&mut studio, "写入数值");
    assert_eq!(studio.snapshot().unwrap().bytes(), 1000_u32.to_le_bytes());
    ui.click(&mut studio, "冻结当前值");
    assert!(studio.has_table_freezes());
    // Simulate the data source changing independently of the UI. Manual
    // writes through Studio must now refuse to overwrite a frozen value.
    studio
        .editor
        .as_mut()
        .unwrap()
        .apply(vec![Patch {
            address: 0x1000,
            bytes: 5_u32.to_le_bytes().to_vec(),
        }])
        .unwrap();
    studio.refresh_table_freezes();
    assert_eq!(studio.snapshot().unwrap().bytes(), 1000_u32.to_le_bytes());

    studio.replace_target(
        Snapshot::new(0x1000, vec![30, 0, 0, 0]).unwrap(),
        None,
        false,
    );
    ui.idle(&mut studio);
    assert!(!studio.has_table_freezes());
    assert!(ui.contains("输入数值或文本"));
    assert_eq!(studio.snapshot().unwrap().bytes(), 30_u32.to_le_bytes());
}

#[test]
fn pointer_results_can_be_rechecked_after_relocation_and_added_to_the_table() {
    let demo = Demo::new().unwrap();
    let mut studio = studio_with(demo.initial().clone(), Tab::Pointers);
    studio.prepare_tutorial_pointers(
        Demo::HEALTH,
        demo.relocated().clone(),
        Demo::RELOCATED_HEALTH,
    );
    let mut ui = ViewHarness::new(1180.0, 850.0);
    ui.click(&mut studio, "扫描指针");
    ui.wait_for(&mut studio, |ui, _| ui.contains("扫描完成"));
    ui.click(&mut studio, "执行复核");
    ui.wait_for(&mut studio, |ui, _| ui.contains("复核完成"));
    ui.click_where(
        &mut studio,
        |label| label.starts_with("10000040  →") && label.ends_with("+18 → +28"),
        "relocatable pointer path",
    );
    ui.click(&mut studio, "添加到地址表");
    let id = studio.table.entries[0].id;
    assert_eq!(
        studio
            .table
            .resolve(id, demo.initial(), 8, &ModuleMap::new())
            .unwrap(),
        Demo::HEALTH
    );
    assert_eq!(
        studio
            .table
            .resolve(id, demo.relocated(), 8, &ModuleMap::new())
            .unwrap(),
        Demo::RELOCATED_HEALTH
    );
    studio.replace_target(demo.relocated().clone(), None, false);
    ui.idle(&mut studio);
    assert!(!ui.contains("复核结果"));
    assert!(!ui.contains("添加到地址表"));
}

#[test]
fn structure_field_and_instruction_views_render_and_navigate() {
    let mut studio = studio_with(
        Snapshot::new(0x1000, vec![0x90, 0xC3, 0, 0]).unwrap(),
        Tab::Analysis,
    );
    let mut ui = ViewHarness::new(920.0, 640.0);
    ui.click(&mut studio, "x86 指令");
    ui.click(&mut studio, "解码指令");
    assert!(ui.contains("nop"));
    assert!(ui.contains("ret"));
    ui.click(&mut studio, "结构视图");
    ui.click(&mut studio, "新增字段");
    ui.click(&mut studio, "例如 生命值");
    ui.type_text(&mut studio, "测试字段");
    ui.click(&mut studio, "保存字段");
    assert!(ui.contains("测试字段"));
    assert!(ui.contains("50064"));
    ui.click(&mut studio, "0000000000001000");
    assert_eq!(studio.tab, Tab::Memory);
}

#[test]
fn structure_import_chooses_one_layout_and_preserves_unsaved_edits_until_confirmation() {
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("layouts.CT");
    let output = directory.path().join("structure.CSX");
    let first = StructureLayout {
        name: "第一模板".into(),
        fields: vec![StructureField {
            reference: None,
            custom_name: None,
            name: "第一字段".into(),
            offset: 0,
            value_type: ValueType::new(Kind::U8, 1).unwrap(),
            show_hex: false,
        }],
    };
    let second = StructureLayout {
        name: "第二模板".into(),
        fields: vec![StructureField {
            reference: None,
            custom_name: None,
            name: "第二字段".into(),
            offset: -1,
            value_type: ValueType::new(Kind::U16, 1).unwrap(),
            show_hex: true,
        }],
    };
    let xml = [&first, &second].map(|layout| {
        let xml = layout.to_xml().unwrap();
        let xml = xml.split_once("<Structures>").unwrap().1;
        xml.split_once("</Structures>").unwrap().0.to_owned()
    });
    std::fs::write(
        &input,
        format!(
            "<CheatTable><Structures>{}{}</Structures></CheatTable>",
            xml[0], xml[1]
        ),
    )
    .unwrap();

    let mut studio = studio_with(
        Snapshot::new(0x1000, vec![1, 2, 3, 4]).unwrap(),
        Tab::Analysis,
    );
    let mut ui = ViewHarness::new(1140.0, 770.0);
    ui.click(&mut studio, "结构视图");
    ui.click(&mut studio, "结构名称");
    ui.type_text(&mut studio, "未保存的结构");
    assert!(studio.has_unsaved_structure());

    studio.load_structure_file(input.clone());
    ui.wait_for(&mut studio, |ui, _| ui.contains("选择要载入的结构"));
    assert!(ui.contains("载入会替换当前结构中的未保存更改"));
    ui.click(&mut studio, "取消");
    assert!(studio.has_unsaved_structure());
    assert!(ui.contains("未保存的结构"));

    studio.load_structure_file(input);
    ui.wait_for(&mut studio, |ui, _| ui.contains("选择要载入的结构"));
    ui.click_where(
        &mut studio,
        |text| text.starts_with("第二模板 ·"),
        "second layout",
    );
    ui.click(&mut studio, "替换并载入");
    assert!(ui.contains("第二字段"));
    assert!(!ui.contains("第一字段"));
    assert!(!studio.has_unsaved_structure());

    studio.save_structure_file(output.clone(), false);
    ui.wait_for(&mut studio, |_, studio| !studio.structure_job_running());
    assert_eq!(
        StructureLayout::load(&output).unwrap().layouts,
        [first, second]
    );
}

#[test]
fn malformed_ct_keeps_the_existing_address_table() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join("broken.CT"),
        "<CheatTable><CheatEntries>",
    )
    .unwrap();
    let mut studio = studio_with(Snapshot::new(0, vec![0; 4]).unwrap(), Tab::Table);
    studio.add_scan_entry(0, ValueType::new(Kind::U32, 1).unwrap(), false);
    studio.file_directory = directory.path().to_owned();
    let table = studio.table.clone();
    let mut ui = ViewHarness::new(1140.0, 770.0);
    ui.click(&mut studio, "导入 CT");
    ui.click_where(&mut studio, |text| text.contains("broken.CT"), "broken.CT");
    ui.click(&mut studio, "导入 CT");
    ui.wait_for(&mut studio, |_, studio| {
        studio.file_job.is_none() && studio.status.is_error
    });
    assert_eq!(studio.table, table);
    assert!(studio.table_dirty);
}

#[test]
fn watch_write_and_freeze_are_disabled_outside_a_cooperative_hosts_allowed_range() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("debug-buffer");
    let image = Snapshot::new(0x1000, vec![1, 0, 0, 0, 2, 0, 0, 0]).unwrap();
    let _host = LiveHost::create(
        &path,
        image,
        vec![LiveRange {
            address: 0x1000,
            len: 4,
        }],
    )
    .unwrap();
    let mut studio = Studio {
        tab: Tab::Table,
        ..Studio::default()
    };
    studio.connect_live(path);
    let mut ui = ViewHarness::new(1140.0, 770.0);
    ui.wait_for(&mut studio, |_, studio| studio.live.is_some());
    studio.tab = Tab::Table;
    studio.add_scan_entry(0x1004, ValueType::new(Kind::U32, 1).unwrap(), false);
    ui.click(&mut studio, "输入数值或文本");
    ui.type_text(&mut studio, "1000");
    ui.click(&mut studio, "写入数值");
    ui.click(&mut studio, "冻结当前值");
    assert!(!studio.has_table_freezes());
    assert!(!studio.live.as_ref().unwrap().pending());
    assert_eq!(
        studio.snapshot().unwrap().read(0x1004, 4).unwrap(),
        [2, 0, 0, 0]
    );
}

#[path = "memory/workflows.rs"]
mod memory_workflows;

#[path = "analysis/workflows.rs"]
mod analysis_workflows;

#[test]
fn structure_references_open_one_level_at_a_time_and_return_to_the_unmodified_root() {
    let source = r#"<Structures><Structure Name="Root"><Elements>
        <Element Description="对象" Offset="0" Vartype="Pointer" Bytesize="4" ChildStruct="Child" ChildStructStart="4"/>
        </Elements></Structure>
        <Structure Name="Child"><Elements>
        <Element Offset="4" Description="内容" Vartype="Pointer" Bytesize="4" Nested="1">
          <Structure Name="Leaf"><Elements><Element Offset="0" Description="得分" Vartype="4 Bytes" Bytesize="4"/></Elements></Structure>
        </Element></Elements></Structure></Structures>"#;
    let layouts = StructureLayout::parse(source).unwrap().layouts;
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("source.csx");
    let output = directory.path().join("saved.csx");
    std::fs::write(&input, source).unwrap();
    let mut data = vec![0; 16];
    data[..4].copy_from_slice(&0x100c_u32.to_le_bytes());
    data[12..].copy_from_slice(&12345_u32.to_le_bytes());
    let mut studio = studio_with(Snapshot::new(0x1000, data).unwrap(), Tab::Analysis);
    let mut ui = ViewHarness::new(920.0, 640.0);
    studio.load_structure_file(input);
    ui.wait_for(&mut studio, |ui, _| ui.contains("选择要载入的结构"));
    ui.click_where(
        &mut studio,
        |text| text.starts_with("Root ·"),
        "root layout",
    );
    ui.click(&mut studio, "载入所选结构");
    assert!(ui.contains("对象"));
    assert!(!ui.contains("得分"));
    ui.click(&mut studio, "展开指针");
    assert!(ui.contains("内容"));
    assert!(ui.contains("0000000000001008"));
    assert!(!ui.contains("得分"));
    ui.click(&mut studio, "展开内嵌");
    assert!(ui.contains("得分"));
    assert!(ui.contains("12345"));
    assert!(!ui.contains("新增字段"));
    ui.click(&mut studio, "返回上一级");
    assert!(ui.contains("展开内嵌"));
    ui.click(&mut studio, "返回上一级");
    assert!(ui.contains("对象"));
    assert!(ui.contains("导出全部 CSX"));
    assert!(!studio.has_unsaved_structure());
    studio.save_structure_file(output.clone(), false);
    ui.wait_for(&mut studio, |_, studio| !studio.structure_job_running());
    assert_eq!(StructureLayout::load(&output).unwrap().layouts, layouts);

    studio
        .append_structure_layouts(vec![layouts[1].clone()])
        .unwrap();
    let before = studio.table.clone();
    let mut conflict = layouts.clone();
    conflict[1].fields[0].offset = 16;
    assert!(studio.append_structure_layouts(conflict).is_err());
    assert_eq!(studio.table, before, "append must be atomic");
    studio.append_structure_layouts(layouts.clone()).unwrap();
    assert_eq!(
        studio.table.structures,
        [layouts[1].clone(), layouts[0].clone()]
    );
}

#[test]
fn failed_import_and_lossy_source_overwrite_leave_structure_edits_and_original_intact() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("partial.csx");
    let bad = directory.path().join("broken.csx");
    let saved = directory.path().join("saved.csx");
    let text = r#"<Structures><Structure Name="original"><Elements>
        <Element Description="保留字段" Vartype="Byte" Bytesize="1" Offset="0"/>
        <Element Description="未知字段" Vartype="Other" Bytesize="1" Offset="1"/>
    </Elements></Structure></Structures>"#;
    std::fs::write(&source, text).unwrap();
    std::fs::write(&bad, "<Structures>").unwrap();
    let mut studio = studio_with(
        Snapshot::new(0x1000, vec![1, 2, 3, 4]).unwrap(),
        Tab::Analysis,
    );
    let mut ui = ViewHarness::new(1140.0, 760.0);
    studio.load_structure_file(source.clone());
    ui.wait_for(&mut studio, |ui, _| ui.contains("保留字段"));
    ui.click(&mut studio, "original");
    ui.type_text(&mut studio, "X");
    assert!(studio.has_unsaved_structure());
    studio.load_structure_file(bad);
    ui.wait_for(&mut studio, |_, studio| !studio.structure_job_running());
    assert!(studio.has_unsaved_structure());
    assert!(ui.contains("保留字段"));
    studio.save_structure_file(source.clone(), true);
    ui.wait_for(&mut studio, |_, studio| !studio.structure_job_running());
    assert!(studio.has_unsaved_structure());
    assert!(ui.contains("另存为新文件"));
    assert_eq!(std::fs::read_to_string(&source).unwrap(), text);
    studio.save_structure_file(saved.clone(), false);
    ui.wait_for(&mut studio, |_, studio| !studio.structure_job_running());
    assert!(!studio.has_unsaved_structure());
    let saved = StructureLayout::load(&saved).unwrap();
    assert!(saved.layouts[0].name.contains('X'));
    assert_eq!(saved.layouts[0].fields[0].name, "保留字段");
}
