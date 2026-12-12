use super::*;

pub(super) fn parse_modules(input: &str) -> ce_core::Result<ModuleMap> {
    let mut modules = ModuleMap::new();
    let mut names = BTreeSet::new();
    for (index, line) in input.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (name, address) = line
            .rsplit_once('=')
            .ok_or_else(|| Error::Invalid(format!("第 {} 行需要使用 模块名=地址", index + 1)))?;
        let name = name.trim();
        if name.is_empty() || !names.insert(name.to_lowercase()) {
            return Err(Error::Invalid(format!(
                "第 {} 行的模块名为空或重复",
                index + 1
            )));
        }
        let address = parse_address(address)
            .map_err(|error| Error::Invalid(format!("第 {} 行地址无效：{error}", index + 1)))?;
        modules.insert(name.into(), address);
    }
    Ok(modules)
}

pub(super) struct EntryDraft {
    id: Option<u64>,
    parent: Option<u64>,
    description: String,
    address: String,
    offsets: String,
    ty: TypeInput,
    show_hex: bool,
    show_binary: bool,
    metadata: RecordMeta,
    color: String,
    list: String,
    link: String,
    flags: DropDown,
    tab: usize,
    created_group: bool,
}

impl EntryDraft {
    pub(super) fn new(parent: Option<u64>, base: Option<u64>) -> Self {
        Self {
            id: None,
            parent,
            description: String::new(),
            address: base
                .map(|address| format!("{address:X}"))
                .unwrap_or_default(),
            offsets: String::new(),
            ty: TypeInput::default(),
            show_hex: false,
            show_binary: false,
            metadata: RecordMeta::default(),
            color: String::new(),
            list: String::new(),
            link: String::new(),
            flags: DropDown {
                display_as_item: true,
                ..Default::default()
            },
            tab: 0,
            created_group: false,
        }
    }

    pub(super) fn edit(entry: &TableEntry, parent: Option<u64>) -> Self {
        let mut draft = Self::new(parent, None);
        draft.id = Some(entry.id);
        draft.metadata = entry.metadata.clone();
        draft.color = draft
            .metadata
            .color
            .map(|color| format!("{color:06X}"))
            .unwrap_or_default();
        draft.link = draft.metadata.dropdown_link.clone().unwrap_or_default();
        if let Some(dropdown) = &draft.metadata.dropdown {
            draft.list = dropdown.as_text();
            draft.flags = dropdown.clone();
        }
        draft.description.clone_from(&entry.description);
        draft.show_hex = entry.show_hex;
        draft.show_binary = entry.show_binary;
        draft.ty = entry
            .value_type
            .map(TypeInput::from)
            .unwrap_or_else(|| TypeInput {
                kind: Kind::Group,
                ..TypeInput::default()
            });
        if let Some(address) = &entry.address {
            draft.address = address.base_expression();
            draft.offsets = address
                .offsets
                .iter()
                .copied()
                .map(signed_hex)
                .collect::<Vec<_>>()
                .join(" ");
        }
        draft
    }

