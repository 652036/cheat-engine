use super::{NewImage, PopupPage};
use crate::{
    Studio, egui, invalid,
    settings::{MAX_ZOOM, MIN_ZOOM, Settings},
    theme::{self, AMBER, heading, muted, primary, quiet},
};
use ce_core::{MAX_SNAPSHOT_LEN, Result, parse_address};
use egui::{Align, Context, Id, Layout, Modal, RichText, ScrollArea, Sense, Ui};

impl Studio {
    pub(crate) fn dialogs(&mut self, ctx: &Context) {
        if self.imports_modal_open() && !self.shell_modal_open() {
            self.imports_ui(ctx);
        }
        self.file_dialog_ui(ctx);
        if let Some(confirmation) = self.confirmation.as_ref() {
            let (title, contents, approve) = confirmation.prompt(self);
            let modal = Modal::new(Id::new("confirm-document")).show(ctx, |ui| {
                ui.set_width(430.0);
                ui.label(heading(title, 16.0));
                ui.add_space(7.0);
                ScrollArea::vertical().max_height(170.).show(ui, |ui| {
                    ui.label(muted(contents));
                });
                ui.add_space(14.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if primary(ui, approve).clicked() {
                        return Some(true);
                    }
                    if quiet(ui, "取消").clicked() {
                        return Some(false);
                    }
                    None
                })
                .inner
            });
            if modal.should_close() || modal.inner == Some(false) {
                self.confirmation = None;
                self.notice("已取消操作。");
            } else if modal.inner == Some(true)
                && let Some(request) = self.confirmation.take()
            {
                self.apply_change(request);
                if self.allow_close {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        if self.show_warnings {
            let response = Modal::new(Id::new("ct-import-warnings")).show(ctx, |ui| {
                ui.set_width(480.0);
                ui.label(heading("地址表导入提示", 16.0));
                ui.label(muted("地址表中的数据条目已载入，未处理的内容列在下方。"));
                ui.add_space(6.0);
                ScrollArea::vertical().max_height(265.0).show_rows(
                    ui,
                    20.0,
                    self.warnings.len(),
                    |ui, rows| {
                        for index in rows {
                            let warning = &self.warnings[index];
                            let response = ui.add(
                                egui::Label::new(
                                    RichText::new(theme::preview(warning, 160)).color(AMBER),
                                )
                                .truncate()
                                .sense(Sense::click()),
                            );
                            response
                                .on_hover_ui(|ui| {
                                    ui.label(theme::preview(warning, 400).as_ref());
                                })
                                .context_menu(|ui| {
                                    if ui.button("复制完整提示").clicked() {
                                        ui.ctx().copy_text(warning.clone());
                                        ui.close();
                                    }
                                });
                        }
                    },
                );
                ui.add_space(8.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    primary(ui, "关闭提示").clicked()
                })
                .inner
            });
            if response.inner || response.should_close() {
                self.show_warnings = false;
            }
        }
        if let Some(page) = self.shell.help {
            let response = Modal::new(Id::new("help")).show(ctx, |ui| {
                ui.set_width(470.);
                match page {
                    PopupPage::Shortcuts => shortcut_sheet(ui),
                    PopupPage::About => about(ui),
                }
                ui.add_space(6.);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    primary(ui, "关闭").clicked()
                })
                .inner
            });
            if response.should_close() || response.inner {
                self.shell.help = None;
            }
        }
        if let Some(preferences) = self.shell.preferences.as_mut() {
            let modal =
                Modal::new(Id::new("preferences")).show(ctx, |ui| preferences_ui(ui, preferences));
            if modal.should_close() || modal.inner == Some(false) {
                self.shell.preferences = None;
            } else if modal.inner == Some(true)
                && let Some(mut draft) = self.shell.preferences.take()
            {
                if !draft.remember_files {
                    draft.recent.clear();
                }
                self.settings = draft;
                self.save_preferences("选项已保存。");
            }
        }
        if let Some(image) = self.shell.new_image.as_mut() {
            let modal = Modal::new(Id::new("new-snapshot")).show(ctx, |ui| image.ui(ui));
            if modal.should_close() || modal.inner == Some(false) {
                self.shell.new_image = None;
            } else if modal.inner == Some(true) {
                match image.params() {
                    Ok((base, size, fill)) => {
                        self.shell.new_image = None;
                        self.create_snapshot(base, size, fill);
                    }
                    Err(err) => image.error = Some(err.to_string()),
                }
            }
        }
    }

    pub(super) fn save_preferences(&mut self, success: &str) {
        match self.settings_store.save(&self.settings) {
            Ok(()) => self.notice(success),
            Err(err) => self.error(format!("本次更改仅在当前窗口生效 · {err}")),
        }
    }
}

