use super::*;

pub(super) fn snapshot_value(image: &Snapshot, address: u64, ty: ValueType, hex: bool) -> String {
    // Results may contain very long strings or byte patterns. Bound the work per visible cell.
    const PREVIEW_BYTES: usize = 96;
    if ty.width() > PREVIEW_BYTES {
        return image.read(address, PREVIEW_BYTES).map_or_else(
            |_| "—".into(),
            |bytes| {
                let mut text = match ty.kind() {
                    Kind::CodePage(encoding) => {
                        let text = bytes.split(|&byte| byte == 0).next().unwrap_or(bytes);
                        (0..=3)
                            .find_map(|cut| {
                                encoding.decode(&text[..text.len().saturating_sub(cut)])
                            })
                            .map_or_else(|| "无效字符".to_owned(), |s| s.into_owned())
                    }
                    Kind::Utf8 => String::from_utf8_lossy(
                        bytes.split(|&byte| byte == 0).next().unwrap_or_default(),
                    )
                    .into_owned(),
                    Kind::Utf16 => {
                        let units = bytes
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .copied()
                            .map(u16::from_le_bytes)
                            .take_while(|&unit| unit != 0)
                            .collect::<Vec<_>>();
                        String::from_utf16_lossy(&units)
                    }
                    _ => bytes
                        .iter()
                        .take(12)
                        .map(|byte| format!("{byte:02X}"))
                        .collect::<Vec<_>>()
                        .join(" "),
                };
                text.push('…');
                text
            },
        );
    }
    image
        .read(address, ty.width())
        .and_then(|bytes| ty.format(bytes, hex))
        .unwrap_or_else(|_| "—".to_owned())
}

// Keep the scroll extent within f32's pixel precision even for billions of
// matches. A selection can still span any number of these display blocks.
const BLOCK: usize = 100_000;
const HEIGHT: f32 = 23.0;

pub(super) struct State<'a> {
    pub(super) image: Option<&'a Snapshot>,
    pub(super) blocked: bool,
    pub(super) editable: bool,
    pub(super) action: &'a mut Option<Action>,
}

