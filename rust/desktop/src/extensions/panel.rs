use super::{
    CODEPAGES, Draft, Execution, FileTask, OVERVIEW, PATTERN, Page, Prompt, RECORDS, Studio,
    TUTORIAL, editor,
};
use crate::theme;
use ce_core::extensions::{Access, MAX_SCRIPT_BYTES, Manifest, Preview, check_script};
use eframe::egui::{self, Align, Layout, RichText, ScrollArea, Ui, UiBuilder};

const PLUGINS: &[(&str, &str)] = &[
    (
        "字节分布",
        include_str!("../../../examples/extensions/histogram.json"),
    ),
    (
        "Q16.16 定点解码",
        include_str!("../../../examples/extensions/q16.json"),
    ),
    (
        "教程批量编辑",
        include_str!("../../../examples/extensions/tutorial.json"),
    ),
];

impl Studio {
    pub(crate) fn extensions_view(&mut self, ui: &mut Ui) {
        let accelerator = !self.modal_open()
            && !egui::Popup::is_any_open(ui.ctx())
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
        ui.horizontal_wrapped(|ui| {
            let mut page = self.extensions.page;
            ui.selectable_value(&mut page, Page::Editor, "脚本编辑器");
            ui.selectable_value(&mut page, Page::Library, "插件管理");
            if page != self.extensions.page {
                self.extensions.invalidate();
                self.extensions.page = page;
                if page == Page::Library {
                    self.refresh_library();
                }
            }
            ui.separator();
            match page {
                Page::Editor => self.script_toolbar(ui),
                Page::Library => self.plugin_toolbar(ui),
            }
            ui.separator();
            let running = self.extensions.worker.is_some();
            let ready = self.live.is_none()
                && self.snapshot().is_some()
                && self.file_job.is_none()
                && match page {
                    Page::Editor => !self.extensions.draft.source.trim().is_empty(),
                    Page::Library => self
                        .extensions
                        .selected_plugin()
                        .is_some_and(|item| item.enabled),
                };
            if running {
                ui.spinner();
                if ui.button("取消运行").clicked()
                    && let Some(worker) = &self.extensions.worker
                {
                    worker.control.cancel();
                }
                ui.ctx().request_repaint();
            } else {
                let clicked = ui
                    .add_enabled_ui(ready, |ui| theme::primary(ui, "预览运行"))
                    .inner
                    .on_hover_text("Ctrl+Enter · 仅在离线副本计算，不直接写入")
                    .clicked();
                if (clicked || (accelerator && ready))
                    && let Err(err) = self.start_script()
                {
                    self.script_problem(err);
                }
            }
            if ui.button("API 说明").clicked() {
                self.extensions.prompt = Some(Prompt::Reference);
            }
        });

        let gap = ui.spacing().item_spacing.x;
        let (_, rect) = ui.allocate_space(ui.available_size_before_wrap());
        let split = rect.left() + (rect.width() * 0.56).round();
        let mut left = rect;
        left.max.x = split - gap * 0.5;
        let mut right = rect;
        right.min.x = split + gap * 0.5;
        let mut pane = |rect: egui::Rect, id: &str, render: fn(&mut Studio, &mut Ui)| {
            let mut panel = ui.new_child(
                UiBuilder::new()
                    .id_salt(id)
                    .max_rect(rect)
                    .layout(Layout::top_down(Align::Min)),
            );
            panel.set_clip_rect(rect.intersect(ui.clip_rect()));
            theme::card().show(&mut panel, |ui| {
                ui.set_min_size(ui.available_size());
                render(self, ui);
            });
        };
        pane(left, "script-left", Self::script_source);
        pane(right, "script-right", Self::script_results);
        self.script_prompt(ui.ctx());
    }

    fn script_toolbar(&mut self, ui: &mut Ui) {
        if ui.button("新建").clicked() {
            self.open_draft(Draft {
                source: String::new(),
                path: None,
                preview: false,
            });
        }
        if ui.button("打开…").clicked() {
            self.open_file_dialog(FileTask::OpenScript);
        }
        if ui.button("另存…").clicked() {
            self.open_file_dialog(FileTask::SaveScript);
        }
        ui.menu_button("示例", |ui| {
            for (label, source, preview) in [
                ("快照概览", OVERVIEW, false),
                ("通配符搜索", PATTERN, false),
                ("多编码查找", CODEPAGES, false),
                ("读取地址表", RECORDS, false),
                ("教程批量编辑", TUTORIAL, true),
            ] {
                if ui.button(label).clicked() {
                    self.open_draft(Draft {
                        source: source.to_owned(),
                        path: None,
                        preview,
                    });
                    ui.close();
                }
            }
        });
        if ui
            .checkbox(&mut self.extensions.draft.preview, "允许修改建议")
            .changed()
        {
            self.extensions.invalidate();
        }
        if ui.button("检查语法").clicked() {
            match check_script(&self.extensions.draft.source) {
                Ok(()) => {
                    self.extensions.error = None;
                    self.notice("语法检查通过，尚未运行");
                }
                Err(error) => self.script_problem(error),
            }
        }
    }