    fn entry(&self) -> ce_core::Result<TableEntry> {
        if self.description.len() > MAX_TABLE_CELL_BYTES {
            return Err(Error::Invalid("描述超出 64 KiB 上限".into()));
        }
        let is_group = self.ty.kind == Kind::Group;
        let address =
            if is_group && self.address.trim().is_empty() && self.offsets.trim().is_empty() {
                None
            } else {
                let mut address = Address::parse(&self.address)?;
                let offsets = self
                    .offsets
                    .split(|character: char| character.is_whitespace() || character == ',')
                    .filter(|offset| !offset.is_empty())
                    .map(parse_address_offset)
                    .collect::<ce_core::Result<Vec<_>>>()?;
                if offsets.len() + address.offsets.len() > MAX_POINTER_OFFSETS {
                    return Err(Error::Invalid(format!(
                        "一条指针路径最多支持 {MAX_POINTER_OFFSETS} 个偏移"
                    )));
                }
                if self.parent.is_none() && matches!(address.base, ce_core::AddressBase::Parent(_))
                {
                    return Err(Error::Invalid("父级相对地址需要一个父条目".into()));
                }
                address.offsets.extend(offsets);
                Some(address)
            };
        let value_type = (!is_group).then(|| self.ty.value_type()).transpose()?;
        if value_type.is_some_and(|ty| ty.width() > MAX_TABLE_CELL_BYTES) {
            return Err(Error::Invalid("单个地址表数值超出 64 KiB 上限".into()));
        }
        let show_hex = self.show_hex && (self.ty.kind.is_numeric() || self.ty.kind == Kind::Bits);
        let show_binary = self.show_binary && self.ty.kind == Kind::Bits;
        let mut metadata = self.metadata.clone();
        if !matches!(self.ty.kind, Kind::Custom(_)) {
            metadata.custom_name = None;
        } else if metadata
            .custom_name
            .as_ref()
            .is_some_and(|s| s.len() > 4096)
        {
            return Err(invalid("自定义类型名称超过 4096 字节"));
        }
        if metadata.unresolved_code_page && self.ty.kind != Kind::Bytes {
            metadata.unresolved_code_page = false;
        }
        metadata.color = if self.color.trim().is_empty() {
            None
        } else {
            if self.color.trim().len() != 6 {
                return Err(invalid("颜色需要六位 BBGGRR"));
            }
            Some(
                u32::from_str_radix(self.color.trim(), 16)
                    .map_err(|_| invalid("颜色需要六位 BBGGRR"))?,
            )
        };
        metadata.dropdown_link =
            (!self.link.trim().is_empty()).then(|| self.link.trim().to_string());
        metadata.dropdown = if self.list.trim().is_empty() {
            None
        } else {
            let mut list = DropDown::parse(&self.list)?;
            list.read_only = self.flags.read_only;
            list.description_only = self.flags.description_only;
            list.display_as_item = self.flags.display_as_item;
            Some(list)
        };
        Ok(TableEntry {
            metadata,
            description: self.description.clone(),
            address,
            value_type,
            show_hex,
            show_binary,
            ..TableEntry::default()
        })
    }
}

impl EntryDraft {
    pub(super) fn make_group(&mut self) {
        self.created_group = true;
        self.ty.kind = Kind::Group;
        self.address.clear();
    }

    pub(super) fn dirty(&self, app: &Studio) -> bool {
        let original = if let Some(id) = self.id {
            let Some(record) = app.table.entry(id) else {
                return true;
            };
            Self::edit(record, self.parent)
        } else {
            let mut draft = Self::new(self.parent, app.snapshot().map(Snapshot::base));
            if self.created_group {
                draft.make_group();
            }
            draft
        };
        self.description != original.description
            || self.address != original.address
            || self.offsets != original.offsets
            || self.ty.kind != original.ty.kind
            || self.ty.len != original.ty.len
            || self.ty.bit_start != original.ty.bit_start
            || self.show_hex != original.show_hex
            || self.show_binary != original.show_binary
            || self.metadata != original.metadata
            || self.color != original.color
            || self.list != original.list
            || self.link != original.link
            || self.flags != original.flags
    }

