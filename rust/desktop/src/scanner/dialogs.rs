//! Explicit confirmations for destructive changes. All edit previews and
//! transactions refer to immutable captures from the current page.
use super::*;

#[derive(Copy, Clone, PartialEq, Eq)]
enum Restore {
    Value,
    Last,
    Previous,
    Compared,
    First,
    Saved(usize),
}

impl Restore {
    fn label(self, page: &Page) -> &str {
        match self {
            Self::Value => "输入新值",
            Self::Last => "最近一次扫描值",
            Self::Compared => "本轮比较基准值",
            Self::Previous => "上一轮扫描值",
            Self::First => "首次扫描值",
            Self::Saved(index) => &page.saved[index].name,
        }
    }
    fn source(self, page: &Page) -> Option<&Snapshot> {
        let result = page.result()?;
        match self {
            Self::Value => None,
            Self::Last => Some(result.image()),
            Self::Previous => Some(
                page.previous_round()
                    .unwrap_or_else(|| result.previous_image()),
            ),
            Self::First => Some(result.first_image()),
            Self::Compared => Some(result.previous_image()),
            Self::Saved(index) => page.saved.get(index).map(|item| &item.image),
        }
    }
}

pub(super) struct Edit {
    operation: Restore,
    text: String,
    hex: bool,
    error: String,
}

impl Edit {
    fn prepare(&self, page: &Page, image: &Snapshot) -> Result<Vec<ce_core::Patch>> {
        let result = page.result().ok_or_else(|| invalid("原扫描结果不可用。"))?;
        let edit = if self.operation == Restore::Value {
            RowEdit::Value(&self.text, self.hex)
        } else {
            RowEdit::Restore(
                self.operation
                    .source(page)
                    .ok_or_else(|| invalid("所选参照不可用。"))?,
            )
        };
        result.prepare_edits(image, &page.selection, edit)
    }
    fn ui(&mut self, ui: &mut Ui, page: &Page, image: Option<&Snapshot>) {
        theme::section(ui, "批量修改离线快照");
        ui.label(format!(
            "选中 {} 行。确认后一次写入，可用 Ctrl+Z 撤销。",
            page.selection.len()
        ));
        ComboBox::from_id_salt("edit-from")
            .width(ui.available_width())
            .selected_text(self.operation.label(page))
            .show_ui(ui, |ui| {
                for source in [
                    Restore::Value,
                    Restore::Last,
                    Restore::Previous,
                    Restore::Compared,
                    Restore::First,
                ]
                .into_iter()
                .chain((0..page.saved.len()).map(Restore::Saved))
                {
                    if source != Restore::Previous || page.previous_round().is_some() {
                        ui.selectable_value(&mut self.operation, source, source.label(page));
                    }
                }
            });
        if self.operation == Restore::Value {
            ui.horizontal(|ui| {
                ui.add(
                    TextEdit::singleline(&mut self.text)
                        .desired_width(245.0)
                        .hint_text("所有选中项的新值"),
                );
                ui.checkbox(&mut self.hex, "十六进制");
            });
        }
        ui.separator();
        if let (Some(result), Some(image)) = (page.result(), image) {
            egui::Grid::new("patch-preview")
                .striped(true)
                .num_columns(3)
                .show(ui, |ui| {
                    ui.label(muted("地址"));
                    ui.label(muted("当前值"));
                    ui.label(muted("修改后"));
                    ui.end_row();
                    for index in page.selection.iter().take(4) {
                        if let Some(SearchHit { address, ty }) = result.hit(index) {
                            ui.label(mono(format!("{address:X}")));
                            let prior = snapshot_value(image, address, ty, self.hex);
                            let next = self.operation.source(page).map_or_else(
                                || {
                                    image
                                        .read(address, ty.width())
                                        .and_then(|old| ty.encode(&self.text, old, self.hex))
                                        .and_then(|new| ty.format(&new, self.hex))
                                        .unwrap_or_else(|_| "无效值".into())
                                },
                                |saved| snapshot_value(saved, address, ty, self.hex),
                            );
                            ui.label(mono(theme::preview(&prior, 12)));
                            ui.label(mono(theme::preview(&next, 12)).color(ACCENT));
                            ui.end_row();
                        }
                    }
                });
        }
        if !self.error.is_empty() {
            ui.colored_label(AMBER, &self.error);
        }
    }
}

pub(super) enum Dialog {
    Name {
        name: String,
        image: Option<Snapshot>,
        path: Option<PathBuf>,
        error: String,
    },
    Close,
    Reset,
    RemoveReference,
    Edit(Edit),
}

