use super::*;

const ALL_NUMERIC_LABEL: &str = "全部数值";
const KINDS: [Kind; 15] = [
    Kind::U8,
    Kind::U16,
    Kind::U32,
    Kind::U64,
    Kind::I8,
    Kind::I16,
    Kind::I32,
    Kind::I64,
    Kind::F32,
    Kind::F64,
    Kind::Utf8,
    Kind::Utf16,
    Kind::Bytes,
    Kind::Bits,
    Kind::Group,
];
const ALL_MODES: [Mode; 12] = [
    Mode::Exact,
    Mode::Between,
    Mode::Greater,
    Mode::Less,
    Mode::Unknown,
    Mode::Changed,
    Mode::Unchanged,
    Mode::Increased,
    Mode::Decreased,
    Mode::IncreasedBy,
    Mode::DecreasedBy,
    Mode::Refresh,
];

fn draw_range(ui: &mut Ui, draft: &mut Draft) {
    let widths = ((ui.available_width() - 8.0) / 2.0).max(70.0);
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            field_label(ui, "从地址");
            ui.add(
                TextEdit::singleline(&mut draft.start)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(widths - 8.0)
                    .hint_text("起始"),
            );
        });
        ui.vertical(|ui| {
            field_label(ui, "到地址");
            ui.add(
                TextEdit::singleline(&mut draft.end)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(widths - 8.0)
                    .hint_text("末尾"),
            );
        });
    });
    ui.add_space(3.0);
    ComboBox::from_id_salt("scan-alignment")
        .width(ui.available_width() - 21.0)
        .selected_text(draft.alignment.label())
        .show_ui(ui, |ui| {
            for alignment in [AlignInput::Any, AlignInput::Multiple, AlignInput::Suffix] {
                ui.selectable_value(&mut draft.alignment, alignment, alignment.label());
            }
        });
    match draft.alignment {
        AlignInput::Any => {}
        AlignInput::Multiple => {
            ui.add(
                TextEdit::singleline(&mut draft.multiple)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(f32::INFINITY)
                    .hint_text("十进制倍数"),
            );
        }
        AlignInput::Suffix => {
            ui.add(
                TextEdit::singleline(&mut draft.suffix)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(f32::INFINITY)
                    .hint_text("十六进制后缀"),
            );
        }
    }
    ui.label(muted("地址以十六进制填写，留空使用完整快照。").small());
}

fn field_label(ui: &mut Ui, label: &str) {
    ui.label(heading(label, 12.0).color(MUTED));
}

pub(super) struct State<'a> {
    pub(super) image: Option<&'a Snapshot>,
    pub(super) progress: Option<Progress>,
    pub(super) live: bool,
    pub(super) blocked: bool,
    pub(super) action: &'a mut Option<Action>,
}