    fn plugin_toolbar(&mut self, ui: &mut Ui) {
        if ui.button("导入清单…").clicked() {
            self.open_file_dialog(FileTask::ImportPlugin);
        }
        ui.menu_button("安装示例", |ui| {
            for (name, text) in PLUGINS {
                if ui.button(*name).clicked() {
                    self.review_sample(text);
                    ui.close();
                }
            }
        });
        if ui.button("刷新").clicked() {
            self.refresh_library();
        }
        let selected = self.extensions.selected_plugin();
        let enabled = selected.is_some_and(|p| p.enabled);
        let action = if enabled { "禁用" } else { "启用…" };
        if ui
            .add_enabled(selected.is_some(), egui::Button::new(action))
            .clicked()
            && let Some(item) = self.extensions.selected_plugin().cloned()
        {
            if enabled {
                self.disable_plugin(item);
            } else {
                self.extensions.prompt = Some(Prompt::Enable {
                    item,
                    allow_preview: false,
                });
            }
        }
        if ui
            .add_enabled(
                self.extensions.selected_plugin().is_some(),
                egui::Button::new("移除…"),
            )
            .clicked()
            && let Some(item) = self.extensions.selected_plugin().cloned()
        {
            self.extensions.prompt = Some(Prompt::Remove(item));
        }
        if ui
            .add_enabled(
                self.extensions.selected_plugin().is_some(),
                egui::Button::new("另存源码…"),
            )
            .clicked()
        {
            self.open_file_dialog(FileTask::SaveScript);
        }
    }