impl Dialog {
    pub(super) fn reference(name: String, image: Snapshot, path: Option<PathBuf>) -> Self {
        Self::Name {
            name,
            image: Some(image),
            path,
            error: String::new(),
        }
    }
    pub(super) fn rename(name: String) -> Self {
        Self::Name {
            name,
            image: None,
            path: None,
            error: String::new(),
        }
    }
    pub(super) fn edit(page: &Page, restore: bool) -> Self {
        let operation = if restore {
            match page.draft.reference {
                Reference::Saved(index) => Restore::Saved(index),
                Reference::First => Restore::First,
                Reference::Last if page.previous_round().is_some() => Restore::Previous,
                Reference::Last | Reference::Compared => Restore::Compared,
            }
        } else {
            Restore::Value
        };
        Self::Edit(Edit {
            operation,
            text: String::new(),
            hex: page.show_hex,
            error: String::new(),
        })
    }
    fn confirm(&mut self, studio: &mut Studio) -> bool {
        let scanner = &mut studio.scanner;
        match self {
            Self::Name {
                name,
                image,
                path,
                error,
            } => {
                if let Some(image) = image {
                    if let Err(problem) = scanner.remember(name, image.clone()) {
                        *error = problem.to_string();
                        return false;
                    }
                    if let Some(path) = path.take() {
                        let task = if path
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("cescan"))
                        {
                            FileTask::OpenScanReference
                        } else {
                            FileTask::SaveScanReference
                        };
                        scanner.page_mut().remember_source(image, task, path);
                    }
                    studio.notice("参照已保存并选作再次扫描的比较基准。");
                } else {
                    let name = name.trim();
                    if name.is_empty()
                        || name.chars().count() > 48
                        || name.chars().any(char::is_control)
                    {
                        *error = "请输入 1 到 48 个可打印字符。".into();
                        return false;
                    }
                    scanner.page_mut().name = name.to_owned();
                }
            }
            Self::Close => scanner.close_tab(),
            Self::Reset => scanner.page_mut().reset(),
            Self::RemoveReference => {
                let page = scanner.page_mut();
                if let Reference::Saved(index) = page.draft.reference {
                    page.saved.remove(index);
                    page.prune_sources();
                    page.revision += 1;
                    page.draft.reference = Reference::Last;
                    page.columns.reference = !page.saved.is_empty();
                }
            }
            Self::Edit(edit) => {
                if studio.live.is_some() || !studio.can_apply_patches() {
                    edit.error = "只能编辑离线快照。".into();
                    return false;
                }
                let Some(image) = studio.snapshot() else {
                    return true;
                };
                let planned = edit.prepare(studio.scanner.page(), image);
                match planned.and_then(|patches| studio.apply_patches(patches)) {
                    Ok(changed) => studio.notice(if changed {
                        "已应用所选修改，按 Ctrl+Z 撤销。"
                    } else {
                        "所选内容没有变化。"
                    }),
                    Err(problem) => {
                        edit.error = problem.to_string();
                        return false;
                    }
                }
            }
        }
        true
    }
    fn show(&mut self, ui: &mut Ui, page: &Page, image: Option<&Snapshot>) -> Option<bool> {
        ui.set_width(426.0);
        let mut enter = false;
        let caption = match self {
            Self::Close => {
                theme::section(ui, "关闭扫描页？");
                ui.label(format!(
                    "将丢弃「{}」的扫描条件、历史和 {} 个命名参照。",
                    page.name,
                    page.saved.len()
                ));
                "关闭此页"
            }
            Self::Reset => {
                theme::section(ui, "重新开始扫描？");
                ui.label("仅清除本页所有扫描轮次，保留已命名的参照。");
                "重置"
            }
            Self::RemoveReference => {
                theme::section(ui, "删除参照？");
                if let Reference::Saved(index) = page.draft.reference {
                    ui.label(format!(
                        "删除「{}」后将使用上次扫描值进行比较。",
                        page.saved[index].name
                    ));
                }
                "删除参照"
            }
            Self::Name {
                name, image, error, ..
            } => {
                theme::section(
                    ui,
                    if image.is_some() {
                        "命名比较参照"
                    } else {
                        "重命名扫描页"
                    },
                );
                let field = ui.add(
                    TextEdit::singleline(name)
                        .char_limit(48)
                        .desired_width(f32::INFINITY),
                );
                enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if image.is_some() {
                    ui.label(muted(
                        "参照保留在本页。请另存参照或保存工作区以便日后使用。",
                    ));
                }
                if !error.is_empty() {
                    ui.colored_label(AMBER, &*error);
                }
                "确定"
            }
            Self::Edit(edit) => {
                edit.ui(ui, page, image);
                "应用修改"
            }
        };
        ui.separator();
        ui.horizontal(|ui| {
            if theme::primary(ui, caption).clicked() || enter {
                Some(true)
            } else if quiet(ui, "取消").clicked() {
                Some(false)
            } else {
                None
            }
        })
        .inner
    }
}

impl Studio {
    pub(super) fn scan_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut modal) = self.scanner.modal.take() else {
            return;
        };
        let response = egui::Modal::new(egui::Id::new("scan-confirm")).show(ctx, |ui| {
            modal.show(ui, self.scanner.page(), self.snapshot())
        });
        let keep = match response.inner {
            Some(true) => !modal.confirm(self),
            Some(false) => false,
            None => !response.should_close(),
        };
        if keep {
            self.scanner.modal = Some(modal);
        }
    }
}