    pub(super) fn ui(
        &mut self,
        ui: &mut egui::Ui,
        app: &Studio,
        width: usize,
        modules: &ModuleMap,
    ) -> Result<Option<Action>> {
        ui.horizontal(|ui| {
            for (index, name) in ["条目", "下拉列表", "热键", "分组选项"].iter().enumerate()
            {
                ui.selectable_value(&mut self.tab, index, *name);
            }
        });
        ui.separator();
        match self.tab {
            0 => {
                if let Some(id) = self.id {
                    ui.label(format!("编辑条目 #{id}"));
                } else if let Some(parent) = self.parent {
                    ui.label(format!("添加到 #{parent}"));
                }
                ui.horizontal(|ui| {
                    ui.label("描述");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.description)
                            .desired_width(425.0)
                            .char_limit(MAX_TABLE_CELL_BYTES),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("地址");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.address)
                            .desired_width(425.0)
                            .hint_text("1000、player+10、[player]+4")
                            .char_limit(4096),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("附加偏移");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.offsets)
                            .desired_width(397.0)
                            .hint_text("按解引用顺序输入，例如 +10 -4")
                            .char_limit(4096),
                    );
                });
                ui.label(theme::muted(
                    "默认十六进制，# 为十进制。子项可引用 +8 等父级偏移。分组可省略地址。",
                ));
                if self.ty.kind == Kind::UnboundCustom {
                    let name = self.metadata.custom_name.as_deref().unwrap_or("未命名");
                    ui.colored_label(
                        theme::AMBER,
                        format!(
                            "自定义类型「{}」尚未绑定。请选择正确数值格式，保存前禁止读写。",
                            theme::preview(name, 32)
                        ),
                    );
                }
                if self.metadata.unresolved_code_page && self.ty.kind == Kind::Bytes {
                    ui.colored_label(
                        theme::AMBER,
                        "CT 没有记录实际代码页。请选择 GBK 等正确编码，保存前禁止读写。",
                    );
                }
                ui.horizontal(|ui| {
                    ui.label("类型");
                    self.ty.ui(ui, "record-type", true);
                });
                if matches!(self.ty.kind, Kind::Custom(_)) {
                    ui.horizontal(|ui| {
                        ui.label("CE 类型名称");
                        let mut name = self.metadata.custom_name.take().unwrap_or_default();
                        ui.add(
                            egui::TextEdit::singleline(&mut name)
                                .desired_width(280.0)
                                .hint_text("可选，仅作标签，不影响数值格式")
                                .char_limit(4096),
                        );
                        self.metadata.custom_name = (!name.is_empty()).then_some(name);
                    });
                }
                ui.horizontal_wrapped(|ui| {
                    if (self.ty.kind.is_numeric() || self.ty.kind == Kind::Bits)
                        && ui.checkbox(&mut self.show_hex, "十六进制").changed()
                        && self.show_hex
                    {
                        self.show_binary = false;
                    }
                    if self.ty.kind == Kind::Bits
                        && ui.checkbox(&mut self.show_binary, "二进制").changed()
                        && self.show_binary
                    {
                        self.show_hex = false;
                    }
                    if self.ty.kind.is_text() {
                        ui.checkbox(&mut self.metadata.zero_terminate, "零结尾");
                    }
                    ui.label("颜色 BBGGRR");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.color)
                            .hint_text("默认")
                            .desired_width(85.0)
                            .char_limit(6),
                    );
                    if let Ok(value) = u32::from_str_radix(&self.color, 16) {
                        ui.colored_label(
                            egui::Color32::from_rgb(
                                value as u8,
                                (value >> 8) as u8,
                                (value >> 16) as u8,
                            ),
                            "示例",
                        );
                    }
                });
                if let Some(image) = app.snapshot()
                    && let Ok(entry) = self.entry()
                    && let Some(address) = entry.address
                {
                    let text =
                        match app
                            .table
                            .resolve_draft(&address, self.parent, image, width, modules)
                        {
                            Ok(address) => format!("解析地址　{address:08X}"),
                            Err(error) => {
                                format!("预览　{}", theme::preview(&error.to_string(), 88))
                            }
                        };
                    ui.label(theme::muted(text));
                }
            }
            1 => {
                ui.label("每行填写 值:名称，* 表示未匹配的显示文本。");
                dialog::multiline(ui, &mut self.list, "0:关闭\n1:开启", 6);
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.flags.read_only, "仅允许列表值");
                    ui.checkbox(&mut self.flags.display_as_item, "显示名称");
                    ui.checkbox(&mut self.flags.description_only, "仅显示名称");
                });
                ui.horizontal(|ui| {
                    ui.label("或链接到描述");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.link)
                            .hint_text("唯一条目名称")
                            .desired_width(240.0),
                    );
                });
            }
            2 => self.hotkey_editor(ui),
            _ => {
                let options = &mut self.metadata.options;
                ui.checkbox(&mut options.hide_children, "默认折叠子项");
                ui.checkbox(&mut options.always_hide_children, "保存 CE 始终隐藏选项");
                ui.checkbox(&mut options.manual_expand, "保存手动展开选项");
                ui.checkbox(&mut options.allow_manual_expand, "允许手动展开");
                ui.label(theme::muted(
                    "以下联动选项只作为 CT 数据保留，不会自动激活或写入子项。",
                ));
                ui.checkbox(&mut options.activate_children, "同时激活子项");
                ui.checkbox(&mut options.deactivate_children, "同时停用子项");
                ui.checkbox(&mut options.recursive_set_value, "递归设置数值");
            }
        }
        if dialog::confirm(ui, "保存条目") {
            return Ok(Some(Action::Save(
                Box::new(self.entry()?),
                self.id,
                self.parent,
            )));
        }
        Ok(None)
    }

    fn hotkey_editor(&mut self, ui: &mut egui::Ui) {
        ui.label(theme::muted(
            "保存定义不会启用热键。保存后在「管理热键」中逐个授权。",
        ));
        let mut remove = None;
        let keys = &mut self.metadata.hotkeys;
        for (i, key) in keys.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Ctrl+Alt");
                    egui::ComboBox::from_id_salt("key")
                        .width(72.0)
                        .selected_text(
                            key.binding()
                                .map(|k| k.to_string())
                                .unwrap_or_else(|| "原键码".into()),
                        )
                        .show_ui(ui, |ui| {
                            for ch in ('A'..='Z').chain('0'..='9') {
                                if ui
                                    .selectable_label(key.binding() == Some(ch), ch.to_string())
                                    .clicked()
                                {
                                    key.keys = vec![17, 18, ch as u16];
                                    key.enabled_in_file = true;
                                    key.only_while_down = false;
                                }
                            }
                        });
                    egui::ComboBox::from_id_salt("action")
                        .selected_text(key.action.label())
                        .show_ui(ui, |ui| {
                            for op in RecordAction::ALL {
                                ui.selectable_value(&mut key.action, op, op.label());
                            }
                        });
                    if key.action.needs_value() {
                        ui.add(
                            egui::TextEdit::singleline(&mut key.value)
                                .desired_width(85.0)
                                .hint_text("数值"),
                        );
                    }
                    if ui.button("移除").clicked() {
                        remove = Some(i);
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("描述");
                    ui.add(
                        egui::TextEdit::singleline(&mut key.description)
                            .desired_width(330.0)
                            .char_limit(MAX_TABLE_CELL_BYTES),
                    );
                });
                ui.separator();
            });
        }
        if let Some(index) = remove {
            keys.remove(index);
        }
        if ui
            .add_enabled(
                keys.len() < ce_core::MAX_RECORD_HOTKEYS,
                egui::Button::new("新增热键"),
            )
            .clicked()
        {
            keys.push(RecordHotkey {
                id: None,
                action: RecordAction::Toggle,
                keys: vec![17, 18, 65],
                value: String::new(),
                description: String::new(),
                enabled_in_file: true,
                only_while_down: false,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{EntryDraft, parse_modules};
    use ce_core::{Address, AddressBase, Kind, TableEntry, ValueType};

    #[test]
    fn nested_entries_can_use_a_signed_parent_offset_and_pointer_path() {
        let mut draft = EntryDraft::new(Some(1), None);
        draft.address = "-20".into();
        draft.offsets = "+10, -08 +20".into();
        let address = draft.entry().unwrap().address.unwrap();
        assert!(matches!(address.base, AddressBase::Parent(-32)));
        assert_eq!(address.offsets, [16, -8, 32]);
        draft.parent = None;
        assert!(draft.entry().is_err());
    }

    #[test]
    fn module_names_are_unique_and_addresses_are_hexadecimal() {
        let modules = parse_modules(" demo.exe=1000\nlib=a0").unwrap();
        assert_eq!(modules["demo.exe"], 0x1000);
        assert!(parse_modules("a=8\nA=9").is_err());
    }

    #[test]
    fn editing_a_float_entry_preserves_its_hexadecimal_bit_format() {
        let entry = TableEntry {
            address: Some(Address::absolute(0x1000)),
            value_type: Some(ValueType::new(Kind::F32, 1).unwrap()),
            show_hex: true,
            ..TableEntry::default()
        };
        let rebuilt = EntryDraft::edit(&entry, None).entry().unwrap();
        assert_eq!(rebuilt.value_type, entry.value_type);
        assert!(rebuilt.show_hex);
    }
    #[test]
    fn unbound_entry_editor_requires_explicit_type_and_retains_the_ce_label() {
        let table = ce_core::Table::parse(
            r#"<CheatTable CheatEngineTableVersion="45"><CheatEntries>
            <CheatEntry><ID>0</ID><VariableType>Custom</VariableType>
            <CustomType>余额</CustomType><Address>1000</Address></CheatEntry>
            </CheatEntries></CheatTable>"#,
        )
        .unwrap()
        .table;
        let mut draft = EntryDraft::edit(table.entry(0).unwrap(), None);
        assert!(draft.entry().is_err());
        draft.ty.kind = "i32be:2".parse().unwrap();
        let bound = draft.entry().unwrap();
        assert_eq!(bound.metadata.custom_name.as_deref(), Some("余额"));
        assert_eq!(bound.format_value(&[0, 0, 4, 0xd2]).unwrap(), "12.34");
        draft.ty.kind = Kind::U32;
        assert!(draft.entry().unwrap().metadata.custom_name.is_none());
    }
}