    fn script_source(&mut self, ui: &mut Ui) {
        if self.extensions.page == Page::Library {
            self.library_panel(ui);
            return;
        }
        let dirty = self.has_unsaved_extensions();
        let ext = &mut self.extensions;
        let name = ext
            .draft
            .path
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "未命名.lua".to_owned());
        ui.horizontal(|ui| {
            theme::section(ui, &theme::preview(&name, 26));
            if dirty {
                ui.label(RichText::new("未保存").color(theme::AMBER));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(theme::muted(format!(
                    "Lua 5.4   {} / 65536 B",
                    ext.draft.source.len()
                )));
            });
        });
        ui.separator();
        if editor::source_editor(ui, &mut ext.draft.source, ext.document_id) {
            ext.invalidate();
            if ext.draft.source.len() > MAX_SCRIPT_BYTES {
                self.script_problem("文本超过 64 KiB，请缩短后再运行或保存");
            }
        }
    }

    fn library_panel(&mut self, ui: &mut Ui) {
        if !self.extensions.library.loaded {
            self.refresh_library();
        }
        let library = &mut self.extensions.library;
        let count = library.plugins.len();
        ui.horizontal(|ui| {
            theme::section(ui, &format!("已安装插件  {count}"));
            if let Some(reg) = &library.registry {
                ui.label(theme::muted("本机目录"))
                    .on_hover_text(reg.directory().display().to_string());
            }
        });
        ui.separator();
        if count == 0 {
            ui.label("可通过「安装示例」试用插件，或导入自含 Lua 源码的 JSON 清单。");
            ui.add_space(8.);
            for (name, source) in PLUGINS {
                if ui.button(format!("查看并安装 · {name}")).clicked() {
                    self.review_sample(source);
                }
            }
            return;
        }
        let height = (ui.available_height() * 0.3).clamp(70., 180.);
        let mut changed = false;
        ScrollArea::vertical()
            .id_salt("plugin-list")
            .max_height(height)
            .show_rows(ui, 24., count, |ui, range| {
                for index in range {
                    let item = &library.plugins[index];
                    let id = &item.manifest.id;
                    let selected = library.selection.as_ref() == Some(id);
                    let title = format!(
                        "{}   {}   {}  v{}",
                        if item.enabled {
                            "已启用"
                        } else {
                            "已禁用"
                        },
                        theme::preview(&item.manifest.name, 18),
                        theme::preview(id, 24),
                        theme::preview(&item.manifest.version, 12)
                    );
                    if ui
                        .add_sized(
                            [ui.available_width(), 23.],
                            egui::Button::selectable(selected, title).truncate(),
                        )
                        .on_hover_text(format!("{} · {id}", item.manifest.name))
                        .clicked()
                        && !selected
                    {
                        library.selection = Some(id.clone());
                        changed = true;
                    }
                }
            });
        if changed {
            self.extensions.invalidate();
        }
        if let Some(selected) = self.extensions.selected_plugin() {
            ui.separator();
            let item = &selected.manifest;
            ui.add(
                egui::Label::new(theme::mono(format!(
                    "{}  ·  {}",
                    item.id,
                    item.access.label()
                )))
                .truncate(),
            )
            .on_hover_text(&item.id);
            ui.add(egui::Label::new(theme::muted(&item.description)).truncate())
                .on_hover_text(&item.description);
            ui.separator();
            editor::source_view(ui, &item.source, &item.id, ui.available_height());
        }
    }

    fn script_results(&mut self, ui: &mut Ui) {
        let offline = self.live.is_none();
        let frozen = self.has_table_freezes();
        let eligible = offline && !frozen && self.can_apply_patches();
        let image = self.snapshot().cloned();
        let ext = &mut self.extensions;
        let review = ext.review.as_ref().map(|saved| &saved.report);
        let has_review = review.is_some();
        let outputs = review.map_or(0, |r| r.rows().len());
        let changes = review.map_or(0, |r| r.changes().len());
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut ext.changes_tab, false, format!("输出  {outputs}"));
            ui.selectable_value(&mut ext.changes_tab, true, format!("修改  {changes}"));
            if has_review && ui.button("清空").clicked() {
                ext.changes_tab = false;
                ext.review = None;
                ext.error = None;
            }
        });
        ui.separator();
        if let Some(error) = &ext.error {
            ScrollArea::vertical()
                .id_salt("script-error")
                .max_height(156.)
                .show(ui, |ui| {
                    ui.label(RichText::new(theme::preview(error, 2048)).color(theme::ERROR));
                });
            ui.separator();
        }
        if !offline {
            ui.label("当前连接的是协作缓冲区。脚本仅使用离线快照，请先另存副本并单独打开。");
            return;
        }
        if image.is_none() {
            ui.label("请先打开快照或启动交互教程。未打开快照时仍可编辑和检查语法。");
            return;
        }
        let Some(report) = ext.review.as_ref().map(|view| &view.report) else {
            if ext.worker.is_some() {
                ui.label("正在离线计算…");
            } else {
                ui.label("点击「预览运行」或按 Ctrl+Enter 查看输出。");
                ui.add_space(5.);
                ui.label(theme::muted(
                    "数据读取始终针对运行前快照。允许修改建议后，仍需逐批确认。",
                ));
            }
            return;
        };
        let current = image.as_ref().is_some_and(|img| report.still_current(img));
        if !current {
            ui.colored_label(theme::AMBER, "快照已变化，请重新运行");
        }
        let jump = if ext.changes_tab {
            if changes > 0 {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled_ui(eligible && current, |ui| theme::primary(ui, "应用整批…"))
                        .inner
                        .clicked()
                    {
                        ext.prompt = Some(Prompt::Apply);
                    }
                    ui.label(theme::muted(if frozen {
                        "请先解除地址表冻结"
                    } else {
                        "应用后可以一次撤销"
                    }));
                });
                ui.separator();
            }
            changes_list(ui, report, current)
        } else {
            output_list(ui, report, current)
        };
        if let Some(address) = jump {
            self.open_memory_at(address);
        }
    }

    fn script_prompt(&mut self, ctx: &egui::Context) {
        let Some(mut prompt) = self.extensions.prompt.take() else {
            return;
        };
        let mut accept = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::new("script-confirm")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 100.).clamp(340., 650.));
            let mut allowed = true;
            let label = match &mut prompt {
                Prompt::Reference => {
                    reference(ui);
                    ""
                }
                Prompt::Discard(_) => {
                    theme::section(ui, "放弃当前脚本的未保存改动？");
                    ui.label("如需保留，请取消并先另存脚本。");
                    "放弃并载入"
                }
                Prompt::Install { previous, manifest } => {
                    theme::section(
                        ui,
                        if previous.is_some() {
                            "替换同一 ID 的插件"
                        } else {
                            "安装本地插件"
                        },
                    );
                    if let Some(old) = previous {
                        ui.colored_label(
                            theme::AMBER,
                            format!(
                                "已安装 v{} · {}。替换后禁用。",
                                old.manifest.version,
                                old.manifest.access.label()
                            ),
                        );
                    }
                    describe(ui, manifest);
                    if previous.is_some() {
                        "替换并禁用"
                    } else {
                        "安装并保持禁用"
                    }
                }
                Prompt::Enable {
                    item,
                    allow_preview,
                } => {
                    theme::section(ui, "审核并启用插件");
                    describe(ui, &item.manifest);
                    if item.manifest.access == Access::Preview {
                        ui.separator();
                        ui.checkbox(
                            allow_preview,
                            "允许此插件提出离线修改建议，每一批仍需手动确认",
                        );
                        allowed = *allow_preview;
                    }
                    "仅启用，不运行"
                }
                Prompt::Remove(item) => {
                    theme::section(ui, "移除插件注册？");
                    ui.label(format!("{} · {}", item.manifest.name, item.manifest.id));
                    ui.label("原始 JSON 文件将保留。");
                    "移除"
                }
                Prompt::Apply => {
                    theme::section(ui, "确认应用离线快照修改");
                    if let Some(review) = &self.extensions.review {
                        let target = self
                            .active_path
                            .as_ref()
                            .map(|p| p.display().to_string())
                            .or_else(|| self.origin_label.clone())
                            .unwrap_or_else(|| {
                                if self.tutorial.is_some() {
                                    "练习快照".to_owned()
                                } else {
                                    "内存中的离线副本".to_owned()
                                }
                            });
                        let label = match &review.execution {
                            Execution::Editor { .. } => "当前编辑器脚本".into(),
                            Execution::Plugin(plugin) => {
                                format!("{} v{}", plugin.id, plugin.version)
                            }
                        };
                        let source = review.report.original();
                        ui.add(egui::Label::new(format!("目标  {target}")).truncate())
                            .on_hover_text(&target);
                        ui.label(theme::mono(format!(
                            "{:X} – {:X}  ·  {}",
                            source.base(),
                            source.last(),
                            label
                        )));
                        let patches = review.report.changes();
                        let bytes: usize = patches.iter().map(|patch| patch.bytes.len()).sum();
                        ui.label(format!(
                            "共 {} 个位置、{bytes} 字节，将作为一次可撤销编辑应用。",
                            patches.len()
                        ));
                        ui.label(theme::muted("不会直接保存到文件，也不会写入任何协作目标。"));
                        ui.separator();
                        ui.scope(|ui| {
                            ui.set_max_height(230.);
                            changes_list(ui, &review.report, false);
                        });
                    }
                    "确认应用整批"
                }
            };
            ui.separator();
            ui.horizontal(|ui| {
                if !label.is_empty() {
                    accept = ui
                        .add_enabled_ui(allowed, |ui| theme::primary(ui, label))
                        .inner
                        .clicked();
                }
                cancel = ui
                    .button(if label.is_empty() { "关闭" } else { "取消" })
                    .clicked();
            });
        });
        if accept {
            if let Err(error) = self.confirm_extension(prompt) {
                self.script_problem(error);
            }
        } else if !cancel && !modal.should_close() {
            self.extensions.prompt = Some(prompt);
        }
    }
}

