use super::*;

impl PointerView {
    pub(super) fn results(
        &mut self,
        ui: &mut egui::Ui,
        image: Option<&Snapshot>,
        table_width: usize,
    ) -> Option<PointerAction> {
        let data = self.checked.as_ref().or(self.data.as_ref())?;
        let mut action = None;
        let mut restore = false;
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let target = data.target;
            let rows = &data.results.paths;
            ui.horizontal_wrapped(|ui| {
                theme::section(
                    ui,
                    if self.checked.is_some() {
                        "复核结果"
                    } else {
                        "扫描结果"
                    },
                );
                ui.label(theme::muted(format!(
                    "{} 条路径 · {} 位指针",
                    rows.len(),
                    data.pointer_width * 8
                )));
                ui.label(theme::mono(format!("目标 {target:016X}")));
                if self.checked.is_some() {
                    if self.original_dirty {
                        ui.colored_label(theme::AMBER, "原扫描结果未保存")
                            .on_hover_text(
                                "保存当前复核结果只保留子集。查看原扫描结果后可另存完整路径。",
                            );
                    }
                    if theme::quiet(ui, "查看原扫描结果").clicked() {
                        restore = true;
                    }
                }
                if data.results.truncated {
                    ui.label(egui::RichText::new("原扫描达到结果或搜索上限").color(theme::AMBER));
                }
            });
            if rows.is_empty() {
                ui.add_space(8.0);
                ui.label(theme::muted("没有找到解析到目标的路径。"));
                return;
            }
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt("pointer_rows")
                .max_height(270.0)
                .auto_shrink([false, true])
                .show_rows(ui, 25.0, rows.len(), |ui, range| {
                    for index in range {
                        let address = &rows[index];
                        let offsets = address
                            .offsets
                            .iter()
                            .copied()
                            .map(signed_hex)
                            .collect::<Vec<_>>()
                            .join(" → ");
                        let text = format!("{}  →  {offsets}", address.base_expression());
                        let accepted = ui
                            .add_sized(
                                [ui.available_width(), 25.0],
                                egui::Button::selectable(
                                    self.selected == Some(index),
                                    theme::mono(&text),
                                )
                                .small()
                                .truncate(),
                            )
                            .on_hover_text(&text);
                        accepted.context_menu(|ui| {
                            if ui.button("复制完整路径").clicked() {
                                ui.ctx().copy_text(address.expression());
                                ui.close();
                            }
                        });
                        if accepted.clicked() {
                            self.selected = Some(index);
                        }
                        if accepted.clicked()
                            && crate::scanner::repeated_click(ui, &mut self.last_click, index)
                            && let AddressBase::Absolute(root) = address.base
                            && image.is_some_and(|image| image.offset(root).is_ok())
                        {
                            action = Some(PointerAction::View(root));
                        }
                    }
                });
            if let Some(address) = self.selected.and_then(|index| rows.get(index)) {
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    self.watch_type.ui(ui, "pointer_watch_type", false);
                    let add = ui.add_enabled(
                        table_width == data.pointer_width,
                        egui::Button::new("添加到地址表"),
                    );
                    if table_width != data.pointer_width {
                        add.on_disabled_hover_text("请先在地址表的解析设置中选择相同的指针位宽。");
                        ui.label(theme::muted("地址表指针位宽与此结果不同"));
                    } else if add.clicked() {
                        match self.watch_type.value_type() {
                            Ok(ty) => action = Some(PointerAction::Add(address.clone(), ty)),
                            Err(error) => self.error = Some(format!("数据类型无效：{error}")),
                        }
                    }
                    if let AddressBase::Absolute(root) = address.base
                        && image.is_some_and(|image| image.offset(root).is_ok())
                        && theme::quiet(ui, "查看根地址").clicked()
                    {
                        action = Some(PointerAction::View(root));
                    }
                });
            }
        });
        if restore {
            self.replace_with(Pending::Original);
        }
        action
    }
}
