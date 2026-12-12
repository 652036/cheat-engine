use super::*;

pub(super) struct FilterDraft {
    min_depth: usize,
    negative: bool,
    skip_null: bool,
    root_start: String,
    root_end: String,
    suffix: String,
}

impl Default for FilterDraft {
    fn default() -> Self {
        Self {
            min_depth: 1,
            negative: false,
            skip_null: false,
            root_start: String::new(),
            root_end: String::new(),
            suffix: String::new(),
        }
    }
}

impl FilterDraft {
    fn ui(&mut self, ui: &mut egui::Ui, max_depth: usize) {
        self.min_depth = self.min_depth.min(max_depth);
        egui::CollapsingHeader::new("高级约束").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("最小层数");
                ui.add(egui::DragValue::new(&mut self.min_depth).range(1..=max_depth));
                ui.checkbox(&mut self.negative, "允许负偏移");
                ui.checkbox(&mut self.skip_null, "忽略空指针");
                ui.label("根地址范围");
                ui.add(hex_field(&mut self.root_start, "起点", 126.));
                ui.label("至");
                ui.add(hex_field(&mut self.root_end, "终点", 126.));
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("结尾偏移");
                ui.add(hex_field(&mut self.suffix, "+18, +28", 190.));
                ui.label(theme::muted("按解引用顺序填写十六进制偏移，逗号分隔。"));
            });
        });
    }

    fn compile(&self) -> ce_core::Result<PointerConstraints> {
        let address = |text: &str| {
            (!text.trim().is_empty())
                .then(|| parse_address(text))
                .transpose()
        };
        let ending_offsets = if self.suffix.trim().is_empty() {
            vec![]
        } else {
            self.suffix
                .split(',')
                .map(|part| parse_address_offset(part.trim()))
                .collect::<ce_core::Result<_>>()?
        };
        Ok(PointerConstraints {
            min_depth: self.min_depth,
            negative_offsets: self.negative,
            skip_null: self.skip_null,
            root_start: address(&self.root_start)?,
            root_end: address(&self.root_end)?,
            ending_offsets,
        })
    }
}

