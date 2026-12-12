use super::{Action, Draft, Session, Verified};
use crate::{
    documents::file_label,
    egui::{self, ScrollArea, TextEdit, Ui},
    theme,
};
use ce_core::imports::{LegacyFile, SavedScanFormat};

impl Session {
    pub(super) fn show(&mut self, ctx: &egui::Context) -> Action {
        let is_pointer = matches!(self.draft, Draft::Pointers { .. });
        let title = if is_pointer {
            "导入原版 CE 指针结果"
        } else {
            "导入原版 CE 扫描结果"
        };
        let mut action = Action::None;
        let response = egui::Modal::new(egui::Id::new("legacy-results-import")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 72.0).clamp(280.0, 550.0));
            theme::section(ui, title);
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::muted("核验快照"));
                ui.label(theme::mono(format!(
                    "{:X} – {:X}",
                    self.image.base(),
                    self.image.last()
                )));
                ui.label(theme::muted(theme::format_size(self.image.len())));
            });
            filename(ui, &self.first);
            ui.separator();
            ScrollArea::vertical()
                .id_salt("legacy-import-settings")
                .auto_shrink([false, true])
                .max_height((ctx.content_rect().height() - 208.0).max(108.0))
                .show(ui, |ui| {
                    if let Some(job) = &self.job {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("正在校验所选文件和快照…");
                        });
                        let fraction = job.progress.fraction();
                        if fraction > 0.0 {
                            ui.add(egui::ProgressBar::new(fraction).show_percentage());
                        }
                    } else if let Some(result) = &self.ready {
                        preview(ui, result);
                    } else {
                        self.fields(ui, &mut action);
                    }
                    if let Some(error) = &self.error {
                        ui.colored_label(theme::ERROR, theme::preview(error, 320));
                    }
                });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if self.job.is_none() {
                    if self.ready.is_some() {
                        let label = if is_pointer {
                            "导入指针页"
                        } else {
                            "加入新扫描页"
                        };
                        if theme::primary(ui, label).clicked() {
                            action = Action::Apply;
                        }
                        if ui.button("修改选项").clicked() {
                            action = Action::Edit;
                        }
                    } else if theme::primary(ui, "核验并预览").clicked() {
                        action = Action::Check;
                    }
                }
                if ui.button("取消").clicked() {
                    action = Action::Cancel;
                }
            });
        });
        if response.should_close() {
            Action::Cancel
        } else {
            action
        }
    }

    fn fields(&mut self, ui: &mut Ui, action: &mut Action) {
        let is_pointer = matches!(self.draft, Draft::Pointers { .. });
        ui.horizontal_wrapped(|ui| {
            let label = if is_pointer {
                "添加 .results 分片…"
            } else {
                "选择 MEMORY 文件…"
            };
            if ui.button(label).clicked() {
                *action = Action::Browse;
            }
            if is_pointer {
                ui.label(theme::muted(format!(
                    "已选 {} 个分片，仅核验所选文件",
                    self.parts.len()
                )));
            } else {
                ui.label(theme::muted("须与地址列表同目录、同后缀"));
            }
        });
        let mut remove = None;
        if !self.parts.is_empty() {
            ScrollArea::vertical()
                .id_salt("legacy-parts")
                .max_height(78.0)
                .show(ui, |ui| {
                    for (index, part) in self.parts.iter().enumerate() {
                        ui.horizontal(|ui| {
                            if ui.small_button("移除").clicked() {
                                remove = Some(index);
                            }
                            filename(ui, part);
                        });
                    }
                });
        }
        if let Some(index) = remove {
            self.parts.remove(index);
            self.error = None;
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.label(if is_pointer {
                "指针宽度"
            } else {
                "写出文件的 CE 地址宽度"
            });
            ui.radio_value(&mut self.width, Some(4), "4 字节");
            ui.radio_value(&mut self.width, Some(8), "8 字节");
        });
        match &mut self.draft {
            Draft::Pointers {
                header,
                target,
                allow_saved,
                overrides,
            } => {
                ui.horizontal_wrapped(|ui| {
                    ui.label("目标地址");
                    ui.add(
                        TextEdit::singleline(target)
                            .hint_text("十六进制")
                            .desired_width(155.0)
                            .char_limit(20),
                    );
                    let mode = if header.compressed.is_some() {
                        "位压缩"
                    } else {
                        "未压缩"
                    };
                    ui.label(theme::muted(format!(
                        "v{} · {mode} · 最大 {} 层",
                        header.version, header.depth
                    )));
                });
                if !header.modules.is_empty() {
                    ui.checkbox(allow_saved, "允许使用文件内的非零模块基址");
                    ui.label(theme::muted(
                        "按序号填写实际基址（十六进制）。手动值优先，零基址须手填。",
                    ));
                    ScrollArea::vertical()
                        .id_salt("legacy-modules")
                        .max_height(116.0)
                        .show_rows(ui, 24.0, header.modules.len(), |ui, rows| {
                            for index in rows {
                                let module = &header.modules[index];
                                ui.push_id(index, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.add_sized(
                                            [54.0, 22.0],
                                            egui::Label::new(theme::mono(format!("#{index}"))),
                                        );
                                        ui.add(
                                            TextEdit::singleline(&mut overrides[index])
                                                .hint_text("实际基址")
                                                .desired_width(140.0)
                                                .char_limit(20),
                                        );
                                        ui.label(theme::mono(format!("{:X}", module.base)));
                                        ui.add(egui::Label::new(&module.name).truncate())
                                            .on_hover_text(&module.name);
                                    });
                                });
                            }
                        });
                }
            }
            Draft::Scan {
                format,
                kind,
                alignment,
            } => {
                ui.horizontal_wrapped(|ui| {
                    ui.label("数值类型");
                    egui::ComboBox::from_id_salt("legacy-kind")
                        .width(105.0)
                        .selected_text("常用格式")
                        .show_ui(ui, |ui| {
                            for name in [
                                "u8", "u16", "u32", "u64", "i8", "i16", "i32", "i64", "f32", "f64",
                            ] {
                                ui.selectable_value(kind, name.to_owned(), name);
                            }
                        });
                    ui.add(
                        TextEdit::singleline(kind)
                            .hint_text("选择或输入，如 u32、i32le:2")
                            .desired_width(188.0)
                            .char_limit(20),
                    );
                });
                match format {
                    SavedScanFormat::Normal => {
                        ui.label(theme::muted(
                            "NORMAL · 仅用于单一定长数值。将逐项核对地址和历史值原始字节。",
                        ));
                    }
                    SavedScanFormat::Region => {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("绝对地址对齐");
                            ui.add(
                                TextEdit::singleline(alignment)
                                    .desired_width(100.0)
                                    .hint_text("如 1 或 4")
                                    .char_limit(10),
                            );
                            ui.label("字节");
                        });
                        ui.label(theme::muted("REGION · 仅支持 64 位区域记录。核对全部历史字节后，在各区域内独立生成候选。"));
                    }
                }
            }
        }
    }
}