pub(super) fn draw(ui: &mut Ui, page: &mut Page, state: State<'_>) {
    let has_result = page.result().is_some();
    ui.horizontal(|ui| {
        if let Some(progress) = &state.progress {
            if quiet(ui, "取消扫描").on_hover_text("Esc").clicked() {
                page.auto = None;
                progress.cancel();
            }
            ui.add(
                egui::ProgressBar::new(progress.fraction())
                    .desired_width(ui.available_width())
                    .show_percentage(),
            );
        } else {
            ui.add_enabled_ui(!state.blocked && state.image.is_some(), |ui| {
                let label = if has_result {
                    "再次扫描"
                } else {
                    "首次扫描"
                };
                if theme::primary_size(ui, label, Vec2::new(102.0, 25.0))
                    .on_hover_text("F5")
                    .clicked()
                {
                    *state.action = Some(Action::Start);
                }
            });
            if ui
                .add_enabled(!state.blocked && has_result, egui::Button::new("重置"))
                .clicked()
            {
                *state.action = Some(Action::Reset);
            }
            if has_result
                && ui
                    .add_enabled(!state.blocked, egui::Button::new("下一快照…"))
                    .on_hover_text("载入下一份同布局快照，保留所有标签和历史")
                    .clicked()
            {
                *state.action = Some(Action::File(FileTask::OpenNext));
            }
        }
    });
    ui.separator();
    ui.add_enabled_ui(!state.blocked, |ui| {
        ScrollArea::vertical()
            .id_salt("scan-options")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let draft = &mut page.draft;
                kind_input(ui, draft, has_result);
                mode_input(ui, draft, has_result);
                if value_input(ui, draft, has_result) && state.image.is_some() {
                    *state.action = Some(Action::Start);
                }
                if has_result {
                    ui.separator();
                    let previous = draft.reference;
                    reference(ui, &mut draft.reference, &page.saved, state.action);
                    if previous != draft.reference
                        && matches!(draft.reference, Reference::Saved(_) | Reference::Compared)
                    {
                        page.columns.reference = true;
                    }
                    if state.live {
                        ui.horizontal(|ui| {
                            let mut running = page.auto.is_some();
                            if ui
                                .checkbox(&mut running, "定时复扫")
                                .on_hover_text("仅在当前协作数据刷新后扫描，离开本页或按 Esc 停止")
                                .changed()
                            {
                                page.auto = running.then(Instant::now);
                            }
                            ui.add(
                                egui::DragValue::new(&mut page.interval)
                                    .range(250..=60000)
                                    .speed(25.0)
                                    .suffix(" ms"),
                            );
                            if running {
                                ui.label(muted("Esc 停止"));
                            }
                        });
                    }
                } else {
                    ui.separator();
                    if !page.saved.is_empty() {
                        ui.collapsing(format!("已保留 {} 个参照", page.saved.len()), |ui| {
                            for (index, item) in page.saved.iter().enumerate() {
                                ui.horizontal_wrapped(|ui| {
                                    if ui
                                        .selectable_value(
                                            &mut draft.reference,
                                            Reference::Saved(index),
                                            theme::preview(&item.name, 18),
                                        )
                                        .clicked()
                                    {
                                        page.columns.reference = true;
                                    }
                                    if quiet(ui, "另存…").clicked() {
                                        draft.reference = Reference::Saved(index);
                                        *state.action =
                                            Some(Action::File(FileTask::SaveScanReference));
                                    }
                                    if quiet(ui, "删除").clicked() {
                                        draft.reference = Reference::Saved(index);
                                        *state.action = Some(Action::RemoveReference);
                                    }
                                });
                            }
                        });
                    }
                    egui::CollapsingHeader::new(heading("地址范围与对齐", 13.0))
                        .id_salt("scan-range-options")
                        .default_open(true)
                        .show(ui, |ui| draw_range(ui, draft));
                }
            });
    });
}

fn kind_input(ui: &mut Ui, draft: &mut Draft, found: bool) {
    ui.horizontal(|ui| {
        field_label(ui, "数据类型");
        ui.add_enabled_ui(!found, |ui| {
            let old = (!draft.query.all_numeric).then_some(draft.query.kind);
            let mut selection = old;
            ComboBox::from_id_salt("scan-kind")
                .width(ui.available_width() - 8.0)
                .selected_text(selection.map_or(ALL_NUMERIC_LABEL, kind_label))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut selection, None, ALL_NUMERIC_LABEL)
                        .on_hover_text("同时匹配 u8、u16、u32、u64、f32、f64");
                    if let Some(kind) = crate::views::custom::options(ui, draft.query.kind) {
                        selection = Some(kind);
                    }
                    for kind in KINDS
                        .into_iter()
                        .chain(ce_core::LegacyEncoding::ALL.map(Kind::CodePage))
                    {
                        ui.selectable_value(&mut selection, Some(kind), kind_label(kind));
                    }
                });
            if selection != old {
                draft.query.all_numeric = selection.is_none();
                draft.query.kind = selection.unwrap_or(Kind::U32);
                draft.query.value_len = 0;
                draft.query.hex = false;
                draft.options = SearchOptions::default();
            }
        });
    });
    if let Kind::Custom(format) = draft.query.kind
        && !draft.query.all_numeric
    {
        ui.horizontal(|ui| {
            field_label(ui, "数值格式");
            if found {
                ui.label(mono(format.to_string()));
            } else if crate::views::custom::editor(ui, &mut draft.query.kind) {
                draft.query.hex = false;
                draft.query.value_len = 0;
            }
            ui.label(muted(format!("{} 字节", format.width())).small());
        });
    }
}

