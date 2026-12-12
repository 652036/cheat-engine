use super::*;
use ce_core::TableImport;

pub(super) enum Dialog {
    Entry(EntryDraft),
    Delete,
    Parent(String),
    Offset(String, RecordOffset),
    Settings(Settings),
    Paste(TableImport, String),
    Hotkeys(u64),
    Value {
        id: u64,
        address: u64,
        original: String,
        value: String,
        focus: bool,
    },
}

#[derive(PartialEq, Eq)]
pub(super) struct Settings {
    pub(super) pointer_width: usize,
    modules: String,
    symbols: String,
    comments: String,
}

impl Settings {
    pub(super) fn from_view(view: &WatchView, table: &Table) -> Self {
        Self {
            pointer_width: view.pointer_width,
            modules: view
                .modules
                .iter()
                .map(|(name, address)| format!("{name}={address:X}"))
                .collect::<Vec<_>>()
                .join("\n"),
            symbols: table
                .symbols
                .iter()
                .map(|(name, address)| format!("{name}={}", address.expression()))
                .collect::<Vec<_>>()
                .join("\n"),
            comments: table.comments.clone(),
        }
    }

    pub(super) fn apply(&self, table: &mut Table) -> Result<ModuleMap> {
        let modules = entry::parse_modules(&self.modules)?;
        let mut symbols = BTreeMap::new();
        let mut names = BTreeSet::new();
        for (index, line) in self.symbols.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let (name, expr) = line
                .split_once('=')
                .ok_or_else(|| invalid(format!("符号第 {} 行缺少等号", index + 1)))?;
            let name = name.trim();
            if name.is_empty() || !names.insert(name.to_lowercase()) {
                return Err(invalid(format!("符号第 {} 行名称为空或重复", index + 1)));
            }
            let address = Address::parse(expr.trim())
                .map_err(|e| invalid(format!("符号第 {} 行　{e}", index + 1)))?;
            symbols.insert(name.to_string(), address);
        }
        table.symbols = symbols;
        table.comments.clone_from(&self.comments);
        Ok(modules)
    }

    fn ui(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        theme::section(ui, "地址解析与表格信息");
        ui.horizontal(|ui| {
            ui.label("指针宽度");
            ui.radio_value(&mut self.pointer_width, 4, "32 位");
            ui.radio_value(&mut self.pointer_width, 8, "64 位");
        });
        ui.label("模块基址（当前数据源）");
        multiline(ui, &mut self.modules, "demo.exe=1000", 3);
        ui.label("自定义符号（随 CT 保存）");
        multiline(
            ui,
            &mut self.symbols,
            "player=demo.exe+20\nhp=[player]+18",
            4,
        );
        ui.label(theme::muted(
            "每行一个定义。模块优先于同名符号。地址默认十六进制，# 表示十进制。",
        ));
        ui.label("表格注释");
        multiline(ui, &mut self.comments, "输入注释", 3);
        ui.label(theme::muted(
            "更改设置或条目会解除热键授权和冻结，并清除暂存值。",
        ));
        if confirm(ui, "应用设置") {
            return Some(Action::Configure(Box::new(Self {
                pointer_width: self.pointer_width,
                modules: self.modules.clone(),
                symbols: self.symbols.clone(),
                comments: self.comments.clone(),
            })));
        }
        None
    }
}

pub(super) fn multiline(ui: &mut egui::Ui, text: &mut String, hint: &str, rows: usize) {
    ui.add(
        egui::TextEdit::multiline(text)
            .hint_text(hint)
            .desired_width(f32::INFINITY)
            .desired_rows(rows)
            .char_limit(1024 * 1024)
            .font(egui::TextStyle::Monospace),
    );
}

pub(super) fn confirm(ui: &mut egui::Ui, label: &str) -> bool {
    ui.separator();
    theme::primary(ui, label).clicked()
}

fn parent_input(ui: &mut egui::Ui, parent: &mut String, table: &Table) -> Result<Option<u64>> {
    ui.horizontal(|ui| {
        ui.label("父条目 ID");
        ui.add(
            egui::TextEdit::singleline(parent)
                .hint_text("留空表示顶层")
                .desired_width(140.0)
                .char_limit(16),
        );
        egui::ComboBox::from_id_salt("move-target")
            .selected_text("选择分组")
            .show_ui(ui, |ui| {
                if ui.selectable_label(parent.is_empty(), "顶层").clicked() {
                    parent.clear();
                }
                for entry in table.iter().filter(|e| e.value_type.is_none()) {
                    ui.selectable_value(
                        parent,
                        entry.id.to_string(),
                        format!("#{}  {}", entry.id, theme::preview(&entry.description, 36)),
                    );
                }
            });
    });
    if parent.trim().is_empty() {
        return Ok(None);
    }
    let id = parent
        .trim()
        .parse()
        .map_err(|_| invalid("请输入十进制编号"))?;
    let record = find_record(table, id)?;
    ui.label(format!(
        "移入 #{}  {}",
        id,
        theme::preview(&record.description, 48)
    ));
    Ok(Some(id))
}