fn actions(ui: &mut Ui, label: &str) -> Option<bool> {
    ui.add_space(6.);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if primary(ui, label).clicked() {
            Some(true)
        } else if quiet(ui, "取消").clicked() {
            Some(false)
        } else {
            None
        }
    })
    .inner
}

fn preferences_ui(ui: &mut Ui, settings: &mut Settings) -> Option<bool> {
    ui.set_width(425.);
    ui.label(heading("工作台选项", 16.));
    ui.separator();
    ui.checkbox(&mut settings.show_toolbar, "显示快捷工具栏");
    ui.horizontal(|ui| {
        ui.label("界面比例");
        ui.spacing_mut().slider_width = 190.;
        ui.spacing_mut().slider_rail_height = 5.;
        ui.visuals_mut().widgets.inactive.bg_fill = theme::LINE;
        ui.visuals_mut().selection.bg_fill = theme::ACCENT;
        ui.add(
            egui::Slider::new(&mut settings.zoom_percent, MIN_ZOOM..=MAX_ZOOM)
                .trailing_fill(true)
                .show_value(false)
                .step_by(5.),
        );
        ui.add(
            egui::DragValue::new(&mut settings.zoom_percent)
                .suffix("%")
                .range(MIN_ZOOM..=MAX_ZOOM),
        );
        if ui.button("默认").on_hover_text("恢复系统比例").clicked() {
            settings.zoom_percent = 100;
        }
    });
    let size = ui.ctx().content_rect().size() * ui.ctx().zoom_factor();
    let limit = super::zoom_limit(size);
    if f32::from(settings.zoom_percent) > limit * 100. + 0.01 {
        ui.label(
            muted(format!(
                "当前窗口最多显示 {:.0}%。拉大窗口后自动还原。",
                limit * 100.
            ))
            .small(),
        );
    } else {
        ui.label(muted("在系统缩放基础上调整。小窗口会自动降低比例。").small());
    }
    ui.checkbox(&mut settings.show_dock, "在扫描页下方显示地址表");
    ui.horizontal(|ui| {
        if ui.button("还原布局").clicked() {
            settings.reset_layout();
        }
        ui.label(muted("重置比例、工具栏和分隔条位置"));
    });
    ui.separator();
    egui::Grid::new("poll-periods")
        .num_columns(2)
        .spacing([18., 6.])
        .show(ui, |ui| {
            for (label, value) in [
                ("协作缓冲区刷新间隔", &mut settings.refresh_ms),
                ("冻结值检查间隔", &mut settings.freeze_ms),
            ] {
                ui.label(label);
                ui.add(
                    egui::DragValue::new(value)
                        .suffix(" 毫秒")
                        .speed(10.)
                        .range(100..=5000),
                );
                ui.end_row();
            }
        });
    ui.separator();
    ui.checkbox(
        &mut settings.remember_files,
        "保留最近打开的 12 个本地文件路径",
    );
    ui.label(muted(if settings.remember_files {
        "启动时不自动打开文件、连接调试目标或恢复冻结。"
    } else {
        "应用后清空最近文件列表。"
    }));
    if let Some(dir) = crate::settings::config_dir() {
        let path = dir.join("settings.json");
        ui.add(egui::Label::new(muted(path.to_string_lossy()).small()).truncate())
            .on_hover_text(path.to_string_lossy());
    }
    actions(ui, "应用")
}

impl Default for NewImage {
    fn default() -> Self {
        Self {
            base: "0".into(),
            size: "4096".into(),
            fill: "00".into(),
            error: None,
        }
    }
}