fn mode_input(ui: &mut Ui, draft: &mut Draft, found: bool) {
    if !valid_mode(draft.query.kind, draft.query.mode, found) {
        draft.query.mode = Mode::Exact;
    }
    ui.horizontal(|ui| {
        field_label(ui, "匹配方式");
        ComboBox::from_id_salt("scan-mode")
            .width(ui.available_width() - 8.0)
            .selected_text(mode_label(draft.query.mode))
            .show_ui(ui, |ui| {
                for mode in ALL_MODES {
                    if valid_mode(draft.query.kind, mode, found) {
                        ui.selectable_value(&mut draft.query.mode, mode, mode_label(mode));
                    }
                }
            });
    });
}

fn value_input(ui: &mut Ui, draft: &mut Draft, found: bool) -> bool {
    let mut start = false;
    let query = &mut draft.query;
    let range = query.mode == Mode::Between;
    let percent = found
        && query.kind.is_numeric()
        && matches!(
            query.mode,
            Mode::Between | Mode::IncreasedBy | Mode::DecreasedBy
        );
    if !percent {
        query.percentage = false;
    }
    if takes_value(query.mode) {
        ui.horizontal(|ui| {
            field_label(
                ui,
                if range {
                    "值范围　"
                } else {
                    "搜索值　"
                },
            );
            let width = ui.available_width();
            let input = if range {
                (width - 32.0) / 2.0
            } else {
                width - 10.0
            };
            let response = ui.add(
                TextEdit::singleline(&mut query.value)
                    .id_salt("scan-value")
                    .font(egui::TextStyle::Monospace)
                    .desired_width(input)
                    .hint_text(if range {
                        "下限"
                    } else {
                        value_hint(query.kind)
                    }),
            );
            start = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if range {
                ui.label("–");
                let response = ui.add(
                    TextEdit::singleline(&mut query.value2)
                        .id_salt("scan-upper-value")
                        .font(egui::TextStyle::Monospace)
                        .desired_width(input)
                        .hint_text("上限"),
                );
                start |= response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            }
        });
    }
    if matches!(query.mode, Mode::Refresh | Mode::Unknown) {
        draft.options.inverse = false;
    } else {
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut draft.options.inverse, "反向筛选")
                .on_hover_text("保留当前范围中不符合条件的项");
            if takes_value(query.mode)
                && (query.kind.is_int() || query.kind.is_float() && query.mode == Mode::Exact)
                && !query.percentage
            {
                ui.checkbox(&mut query.hex, "十六进制")
                    .on_hover_text("浮点数按原始位模式输入。全部数值模式下仅匹配整数。");
            } else {
                query.hex = false;
            }
            if percent && ui.checkbox(&mut query.percentage, "百分比").changed() {
                query.hex = false;
            }
        });
    }
    if (query.kind.is_float() || query.all_numeric) && !query.hex && query.mode == Mode::Exact {
        ui.horizontal(|ui| {
            field_label(ui, "浮点精度");
            ComboBox::from_id_salt("float-mode")
                .width(ui.available_width() - 8.0)
                .selected_text(float_label(query.float_mode))
                .show_ui(ui, |ui| {
                    for mode in [
                        FloatMode::Exact,
                        FloatMode::Rounded,
                        FloatMode::Extreme,
                        FloatMode::Truncated,
                    ] {
                        ui.selectable_value(&mut query.float_mode, mode, float_label(mode));
                    }
                });
        });
    }
    match query.kind {
        Kind::Utf8 | Kind::Utf16 => {
            ui.horizontal_wrapped(|ui| {
                if query.mode == Mode::Exact {
                    ui.checkbox(&mut query.case_sensitive, "区分大小写");
                }
                ui.add_enabled(
                    !found,
                    egui::Checkbox::new(&mut draft.options.both_strings, "两种编码"),
                )
                .on_hover_text("同时扫描 UTF-8 和 UTF-16 LE");
            });
        }
        Kind::CodePage(encoding) => {
            ui.horizontal_wrapped(|ui| {
                if query.mode == Mode::Exact {
                    ui.checkbox(&mut query.case_sensitive, "区分大小写");
                }
                ui.label(muted(format!("{} · 按字节定宽", encoding.label())).small());
            });
        }
        Kind::Bits => {
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled(
                    !found,
                    egui::Checkbox::new(&mut draft.options.any_bit, "任意起始位"),
                );
                if !draft.options.any_bit {
                    ui.add_enabled(
                        !found,
                        egui::DragValue::new(&mut query.bit_start)
                            .range(0..=7)
                            .prefix("位 "),
                    );
                }
                if query.mode == Mode::Exact {
                    ui.checkbox(&mut draft.options.decimal_bits, "十进制");
                }
            });
            if !found && query.mode == Mode::Exact && draft.options.decimal_bits {
                ui.horizontal(|ui| {
                    field_label(ui, "位数");
                    ui.add(egui::DragValue::new(&mut query.value_len).range(0..=64));
                    ui.label(muted("0 表示自动"));
                });
            }
        }
        Kind::Bytes => {
            ui.label(muted("示例  48 8B ?? A? ?F    ? 可匹配任意半字节").small());
        }
        Kind::Group => {
            ui.label(muted("示例  4:100 w:2 f:1.25  或  2r:10-20 s:'OK'").small());
        }
        _ => {}
    }
    if query.mode == Mode::Unknown && !query.kind.is_numeric() {
        ui.horizontal(|ui| {
            field_label(ui, "固定长度");
            let max = if query.kind == Kind::Bits { 64 } else { 65536 };
            query.value_len = query.value_len.clamp(1, max);
            ui.add(egui::DragValue::new(&mut query.value_len).range(1..=max));
            ui.label(muted(length_unit(query.kind)).small());
        });
    }
    start
}