fn describe(ui: &mut Ui, item: &Manifest) {
    ui.label(format!("{}   {}   v{}", item.name, item.id, item.version));
    if item.access == Access::Preview {
        ui.colored_label(
            theme::AMBER,
            "权限  可读取快照和地址表，可提出修改 · 不会自动运行",
        );
    } else {
        ui.label("权限  只读快照和地址表 · 不会自动运行");
    }
    ui.add(egui::Label::new(&item.description).truncate())
        .on_hover_text(&item.description);
    ui.separator();
    editor::source_view(ui, &item.source, &item.id, 230.);
}

fn output_list(ui: &mut Ui, report: &Preview, current: bool) -> Option<u64> {
    let mut jump = None;
    let rows = report.rows();
    if rows.is_empty() {
        ui.label("本轮没有输出");
        return None;
    }
    ScrollArea::vertical()
        .id_salt("lua-rows")
        .show_rows(ui, 25., rows.len(), |ui, range| {
            for index in range {
                let row = &rows[index];
                ui.push_id(index, |ui| {
                    ui.horizontal(|ui| {
                        if let Some(address) = row.address
                            && ui
                                .add_enabled(
                                    current,
                                    egui::Button::new(theme::mono(format!("{address:X}"))),
                                )
                                .on_hover_text("跳转到内存查看")
                                .clicked()
                        {
                            jump = Some(address);
                        }
                        let message = format!("{}   {}", row.label, row.value);
                        let response = ui
                            .add(
                                egui::Label::new(
                                    theme::preview(&message, 256).replace(['\r', '\n', '\t'], " "),
                                )
                                .truncate()
                                .sense(egui::Sense::click()),
                            )
                            .on_hover_text(format!(
                                "{}\n右键复制完整内容",
                                theme::preview(&message, 1024)
                            ));
                        if response.secondary_clicked() {
                            ui.ctx().copy_text(message);
                        }
                    })
                });
            }
        });
    jump
}