impl WatchView {
    pub(super) fn has_draft(&self, app: &Studio) -> bool {
        match self.dialog.as_deref() {
            Some(Dialog::Entry(draft)) => draft.dirty(app),
            Some(Dialog::Settings(settings)) => *settings != Settings::from_view(self, &app.table),
            Some(Dialog::Parent(parent) | Dialog::Paste(_, parent)) => !parent.is_empty(),
            Some(Dialog::Offset(delta, part)) => !delta.is_empty() || *part != RecordOffset::Base,
            Some(Dialog::Value {
                value, original, ..
            }) => value != original,
            _ => false,
        }
    }

    pub(super) fn dialog_ui(&mut self, ctx: &egui::Context, app: &Studio) -> Option<Action> {
        let modal = self.dialog.as_deref_mut()?;
        let mut action = None;
        let confirming = self.confirm_discard;
        let modal_id = egui::Id::new(("record-modal", std::mem::discriminant(modal), confirming));
        let response = egui::Modal::new(modal_id).show(ctx, |ui| {
            ui.set_max_height((ctx.content_rect().height() - 52.0).max(180.0));
            if confirming {
                theme::section(ui, "放弃尚未保存的更改？");
                ui.horizontal(|ui| {
                    if ui.button("继续编辑").clicked() {
                        self.confirm_discard = false;
                    }
                    if ui.button("放弃更改").clicked() {
                        action = Some(Action::Dismiss);
                    }
                });
                return;
            }
            ui.set_width((ctx.content_rect().width() - 72.0).clamp(310.0, 570.0));
            ui.horizontal(|ui| {
                ui.label(theme::heading("地址表", 16.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("关闭").clicked() {
                        action = Some(Action::Dismiss);
                    }
                });
            });
            ui.separator();
            let height = (ctx.content_rect().height() - 138.0).clamp(150.0, 640.0);
            let result = egui::ScrollArea::vertical()
                .max_height(height)
                .id_salt("record-dialog-scroll")
                .show(ui, |ui| {
                    modal.content(
                        ui,
                        app,
                        self.pointer_width,
                        &self.modules,
                        self.multi.len(),
                        &self.armed,
                    )
                })
                .inner;
            match result {
                Ok(Some(next)) => action = Some(next),
                Err(error) => self.dialog_error = Some(error.to_string()),
                _ => {}
            }
            if let Some(message) = &self.dialog_error {
                feedback(ui, &theme::preview(message, 120));
            }
        });
        if response.should_close() && action.is_none() {
            if confirming {
                self.confirm_discard = false;
            } else {
                action = Some(Action::Dismiss);
            }
        }
        if matches!(action, Some(Action::Dismiss)) && !confirming && self.has_draft(app) {
            self.confirm_discard = true;
            action = None;
        }
        action
    }
}