pub(super) fn draw(ui: &mut Ui, page: &mut Page, state: &mut State<'_>) {
    if state.blocked {
        ui.disable();
    }
    ui.horizontal(|ui| {
        let count = page.result().map_or(0, Search::len);
        theme::section(ui, &format!("找到 {} 项", theme::format_count(count)));
        if !page.selection.is_empty() {
            ui.label(
                mono(format!(
                    "已选 {}",
                    theme::format_count(page.selection.len())
                ))
                .color(ACCENT),
            );
        } else if let Some(record) = page.current() {
            let label = record.mode.map_or_else(
                || {
                    if record.duration.is_some() {
                        "选区筛选"
                    } else {
                        "会话"
                    }
                },
                mode_label,
            );
            let item =
                ui.label(muted(format!("第 {} 轮 · {label}", record.results.round())).small());
            if let Some(duration) = record.duration {
                item.on_hover_text(format!("用时 {} 毫秒", duration.as_millis()));
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_enabled_ui(!state.blocked, |ui| {
                ui.menu_button("会话", |ui| {
                    if ui.button("打开扫描工作区…").clicked() {
                        *state.action = Some(Action::File(FileTask::OpenScanWorkspace));
                        ui.close();
                    }
                    if ui
                        .add_enabled(state.image.is_some(), egui::Button::new("保存扫描工作区…"))
                        .on_hover_text("所有扫描页、命名参照、历史、条件及编辑后的当前快照")
                        .clicked()
                    {
                        *state.action = Some(Action::File(FileTask::SaveScanWorkspace));
                        ui.close();
                    }
                    ui.separator();
                    for (label, task) in [
                        ("打开扫描会话…", FileTask::OpenScanSession),
                        ("保存扫描会话…", FileTask::SaveScanSession),
                        (
                            if page.selection.is_empty() {
                                "导出所有结果 CSV…"
                            } else {
                                "导出选中项 CSV…"
                            },
                            FileTask::ExportScanResults,
                        ),
                    ] {
                        if ui
                            .add_enabled(
                                page.result().is_some()
                                    || matches!(task, FileTask::OpenScanSession),
                                egui::Button::new(label),
                            )
                            .on_hover_text(match task {
                                FileTask::SaveScanSession => {
                                    "只保存本轮候选与扫描时的快照。编辑后的当前值和命名参照请保存至工作区。"
                                }
                                FileTask::OpenScanSession => {
                                    "用一个已保存的扫描轮次替换当前扫描页集合。"
                                }
                                _ => "导出当前选区，未选择时导出全部匹配项。",
                            })
                            .clicked()
                        {
                            *state.action = Some(Action::File(task));
                            ui.close();
                        }
                    }
                });
            });
            ui.menu_button("列", |ui| {
                ui.checkbox(&mut page.show_hex, "十六进制");
                ui.separator();
                ui.checkbox(&mut page.columns.ty, "数据类型");
                ui.checkbox(&mut page.columns.current, "当前值");
                ui.checkbox(&mut page.columns.last, "最近扫描");
                ui.checkbox(&mut page.columns.previous, "上一轮");
                ui.checkbox(&mut page.columns.first, "首次");
                ui.checkbox(&mut page.columns.reference, "比较参照");
            });
        });
    });
    ui.add_enabled_ui(!state.blocked, |ui| toolbar(ui, page, state));
    let result = page.result().cloned();
    let image = state.image.or_else(|| result.as_ref().map(Search::image));
    let header = [
        "地址",
        "类型",
        "当前值",
        "最近扫描",
        if page.previous_round().is_none() && page.result().is_some_and(|s| s.round() > 1) {
            "本轮基准"
        } else {
            "上一轮"
        },
        "首次",
        "比较参照",
    ];
    let width = (ui.available_width() - 10.0).max(10.0);
    let widths = column_widths(width, page.columns, image);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), HEIGHT), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, theme::PAPER);
    cells(
        ui,
        rect,
        widths,
        header.map(|text| heading(text, 12.0).color(MUTED)),
    );
    let Some(result) = result.as_ref().filter(|search| !search.is_empty()) else {
        let text = if image.is_none() {
            "打开快照后可开始扫描"
        } else if page.result().is_none() {
            "选择右侧条件并按 F5 扫描"
        } else {
            "无匹配项，可撤销或重置扫描"
        };
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.24).max(3.0));
            ui.label(muted(text));
        });
        return;
    };
    let image = image.unwrap_or_else(|| result.image());
    if result.len() > BLOCK {
        pager(ui, page, result.len());
    }
    let focus = ui.interact(
        ui.available_rect_before_wrap(),
        ui.make_persistent_id("scan-focus"),
        Sense::focusable_noninteractive(),
    );
    if !state.blocked && focus.has_focus() {
        keyboard(ui, page, result, state.action);
    }
    let start = page.block * BLOCK;
    let count = (result.len() - start).min(BLOCK);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut scroll = ScrollArea::vertical()
            .id_salt("rows")
            .auto_shrink([false, false]);
        if let Some(first) = page.first_row.take() {
            scroll = scroll.vertical_scroll_offset(first.saturating_sub(start) as f32 * HEIGHT);
        }
        scroll.show_rows(ui, HEIGHT, count, |ui, range| {
            for local in range {
                let index = start + local;
                let Some(hit) = result.hit(index) else {
                    continue;
                };
                let (rect, response) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), HEIGHT), Sense::click());
                if !state.blocked {
                    if response.clicked() {
                        let modifiers = ui.input(|input| {
                            input
                                .events
                                .iter()
                                .rev()
                                .find_map(|event| match event {
                                    egui::Event::PointerButton {
                                        button: egui::PointerButton::Primary,
                                        pressed: false,
                                        modifiers,
                                        ..
                                    } => Some(*modifiers),
                                    _ => None,
                                })
                                .unwrap_or(input.modifiers)
                        });
                        page.select(index, modifiers.shift, modifiers.command);
                        focus.request_focus();
                        if !modifiers.is_none() {
                            page.last_click = None;
                        } else if repeated_click(ui, &mut page.last_click, index) {
                            *state.action = Some(Action::Add);
                        }
                    } else if response.secondary_clicked() && !page.selection.contains(index) {
                        page.select(index, false, false);
                        focus.request_focus();
                    }
                    response.context_menu(|ui| {
                        if ui.button("查看内存").clicked() {
                            *state.action = Some(Action::Open(hit.address));
                            ui.close();
                        }
                        row_menu(ui, page, state);
                    });
                }
                let selected = page.selection.contains(index);
                let color = if selected {
                    ACCENT
                } else if response.hovered() {
                    SOFT
                } else if index.is_multiple_of(2) {
                    PANEL
                } else {
                    Color32::from_rgb(246, 248, 251)
                };
                ui.painter().rect_filled(rect, 0.0, color);
                let current = snapshot_value(image, hit.address, hit.ty, page.show_hex);
                let last = snapshot_value(result.image(), hit.address, hit.ty, page.show_hex);
                let changed = current != last;
                let visible = |pos: usize, image: Option<&Snapshot>| {
                    image
                        .filter(|_| widths[pos] > 0.0)
                        .map_or_else(String::new, |source| {
                            snapshot_value(source, hit.address, hit.ty, page.show_hex)
                        })
                };
                let values = [
                    row_address(hit),
                    hit.ty.kind().to_string(),
                    current,
                    last,
                    visible(
                        4,
                        page.previous_round()
                            .or_else(|| Some(result.previous_image())),
                    ),
                    visible(5, Some(result.first_image())),
                    visible(6, page.reference_image()),
                ];
                let mut position = 0;
                cells(
                    ui,
                    rect,
                    widths,
                    values.map(|text| {
                        let color = if selected {
                            Color32::WHITE
                        } else if position == 2 && changed {
                            AMBER
                        } else if position < 3 {
                            INK
                        } else {
                            MUTED
                        };
                        position += 1;
                        mono(text).size(12.0).color(color)
                    }),
                );
                response.on_hover_text(format!(
                    "行 {} · {} · {} 字节\nCtrl 多选，Shift 连选，双击加入地址表",
                    index + 1,
                    hit.ty.kind(),
                    hit.ty.width()
                ));
            }
        });
    });
}