impl PointerView {
    pub(super) fn controls(
        &mut self,
        ui: &mut egui::Ui,
        image: &Snapshot,
        action: &mut Option<PointerAction>,
    ) {
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                theme::section(
                    ui,
                    if self.dirty {
                        "指针扫描 *"
                    } else {
                        "指针扫描"
                    },
                );
                ui.label(theme::muted("地址和偏移以十六进制填写。"));
                if ui
                    .add_enabled(self.job.is_none(), egui::Button::new("打开指针结果…"))
                    .clicked()
                {
                    *action = Some(PointerAction::File(FileTask::OpenPointers));
                }
            });
            ui.add_space(2.0);
            let mut start = false;
            ui.add_enabled_ui(self.job.is_none(), |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("目标地址");
                    let input = ui.add(hex_field(&mut self.target, "十六进制地址", 144.0));
                    ui.separator();
                    ui.label("指针宽度");
                    ui.selectable_value(&mut self.options.pointer_width, 4, "32 位");
                    ui.selectable_value(&mut self.options.pointer_width, 8, "64 位");
                    ui.label("最大层数");
                    ui.add(egui::DragValue::new(&mut self.options.max_depth).range(1..=16));
                    ui.label("最大偏移");
                    ui.add(hex_field(&mut self.offset_input, "1000", 72.0));
                    start = theme::primary(ui, "扫描指针").clicked()
                        || (input.lost_focus()
                            && ui.is_enabled()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter)));
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("地址对齐");
                    ui.add(egui::DragValue::new(&mut self.alignment).range(0..=4096));
                    ui.label(theme::muted("0 为指针宽度，1 为逐字节"));
                    ui.separator();
                    ui.label("结果上限");
                    ui.add(
                        egui::DragValue::new(&mut self.options.max_results)
                            .range(1..=100_000)
                            .speed(20),
                    );
                });
                self.filters.ui(ui, self.options.max_depth);
            });
            if start {
                let input = parse_address(&self.target).and_then(|target| {
                    image.offset(target)?;
                    let max_offset = parse_address(&self.offset_input)?;
                    Ok((target, max_offset, self.filters.compile()?))
                });
                match input {
                    Ok((target, max_offset, filters)) => {
                        let image = image.clone();
                        let options = PointerOptions {
                            max_offset,
                            alignment: self.alignment as u64,
                            ..self.options.clone()
                        };
                        self.replace_with(Pending::Scan {
                            image,
                            target,
                            options,
                            filters,
                        });
                        ui.ctx().request_repaint_after(Duration::from_millis(40));
                    }
                    Err(error) => self.error = Some(format!("扫描参数无效：{error}")),
                }
            }
            if let Some(job) = &self.job {
                ui.horizontal(|ui| {
                    ui.label(job.title);
                    if matches!(job.title, "载入复核文件" | "打开指针结果") {
                        ui.spinner();
                    } else {
                        ui.add(
                            egui::ProgressBar::new(job.progress.fraction())
                                .desired_width(210.0)
                                .show_percentage(),
                        );
                    }
                    if ui
                        .add_enabled(!job.progress.is_cancelled(), egui::Button::new("取消"))
                        .clicked()
                    {
                        job.progress.cancel();
                    }
                });
            }
            if let Some(status) = &self.status {
                ui.label(theme::muted(status));
            }
            if let Some(error) = &self.error {
                feedback(ui, error);
            }
        });
    }

    pub(super) fn comparison_controls(
        &mut self,
        ui: &mut egui::Ui,
        current: Option<&Snapshot>,
        action: &mut Option<PointerAction>,
    ) {
        let Some(data) = self.checked.as_ref().or(self.data.as_ref()).cloned() else {
            return;
        };
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add_enabled_ui(self.job.is_none(), |ui| {
                ui.horizontal_wrapped(|ui| {
                    theme::section(ui, "复核指针");
                    ui.label("文件基址");
                    ui.add(hex_field(&mut self.comparison_base, "初次基址", 130.))
                        .on_hover_text("载入新复核快照时使用。");
                    if ui.button("选择复核快照").clicked() {
                        *action = Some(PointerAction::ChooseComparison);
                    }
                    if let Some((path, other)) = &self.comparison {
                        let display = path
                            .file_name()
                            .unwrap_or(path.as_os_str())
                            .to_string_lossy();
                        ui.label(theme::muted(format!(
                            "{} @ {:X}",
                            theme::preview(&display, 28),
                            other.base()
                        )))
                        .on_hover_text(path.display().to_string());
                        if current.is_some() && theme::quiet(ui, "使用当前快照").clicked() {
                            self.comparison = None;
                        }
                    } else if let Some(image) = current {
                        ui.label(theme::muted(format!("当前快照 @ {:X}", image.base())));
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("复核地址");
                    ui.add(hex_field(&mut self.comparison_target, "移动后的目标", 135.));
                    ui.checkbox(&mut self.rebase, "按新基址平移根地址");
                    let candidate = self.comparison.as_ref().map(|(_, s)| s).or(current);
                    let label = if self.checked.is_some() {
                        "继续复核"
                    } else {
                        "执行复核"
                    };
                    if ui
                        .add_enabled(
                            candidate.is_some() && !data.results.paths.is_empty(),
                            egui::Button::new(label),
                        )
                        .clicked()
                        && let Some(image) = candidate.cloned()
                    {
                        let do_rebase = self.rebase;
                        match parse_address(&self.comparison_target) {
                            Ok(target) => self.start_job("复核指针", move |progress| {
                                data.recheck(&image, target, do_rebase, progress)
                                    .map(JobOutput::Checked)
                            }),
                            Err(e) => self.error = Some(format!("复核地址无效：{e}")),
                        }
                        ui.ctx().request_repaint_after(Duration::from_millis(40));
                    }
                    if ui.button("保存当前结果…").clicked() {
                        *action = Some(PointerAction::File(FileTask::SavePointers));
                    }
                });
            });
        });
    }
}