fn changes_list(ui: &mut Ui, report: &Preview, current: bool) -> Option<u64> {
    let mut jump = None;
    let patches = report.changes();
    if patches.is_empty() {
        ui.label("本轮没有修改建议");
        return None;
    }
    ScrollArea::both()
        .id_salt("lua-changes")
        .max_height(ui.available_height().max(60.))
        .show_rows(ui, 24., patches.len(), |ui, range| {
            for index in range {
                let patch = &patches[index];
                let before = report
                    .original()
                    .read(patch.address, patch.bytes.len())
                    .expect("preview is range checked");
                ui.push_id(index, |ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                current,
                                egui::Button::new(theme::mono(format!("{:08X}", patch.address))),
                            )
                            .on_hover_text("跳转到内存查看")
                            .clicked()
                        {
                            jump = Some(patch.address);
                        }
                        let hex = |bytes: &[u8]| {
                            bytes
                                .iter()
                                .map(|byte| format!("{byte:02X}"))
                                .collect::<Vec<_>>()
                                .join(" ")
                        };
                        let text = format!("{}  →  {}", hex(before), hex(&patch.bytes));
                        let response = ui
                            .add(
                                egui::Label::new(theme::mono(&text))
                                    .extend()
                                    .sense(egui::Sense::click()),
                            )
                            .on_hover_text("右键复制修改前后的全部字节");
                        if response.secondary_clicked() {
                            ui.ctx().copy_text(text);
                        }
                    })
                });
            }
        });
    jump
}

fn reference(ui: &mut Ui) {
    theme::section(ui, "Lua 5.4 · 离线快照 API");
    ui.label(
        "地址可用 Lua 整数或十六进制字符串。读取的是执行前快照，每项修改需在范围内且不能重叠。",
    );
    ui.separator();
    ScrollArea::vertical().max_height(255.).show(ui, |ui| {
        for (call, note) in [
            (
                "snapshotBase(), snapshotSize(), pointerSize()",
                "基址、快照长度和指针宽度，单位为字节",
            ),
            (
                "emit(label, value[, address]), print(...)",
                "向结果表格输出标量，可标注跳转地址",
            ),
            (
                "getAddress(expr), addressHex(address)",
                "解析地址，或以十六进制显示整数地址",
            ),
            (
                "readInteger(addr[, signed]), readQword(addr)",
                "读取小端整数，另有 readByte、readSmallInteger、readPointer",
            ),
            ("readFloat(addr), readDouble(addr)", "浮点数"),
            ("readBytes(addr, count, true)", "返回从 1 开始的字节数组"),
            (
                "readString(addr, count[, wide])",
                "UTF-8 字节或 UTF-16LE 编码单元",
            ),
            (
                "AOBScan(pattern[, start, end, limit])",
                "找到时返回 Count 和从 0 开始的地址列表，否则为 nil",
            ),
            (
                "findValue(kind, value[, start, end, limit])",
                "按类型搜索。例 findValue(\"gbk\", \"中文\")，区间包含首尾地址",
            ),
            (
                "canProposeChanges()",
                "仅当本次脚本获准提出修改建议时返回 true",
            ),
            (
                "getAddressList()[0], stageRecord(id, value)",
                "读取地址表数据或提出记录修改",
            ),
            (
                "writeInteger(addr, value), writeBytes(addr, ...)",
                "提出修改。另支持浮点、字符串与多种整型",
            ),
            (
                "readValue(addr, kind[, length, hex, bitStart])",
                "格式化数值或文本。支持 gbk、gb18030、big5、windows-1252、shift_jis",
            ),
            (
                "writeValue(addr, kind, value[, length, hex, bitStart])",
                "按类型验证修改，包括只影响指定位的 bits",
            ),
        ] {
            ui.label(theme::mono(call));
            ui.label(theme::muted(note));
        }
    });
    ui.separator();
    ui.label("每轮独立。脚本最多 64 KiB，Lua 堆 8 MiB，执行上限 100 万条指令或 2 秒。无系统、网络、文件和动态加载接口。");
}