impl Dialog {
    fn content(
        &mut self,
        ui: &mut egui::Ui,
        app: &Studio,
        width: usize,
        modules: &ModuleMap,
        count: usize,
        armed: &BTreeMap<char, (u64, RecordHotkey)>,
    ) -> Result<Option<Action>> {
        Ok(match self {
            Dialog::Entry(draft) => draft.ui(ui, app, width, modules)?,
            Dialog::Settings(settings) => settings.ui(ui),
            Dialog::Delete => {
                theme::section(ui, "删除所选条目和全部子项？");
                ui.label(format!("已选择 {} 项。可用 Alt+Z 撤销此操作。", count));
                confirm(ui, "确认删除").then_some(Action::Remove)
            }
            Dialog::Parent(parent) => {
                theme::section(ui, "移动所选条目及其子项");
                let dest = parent_input(ui, parent, &app.table);
                if confirm(ui, "移动到此处") {
                    Some(Action::MoveTo(dest?))
                } else {
                    None
                }
            }
            Dialog::Offset(delta, part) => {
                theme::section(ui, "批量调整地址");
                ui.horizontal(|ui| {
                    ui.radio_value(part, RecordOffset::Base, "基址或父级相对偏移");
                    ui.radio_value(part, RecordOffset::LastPointer, "最后一级指针偏移");
                });
                ui.horizontal(|ui| {
                    ui.label("增量");
                    ui.add(
                        egui::TextEdit::singleline(delta)
                            .hint_text("+20 或 -10")
                            .desired_width(180.0)
                            .char_limit(40),
                    );
                });
                ui.label(theme::muted(
                    "仅调整选中条目，包含相对地址的子项将跟随父级移动。",
                ));
                if confirm(ui, "应用增量") {
                    Some(Action::Offset(parse_address_offset(delta)?, *part))
                } else {
                    None
                }
            }
            Dialog::Paste(import, parent) => {
                theme::section(ui, "检查粘贴内容");
                ui.label(format!(
                    "将加入 {} 个条目及 {} 个符号，自动分配新编号。",
                    import.table.iter().count(),
                    import.table.symbols.len()
                ));
                for entry in import.table.iter().take(8) {
                    ui.label(format!(
                        "#{}  {}",
                        entry.id,
                        theme::preview(&entry.description, 48)
                    ));
                }
                if !import.warnings.is_empty() {
                    ui.colored_label(
                        theme::AMBER,
                        format!("已忽略 {} 项不受支持的数据", import.warnings.len()),
                    );
                    for warning in import.warnings.iter().take(3) {
                        ui.label(theme::preview(warning, 110).into_owned());
                    }
                }
                ui.label("只加入条目和符号。不会执行脚本或自动激活热键。");
                let dest = parent_input(ui, parent, &app.table);
                if confirm(ui, "确认粘贴") {
                    Some(Action::Insert(Box::new(import.table.clone()), dest?))
                } else {
                    None
                }
            }
            Dialog::Value {
                id,
                address,
                original,
                value,
                focus,
            } => {
                let entry = find_record(&app.table, *id)?;
                theme::section(ui, "修改当前值");
                ui.label(format!(
                    "#{}  {}   @ {:08X}",
                    id,
                    theme::preview(&entry.description, 36),
                    address
                ));
                ui.label(format!("原值　{}", theme::preview(original, 112)));
                let list = app.table.dropdown(*id)?;
                if let Some(list) = list {
                    egui::ComboBox::from_id_salt("set-list")
                        .selected_text("选择列表项")
                        .show_ui(ui, |ui| {
                            for item in list.items.iter().filter(|i| i.value != "*") {
                                ui.selectable_value(
                                    value,
                                    item.value.clone(),
                                    format!(
                                        "{} · {}",
                                        theme::preview(&item.value, 36),
                                        theme::preview(&item.label, 72)
                                    ),
                                );
                            }
                        });
                }
                let field = ui.add_enabled(
                    !list.is_some_and(|l| l.read_only),
                    egui::TextEdit::singleline(value)
                        .char_limit(MAX_TABLE_CELL_BYTES * 3)
                        .desired_width(f32::INFINITY),
                );
                if *focus {
                    field.request_focus();
                    if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), field.id) {
                        state
                            .cursor
                            .set_char_range(Some(egui::text::CCursorRange::two(
                                egui::text::CCursor::new(0),
                                egui::text::CCursor::new(value.chars().count()),
                            )));
                        state.store(ui.ctx(), field.id);
                    }
                    *focus = false;
                }
                if confirm(ui, "确认写入")
                    || field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
                {
                    Some(Action::ApplyValue(
                        *id,
                        *address,
                        original.clone(),
                        value.clone(),
                    ))
                } else {
                    None
                }
            }
            Dialog::Hotkeys(id) => {
                let entry = find_record(&app.table, *id)?;
                theme::section(ui, "本次会话的热键授权");
                ui.label(format!(
                    "#{}  {}",
                    entry.id,
                    theme::preview(&entry.description, 60)
                ));
                ui.label(theme::muted("逐个授权后，仅本窗口聚焦且未输入文字时生效。切换数据源、修改或导入表格会解除授权。"));
                if entry.metadata.hotkeys.is_empty() {
                    ui.label("尚未定义热键。请在编辑条目的「热键」页添加。");
                    if ui.button("编辑条目").clicked() {
                        return Ok(Some(Action::Edit(*id)));
                    }
                }
                let mut next = None;
                for (index, hotkey) in entry.metadata.hotkeys.iter().enumerate() {
                    ui.push_id(index, |ui| {
                        ui.separator();
                        if !hotkey.description.is_empty() {
                            ui.label(theme::preview(&hotkey.description, 120).into_owned());
                        }
                        if let Some(key) = hotkey.binding() {
                            ui.horizontal(|ui| {
                                ui.label(format!("Ctrl+Alt+{key}   {}", hotkey.action.label()));
                                if armed.get(&key).is_some_and(|(target, action)| {
                                    target == id && action == hotkey
                                }) {
                                    if ui.button("解除授权").clicked() {
                                        next = Some(Action::Disarm(key));
                                    }
                                } else if entry.unresolved_type() {
                                    ui.colored_label(theme::AMBER, "请先绑定条目类型");
                                } else if hotkey.value.chars().count() <= 128
                                    && !hotkey.value.chars().any(char::is_control)
                                {
                                    if ui.button("授权此热键").clicked() {
                                        next = Some(Action::Arm(*id, hotkey.clone()));
                                    }
                                } else {
                                    ui.label(theme::muted("参数过长或含控制字符，请先编辑"));
                                }
                            });
                            if hotkey.action.needs_value() {
                                ui.label(format!("参数　{}", theme::preview(&hotkey.value, 128)));
                            }
                        } else {
                            ui.label(theme::muted(format!(
                                "仅保存定义　{:?}　{}",
                                hotkey.keys,
                                hotkey.action.label()
                            )));
                        }
                    });
                }
                next
            }
        })
    }
}