impl NewImage {
    fn params(&self) -> Result<(u64, usize, u8)> {
        let base = parse_address(&self.base)?;
        let size = self
            .size
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=MAX_SNAPSHOT_LEN).contains(n))
            .ok_or_else(|| invalid(format!("长度应为 1 至 {MAX_SNAPSHOT_LEN} 字节。")))?;
        base.checked_add(size as u64 - 1)
            .ok_or_else(|| invalid("结束地址超出 64 位地址空间。"))?;
        let fill = self.fill.trim();
        if fill.len() != 2 || !fill.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid("填充字节应为两位十六进制数。"));
        }
        let fill = u8::from_str_radix(fill, 16).map_err(|_| invalid("无法读取填充字节。"))?;
        Ok((base, size, fill))
    }

    fn ui(&mut self, ui: &mut Ui) -> Option<bool> {
        ui.set_width(370.);
        ui.label(heading("新建离线快照", 16.));
        ui.separator();
        egui::Grid::new("new-fields")
            .num_columns(2)
            .spacing([12., 6.])
            .show(ui, |ui| {
                for (label, value) in [
                    ("基址（十六进制）", &mut self.base),
                    ("长度（字节）", &mut self.size),
                    ("填充字节（00–FF）", &mut self.fill),
                ] {
                    ui.label(label);
                    if ui
                        .add(
                            egui::TextEdit::singleline(value)
                                .font(egui::TextStyle::Monospace)
                                .char_limit(32)
                                .desired_width(205.),
                        )
                        .changed()
                    {
                        self.error = None;
                    }
                    ui.end_row();
                }
            });
        if let Some(error) = &self.error {
            ui.colored_label(theme::ERROR, error);
        } else if let Ok((base, len, _)) = self.params() {
            ui.label(
                theme::mono(format!(
                    "{base:08X} – {:08X}    {}",
                    base + (len as u64 - 1),
                    theme::format_size(len)
                ))
                .color(theme::ACCENT),
            );
        } else {
            ui.label(muted("上限为 512 MiB，创建后可另存为本地文件。"));
        }
        actions(ui, "创建")
    }
}

fn shortcut_sheet(ui: &mut Ui) {
    ui.label(heading("键盘快捷键", 16.));
    ui.separator();
    ScrollArea::vertical().max_height(365.).show(ui, |ui| {
        egui::Grid::new("shortcuts")
            .min_col_width(160.)
            .spacing([15., 5.])
            .striped(true)
            .show(ui, |ui| {
                for (key, description) in [
                    ("Ctrl+O", "打开快照"),
                    ("Ctrl+S", "另存快照，地址表和脚本页保存对应文档"),
                    ("Ctrl+Shift+O / S", "导入或导出地址表"),
                    ("Ctrl+L", "连接协作缓冲区"),
                    ("Ctrl+T", "打开交互教程"),
                    ("Ctrl+1 … Ctrl+7", "切换工作区"),
                    ("Ctrl+Z / Ctrl+Y", "撤销或重做快照编辑"),
                    ("Ctrl+N / Ctrl+W", "扫描页中新建或关闭标签"),
                    ("Alt+F / E / S / A", "打开文件、编辑、扫描、地址表菜单"),
                    ("F5 / Esc", "开始或取消扫描"),
                    ("F6", "显示或隐藏扫描页地址表"),
                    ("Enter / Space", "地址表中编辑或切换冻结"),
                    ("Insert / Delete", "添加地址或请求删除所选条目"),
                    ("Alt+Z / Alt+Y", "撤销或重做地址表操作"),
                    ("Ctrl+G / Ctrl+F", "内存页中跳转或查找"),
                    ("F3 / Shift+F3", "内存页中定位下一个或上一个结果"),
                    ("Ctrl+B", "内存页中切换书签"),
                    ("Ctrl+Enter", "预览脚本"),
                    ("Ctrl+,", "打开选项"),
                    ("Ctrl++ / Ctrl+- / Ctrl+0", "放大、缩小或恢复默认比例"),
                    ("F11 / F1", "全屏或查看快捷键"),
                ] {
                    ui.label(theme::mono(key).color(theme::DEEP));
                    ui.label(description);
                    ui.end_row();
                }
            });
    });
}

fn about(ui: &mut Ui) {
    ui.label(heading(
        concat!("Cheat Engine  ·  Rust ", env!("CARGO_PKG_VERSION")),
        17.,
    ));
    ui.separator();
    ui.label(env!("CARGO_PKG_DESCRIPTION"));
    ui.label(muted(
        "处理本地快照、转储、地址表和程序主动发布的调试数据。",
    ));
    ui.label(muted("按 Ctrl+T 进入内置练习。按 F1 查看全部快捷键。"));
    ui.add_space(5.);
    ui.label(muted("界面字体采用 Noto Sans CJK SC 子集，按 SIL OFL 1.1 许可分发。").small());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_snapshot_validates_length_address_space_and_fill_before_allocating() {
        let mut image = NewImage::default();
        assert_eq!(image.params().unwrap(), (0, 4096, 0));
        image.base = "FFFFFFFFFFFFFFFF".into();
        image.size = "1".into();
        image.fill = "Af".into();
        assert_eq!(image.params().unwrap(), (u64::MAX, 1, 0xaf));
        image.size = "2".into();
        assert!(image.params().is_err());
        image.base = "10".into();
        for size in ["0", "--1", "536870913", "not-a-number"] {
            image.size = size.into();
            assert!(image.params().is_err());
        }
        image.size = "4".into();
        for fill in ["", "G0", "4", "fff", "-1"] {
            image.fill = fill.into();
            assert!(image.params().is_err());
        }
    }
}
