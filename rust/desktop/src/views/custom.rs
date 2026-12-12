//! Compact numeric format editor shared by every native type selector.
//! Presets only contain validated descriptors. A table's CE name never
//! participates in matching or restoring them.

use crate::theme;
use ce_core::{Kind, NumericFormat};
use eframe::egui;

use crate::settings::MAX_NUMERIC_PRESETS as MAX_PRESETS;

fn key() -> egui::Id {
    egui::Id::new("numeric_format_presets")
}

pub(crate) fn sync(ctx: &egui::Context, presets: &mut Vec<NumericFormat>) {
    ctx.data_mut(|data| {
        if let Some(saved) = data.get_temp::<Vec<NumericFormat>>(key()) {
            if *presets != saved {
                *presets = saved;
            }
        } else {
            data.insert_temp(key(), presets.clone());
        }
    });
}

fn presets(ctx: &egui::Context) -> Vec<NumericFormat> {
    ctx.data(|data| data.get_temp(key()).unwrap_or_default())
}

fn toggle_preset(ctx: &egui::Context, format: NumericFormat) {
    let mut items = presets(ctx);
    if items.contains(&format) {
        items.retain(|&item| item != format);
    } else if items.len() < MAX_PRESETS {
        items.insert(0, format);
    }
    ctx.data_mut(|data| data.insert_temp(key(), items));
}

fn default_format() -> NumericFormat {
    NumericFormat::new(Kind::U16, true, 0).expect("valid default format")
}

pub(crate) fn options(ui: &mut egui::Ui, current: Kind) -> Option<Kind> {
    let selected = matches!(current, Kind::Custom(_));
    let mut choice = None;
    if ui
        .selectable_label(selected, "自定义数值…")
        .on_hover_text("设置大小端、整数或浮点存储和定点小数")
        .clicked()
    {
        choice = Some(if selected {
            current
        } else {
            Kind::Custom(default_format())
        });
    }
    for format in presets(ui.ctx()) {
        if ui
            .selectable_label(current == Kind::Custom(format), format!("预设 · {format}"))
            .clicked()
        {
            choice = Some(Kind::Custom(format));
        }
    }
    ui.separator();
    choice
}

pub(crate) fn editor(ui: &mut egui::Ui, kind: &mut Kind) -> bool {
    let Kind::Custom(mut format) = *kind else {
        return false;
    };
    let button = ui
        .button(theme::mono(format!("{format} …")))
        .on_hover_text("编辑和保存数值格式");
    egui::Popup::from_toggle_button_response(&button)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(258.0)
        .show(|ui| {
            ui.set_min_width(252.0);
            theme::section(ui, "自定义数值");
            ui.separator();
            let mut base = format.base();
            let mut big_endian = format.is_big_endian();
            let mut decimals = format.decimals();
            for row in NumericFormat::BASES.chunks(4) {
                ui.horizontal(|ui| {
                    for &candidate in row {
                        if ui
                            .add_sized(
                                [53.0, 22.0],
                                egui::Button::selectable(
                                    base == candidate,
                                    theme::mono(candidate.to_string()),
                                ),
                            )
                            .on_hover_text(super::kind_label(candidate))
                            .clicked()
                        {
                            base = candidate;
                        }
                    }
                });
            }
            ui.horizontal(|ui| {
                ui.label("字节序");
                ui.selectable_value(&mut big_endian, false, "小端 LE");
                ui.selectable_value(&mut big_endian, true, "大端 BE");
            });
            if base.is_int() {
                ui.horizontal(|ui| {
                    ui.label("定点小数");
                    ui.add(
                        egui::DragValue::new(&mut decimals)
                            .range(0..=NumericFormat::MAX_DECIMALS)
                            .speed(0.1)
                            .suffix(" 位"),
                    );
                    ui.label(theme::muted("0 表示整数"));
                });
            } else {
                decimals = 0;
                ui.label(theme::muted("IEEE 754 · 仅接受有限值"));
            }
            format =
                NumericFormat::new(base, big_endian, decimals).expect("validated selector values");
            ui.horizontal(|ui| {
                ui.label(theme::mono(format.to_string()).color(theme::ACCENT));
                ui.label(theme::muted(format!("{} 字节", format.width())));
                if decimals != 0 {
                    ui.label(theme::muted(format!("原值 ÷ 10^{decimals}")));
                }
            });
            ui.separator();
            let items = presets(ui.ctx());
            let saved = items.contains(&format);
            ui.horizontal(|ui| {
                let label = if saved {
                    "移除预设"
                } else {
                    "保存预设"
                };
                if ui
                    .add_enabled(saved || items.len() < MAX_PRESETS, egui::Button::new(label))
                    .on_disabled_hover_text("最多 12 个预设，请先移除不用的格式")
                    .on_hover_text("预设可在扫描、内存、地址表和结构字段中直接复用")
                    .clicked()
                {
                    toggle_preset(ui.ctx(), format);
                }
                if ui.button("复制格式").clicked() {
                    ui.ctx().copy_text(format.to_string());
                }
                if theme::primary(ui, "完成").clicked() {
                    ui.close();
                }
            });
        });
    let changed = *kind != Kind::Custom(format);
    *kind = Kind::Custom(format);
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_round_trip_without_automatic_binding_or_eviction() {
        let first = default_format();
        let mut settings = vec![first];
        let ui = egui::Context::default();
        sync(&ui, &mut settings);
        assert_eq!(presets(&ui), settings);
        for decimals in 1..=NumericFormat::MAX_DECIMALS {
            toggle_preset(&ui, NumericFormat::new(Kind::I64, false, decimals).unwrap());
        }
        sync(&ui, &mut settings);
        assert_eq!(settings.len(), MAX_PRESETS);
        assert!(settings.contains(&first));
        toggle_preset(&ui, first);
        sync(&ui, &mut settings);
        assert!(!settings.contains(&first));
        let next = egui::Context::default();
        sync(&next, &mut settings);
        assert_eq!(presets(&next), settings);
    }
}