fn filename(ui: &mut Ui, file: &LegacyFile) {
    let text = format!("{}  ·  {} B", file_label(file.path()), file.size());
    ui.add(egui::Label::new(text).truncate())
        .on_hover_text(file.path().display().to_string());
}

fn preview(ui: &mut Ui, result: &Verified) {
    match result {
        Verified::Pointers(data) => {
            let count = data.set.results.paths.len();
            theme::section(
                ui,
                &format!("保留 {count} 条指针链，排除 {} 条", data.total - count),
            );
            ui.label(theme::muted(format!(
                "目标 {:X} · {} 字节指针 · 导入后可另存为 .ceptr",
                data.set.target, data.set.pointer_width
            )));
            if count > 6 {
                ui.label(theme::muted("预览前 6 条"));
            }
            for path in data.set.results.paths.iter().take(6) {
                ui.add(egui::Label::new(theme::mono(path.to_string())).truncate());
            }
        }
        Verified::Scan(data) => {
            let search = &data.search;
            theme::section(
                ui,
                &format!(
                    "已核对 {} 字节，共 {} 个候选",
                    data.verified_bytes,
                    search.len()
                ),
            );
            if data.regions != 0 {
                ui.label(format!(
                    "已按指定对齐从 {} 个区域分别选取候选。",
                    data.regions
                ));
            }
            ui.label(theme::muted(
                "将在新扫描页中打开。另存 .cescan 时会包含完整快照。",
            ));
            if search.len() > 6 {
                ui.label(theme::muted("预览前 6 条"));
            }
            for i in 0..search.len().min(6) {
                if let Some(hit) = search.hit(i)
                    && let Ok(bytes) = search.image().read(hit.address, hit.ty.width())
                    && let Ok(value) = hit.ty.format(bytes, false)
                {
                    ui.label(theme::mono(format!(
                        "{:X}    {}    {value}",
                        hit.address,
                        hit.ty.kind()
                    )));
                }
            }
        }
    }
}