fn reference(ui: &mut Ui, reference: &mut Reference, saved: &[Named], action: &mut Option<Action>) {
    ui.horizontal(|ui| {
        field_label(ui, "比较参照");
        let current = match *reference {
            Reference::Saved(index) => &saved[index].name,
            _ => reference.label(),
        };
        ComboBox::from_id_salt("scan-reference")
            .width(ui.available_width() - 8.0)
            .selected_text(theme::preview(current, 19))
            .show_ui(ui, |ui| {
                for key in [Reference::Last, Reference::First, Reference::Compared] {
                    ui.selectable_value(reference, key, key.label());
                }
                for (index, item) in saved.iter().enumerate() {
                    ui.selectable_value(reference, Reference::Saved(index), &item.name);
                }
            });
    });
    ui.horizontal_wrapped(|ui| {
        if quiet(ui, "保存参照…")
            .on_hover_text("命名并保存当前快照作为比较基准")
            .clicked()
        {
            *action = Some(Action::SaveReference);
        }
        if quiet(ui, "载入参照…")
            .on_hover_text("从同布局的快照或 .cescan 载入比较基准")
            .clicked()
        {
            *action = Some(Action::File(FileTask::OpenScanReference));
        }
        if quiet(ui, "另存…")
            .on_hover_text("另存当前所选参照的原始快照")
            .clicked()
        {
            *action = Some(Action::File(FileTask::SaveScanReference));
        }
        if ui
            .add_enabled(
                matches!(reference, Reference::Saved(_)),
                egui::Button::new("删除"),
            )
            .clicked()
        {
            *action = Some(Action::RemoveReference);
        }
    });
}