fn toolbar(ui: &mut Ui, page: &mut Page, state: &mut State<'_>) {
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(page.cursor > 0, egui::Button::new("← 撤销"))
            .on_hover_text("返回上一条扫描历史")
            .clicked()
        {
            page.auto = None;
            page.set_cursor(page.cursor - 1);
        }
        if ui
            .add_enabled(
                page.cursor + 1 < page.history.len(),
                egui::Button::new("重做 →"),
            )
            .clicked()
        {
            page.auto = None;
            page.set_cursor(page.cursor + 1);
        }
        ui.menu_button("历史", |ui| {
            let mut chosen = None;
            for (index, record) in page.history.iter().enumerate() {
                let what = record.mode.map_or(
                    if record.duration.is_some() {
                        "选区筛选"
                    } else {
                        "会话"
                    },
                    mode_label,
                );
                let label = format!(
                    "第 {} 轮  {} · {} 项",
                    record.results.round(),
                    what,
                    theme::format_count(record.results.len())
                );
                if ui.selectable_label(index == page.cursor, label).clicked() {
                    chosen = Some(index);
                    ui.close();
                }
            }
            if let Some(index) = chosen {
                page.auto = None;
                page.set_cursor(index);
            }
            if page.history.is_empty() {
                ui.label(muted("尚无扫描历史"));
            }
        });
        ui.menu_button("选区", |ui| row_menu(ui, page, state));
        let selected = !page.selection.is_empty();
        let address = page
            .selection
            .iter()
            .next()
            .and_then(|i| page.result()?.address(i));
        if ui
            .add_enabled(selected, egui::Button::new("查看内存"))
            .clicked()
            && let Some(address) = address
        {
            *state.action = Some(Action::Open(address));
        }
        if ui
            .add_enabled(selected, egui::Button::new("＋ 加入地址表"))
            .clicked()
        {
            *state.action = Some(Action::Add);
        }
    });
}

fn row_menu(ui: &mut Ui, page: &mut Page, state: &mut State<'_>) {
    let count = page.result().map_or(0, Search::len);
    if ui
        .add_enabled(count > 0, egui::Button::new("全部选中    Ctrl+A"))
        .clicked()
    {
        page.selection = ResultRows::all(count);
        page.anchor = Some(0);
        page.focus = Some(0);
        ui.close();
    }
    let selected = !page.selection.is_empty();
    if ui
        .add_enabled(selected, egui::Button::new("取消选择"))
        .clicked()
    {
        page.selection.clear();
        page.anchor = None;
        page.focus = None;
        ui.close();
    }
    ui.separator();
    let bounded = page.selection.len() <= MAX_BATCH_ROWS;
    for (label, action, enabled) in [
        ("复制地址", Action::Copy(true), bounded),
        ("复制结果    Ctrl+C", Action::Copy(false), bounded),
        ("加入地址表", Action::Add, bounded),
        ("修改值…", Action::Edit(false), state.editable && bounded),
        ("还原值…", Action::Edit(true), state.editable && bounded),
        ("仅保留选中项", Action::Filter(true), true),
        ("移除选中项    Delete", Action::Filter(false), true),
        (
            "导出所选 CSV…",
            Action::File(FileTask::ExportScanResults),
            true,
        ),
    ] {
        if ui
            .add_enabled(selected && enabled, egui::Button::new(label))
            .clicked()
        {
            *state.action = Some(action);
            ui.close();
        }
    }
    if !bounded {
        ui.label(muted("一次最多复制、添加或编辑 4096 项。"));
    }
    if !state.editable {
        ui.label(muted("修改与还原仅限离线快照。"));
    }
}

fn keyboard(ui: &mut Ui, page: &mut Page, result: &Search, action: &mut Option<Action>) {
    ui.input_mut(|input| {
        if take_shortcut(input, egui::Modifiers::COMMAND, Key::A) {
            page.selection = ResultRows::all(result.len());
            page.anchor = Some(0);
            return;
        }
        if take_shortcut(input, egui::Modifiers::COMMAND, Key::C)
            || input.events.iter().any(|e| matches!(e, egui::Event::Copy))
        {
            *action = Some(Action::Copy(false));
            return;
        }
        let current = page.focus.unwrap_or(0);
        for (key, next) in [
            (Key::ArrowUp, current.saturating_sub(1)),
            (Key::ArrowDown, current.saturating_add(1)),
            (Key::Home, 0),
            (Key::End, result.len() - 1),
            (Key::PageDown, current.saturating_add(12)),
            (Key::PageUp, current.saturating_sub(12)),
        ] {
            let extend = take_shortcut(input, egui::Modifiers::SHIFT, key);
            if extend || take_shortcut(input, egui::Modifiers::NONE, key) {
                let index = next.min(result.len() - 1);
                page.select(index, extend, false);
                page.block = index / BLOCK;
                page.first_row = Some(index.saturating_sub(3));
            }
        }
        if take_shortcut(input, egui::Modifiers::NONE, Key::Delete) && !page.selection.is_empty() {
            *action = Some(Action::Filter(false));
        }
        if take_shortcut(input, egui::Modifiers::NONE, Key::Enter)
            && let Some(address) = result.address(current)
        {
            *action = Some(Action::Open(address));
        }
    });
}

fn pager(ui: &mut Ui, page: &mut Page, count: usize) {
    let total = count.div_ceil(BLOCK);
    let old = page.block;
    ui.horizontal(|ui| {
        if ui
            .add_enabled(page.block > 0, egui::Button::new("上一段"))
            .clicked()
        {
            page.block -= 1;
        }
        let mut number = page.block + 1;
        if ui
            .add(egui::DragValue::new(&mut number).range(1..=total))
            .changed()
        {
            page.block = number - 1;
        }
        ui.label(muted(format!("/ {total}")));
        if ui
            .add_enabled(page.block + 1 < total, egui::Button::new("下一段"))
            .clicked()
        {
            page.block += 1;
        }
        ui.label(muted(format!(
            "行 {} – {}",
            page.block * BLOCK + 1,
            ((page.block + 1) * BLOCK).min(count)
        )));
    });
    if old != page.block {
        page.first_row = Some(page.block * BLOCK);
    }
}

fn column_widths(width: f32, columns: Columns, image: Option<&Snapshot>) -> [f32; 7] {
    let address = if image.is_some_and(|image| image.last() > u32::MAX as u64) {
        143.0
    } else {
        100.0
    };
    let ty = if columns.ty { 63.0 } else { 0.0 };
    let count = usize::from(columns.current)
        + usize::from(columns.last)
        + usize::from(columns.previous)
        + usize::from(columns.first)
        + usize::from(columns.reference);
    let cell = ((width - address - ty) / count.max(1) as f32).max(22.0);
    [
        address,
        ty,
        if columns.current { cell } else { 0.0 },
        if columns.last { cell } else { 0.0 },
        if columns.previous { cell } else { 0.0 },
        if columns.first { cell } else { 0.0 },
        if columns.reference { cell } else { 0.0 },
    ]
}

fn cells(ui: &mut Ui, rect: Rect, widths: [f32; 7], values: [RichText; 7]) {
    let mut x = rect.left();
    for (width, value) in widths.into_iter().zip(values).filter(|(w, _)| *w > 0.0) {
        let cell = Rect::from_min_size(
            Pos2::new(x + 5.0, rect.top()),
            Vec2::new((width - 8.0).max(3.0), rect.height()),
        );
        ui.put(cell, egui::Label::new(value).truncate().selectable(false));
        x += width;
    }
}

fn row_address(hit: SearchHit) -> String {
    if hit.ty.kind() == Kind::Bits {
        format!("{:08X}:{}", hit.address, hit.ty.bit_start())
    } else {
        format!("{:08X}", hit.address)
    }
}

pub(super) fn copy_text(page: &Page, image: &Snapshot, address_only: bool) -> Result<String> {
    let result = page.result().ok_or_else(|| invalid("没有扫描结果。"))?;
    let hits = result.selected_hits(&page.selection)?;
    let mut lines = Vec::with_capacity(hits.len());
    for hit in hits {
        let address = row_address(hit);
        let line = if address_only {
            address
        } else {
            let text = snapshot_value(image, hit.address, hit.ty, page.show_hex)
                .replace(['\r', '\n', '\t'], " ");
            format!("{address}\t{}\t{text}", hit.ty.kind())
        };
        lines.push(line);
    }
    Ok(lines.join("\n"))
}
