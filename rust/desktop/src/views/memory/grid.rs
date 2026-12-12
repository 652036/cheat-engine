use super::MemoryView;
use crate::theme;
use ce_core::Snapshot;
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense};

// Use integer row offsets rather than an enormous pixel scroll area. Even at the
// last row of a 512 MiB snapshot, single-line navigation remains exact.
pub(super) const ROW_HEIGHT: f32 = 20.0;

const ADDRESS_WIDTH: f32 = 134.0;
const ASCII_WIDTH: f32 = 8.0;
const GAP: f32 = 5.0;

struct Layout {
    rect: Rect,
    columns: usize,
    first_offset: usize,
    size: usize,
    byte_width: f32,
    ascii_left: f32,
}

impl Layout {
    fn new(rect: Rect, columns: usize, first_offset: usize, size: usize) -> Self {
        let gaps = (columns / 4) as f32 * GAP;
        let available = rect.width() - ADDRESS_WIDTH - gaps - 10.0;
        let byte_width = ((available / columns as f32) - ASCII_WIDTH).clamp(17.0, 32.0);
        let ascii_left = rect.left() + ADDRESS_WIDTH + gaps + columns as f32 * byte_width + 4.0;
        Self {
            rect,
            columns,
            first_offset,
            size,
            byte_width,
            ascii_left,
        }
    }

    fn byte_left(&self, column: usize) -> f32 {
        self.rect.left()
            + ADDRESS_WIDTH
            + self.byte_width * column as f32
            + GAP * (column / 4) as f32
    }

    fn offset_at(&self, pointer: Pos2) -> Option<usize> {
        if !self.rect.contains(pointer) || pointer.y >= self.rect.bottom() {
            return None;
        }
        let row = ((pointer.y - self.rect.top()) / ROW_HEIGHT).floor() as usize;
        let row = row.checked_sub(1)?;
        let column = if pointer.x >= self.ascii_left {
            ((pointer.x - self.ascii_left) / ASCII_WIDTH) as usize
        } else {
            (0..self.columns).find(|&column| {
                let x = self.byte_left(column);
                x <= pointer.x && pointer.x < x + self.byte_width
            })?
        };
        let offset = self.first_offset + row * self.columns + column;
        (column < self.columns && offset < self.size).then_some(offset)
    }
}

impl MemoryView {
    pub(super) fn byte_grid(
        &mut self,
        ui: &mut egui::Ui,
        image: &Snapshot,
        columns: usize,
        rows: usize,
    ) {
        let cursor = self.selected.unwrap_or(image.base());
        let offset = (cursor - image.base()) as usize;
        let row = offset / columns;
        let (old_width, old_height) = self.dimensions;
        if (columns, rows) != self.dimensions && old_width != 0 {
            let old_first = self.first_row * old_width;
            self.reveal |= (old_first..old_first + old_height * old_width).contains(&offset);
            self.first_row = old_first / columns;
        }
        self.dimensions = (columns, rows);
        let maximum = image.len().div_ceil(columns).saturating_sub(rows);
        if self.reveal {
            if row < self.first_row || row >= self.first_row + rows {
                self.first_row = row.saturating_sub(rows / 3);
            }
            self.reveal = false;
        }
        self.first_row = self.first_row.min(maximum);
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                let height = (rows + 1) as f32 * ROW_HEIGHT;
                let width = (ui.available_width() - 22.0).max(357.0);
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(width, height), Sense::click_and_drag());
                if response.hovered() && ui.is_enabled() {
                    let delta = ui.input(|input| input.raw_scroll_delta.y);
                    if delta.abs() >= 0.5 {
                        let steps =
                            (delta.abs() / ROW_HEIGHT).ceil().clamp(1.0, rows as f32) as usize;
                        self.first_row = if delta > 0.0 {
                            self.first_row.saturating_sub(steps)
                        } else {
                            (self.first_row + steps).min(maximum)
                        };
                    }
                }
                let (track, scroll) =
                    ui.allocate_exact_size(egui::vec2(13.0, height), Sense::click_and_drag());
                ui.painter().rect_filled(track, 1.0, theme::PAPER);
                let handle = (height * rows as f32 / (maximum + rows) as f32).max(18.0);
                let travel = height - handle;
                if maximum > 0
                    && (scroll.clicked() || scroll.dragged())
                    && let Some(pos) = scroll.interact_pointer_pos()
                {
                    let relative = ((pos.y - track.top() - handle / 2.0) / travel).clamp(0.0, 1.0);
                    self.first_row =
                        ((maximum as f64 * f64::from(relative)).round() as usize).min(maximum);
                }
                let position = travel * self.first_row as f32 / maximum.max(1) as f32;
                ui.painter().rect_filled(
                    Rect::from_min_size(
                        track.min + egui::vec2(1.0, position),
                        egui::vec2(11.0, handle),
                    ),
                    2.0,
                    if scroll.hovered() || scroll.dragged() {
                        theme::MUTED
                    } else {
                        theme::LINE
                    },
                );
                let layout = Layout::new(rect, columns, self.first_row * columns, image.len());
                let hovered = ui
                    .input(|i| i.pointer.hover_pos())
                    .and_then(|p| layout.offset_at(p));
                if response.drag_started_by(egui::PointerButton::Primary) {
                    self.dragging_from = ui
                        .input(|i| i.pointer.press_origin())
                        .and_then(|p| layout.offset_at(p))
                        .map(|offset| image.base() + offset as u64);
                }
                if let Some(offset) = hovered {
                    let address = image.base() + offset as u64;
                    if response.double_clicked() {
                        let ascii = response
                            .interact_pointer_pos()
                            .is_some_and(|position| position.x >= layout.ascii_left);
                        self.jump(address);
                        self.begin_edit(image, ascii);
                    } else if response.clicked() {
                        if ui.input(|i| i.modifiers.shift) {
                            self.set_range(self.anchor.unwrap_or(cursor), address);
                        } else {
                            self.jump(address);
                        }
                    } else if response.dragged_by(egui::PointerButton::Primary)
                        && let Some(from) = self.dragging_from
                    {
                        self.set_range(from, address);
                    } else if response.secondary_clicked() && !self.contains(address) {
                        self.jump(address);
                    }
                    let prior = self
                        .reference
                        .as_ref()
                        .map(|before| format!(" · 参照 {:02X}", before.bytes()[offset]))
                        .unwrap_or_default();
                    response.clone().on_hover_text_at_pointer(format!(
                        "{address:016X} · {:02X}{prior}",
                        image.bytes()[offset]
                    ));
                }
                if response.drag_stopped() {
                    self.dragging_from = None;
                }
                response.context_menu(|ui| {
                    if ui.button("编辑选区字节   F2").clicked() {
                        self.begin_edit(image, false);
                        ui.close();
                    }
                    if ui.button("按文本编辑选区").clicked() {
                        self.begin_edit(image, true);
                        ui.close();
                    }
                    ui.separator();
                    for (label, kind) in [
                        ("复制字节", ce_core::Kind::Bytes),
                        ("复制 UTF-8", ce_core::Kind::Utf8),
                        ("复制 UTF-16 LE", ce_core::Kind::Utf16),
                    ] {
                        if ui.button(label).clicked() {
                            self.copy(ui.ctx(), image, kind);
                            ui.close();
                        }
                    }
                    let start = self.start_or(image.base());
                    if ui.button("复制起始地址").clicked() {
                        ui.ctx().copy_text(format!("{start:X}"));
                        ui.close();
                    }
                    if ui.button("切换书签").clicked() {
                        self.toggle_bookmark(start);
                        ui.close();
                    }
                    if ui.button("相对此处显示偏移").clicked() {
                        self.relative_to = Some(start);
                        ui.close();
                    }
                });
                self.paint_cells(ui, image, &layout, rows, hovered);
            });
        });
    }

    fn contains(&self, address: u64) -> bool {
        self.selection()
            .is_some_and(|(base, len)| address >= base && address - base < len as u64)
    }

    fn paint_cells(
        &self,
        ui: &egui::Ui,
        image: &Snapshot,
        layout: &Layout,
        rows: usize,
        hovered: Option<usize>,
    ) {
        let painter = ui.painter_at(layout.rect);
        let text = |x, y, alignment, value: &str, color| {
            painter.text(
                egui::pos2(x, y),
                alignment,
                value,
                FontId::monospace(12.5),
                color,
            );
        };
        let top = layout.rect.top();
        let left = layout.rect.left();
        let base = image.base();
        let line = |row: usize| {
            Rect::from_min_size(
                egui::pos2(left, top + row as f32 * ROW_HEIGHT),
                egui::vec2(layout.rect.width(), ROW_HEIGHT),
            )
        };
        let header = line(0);
        painter.rect_filled(header, 0.0, theme::SOFT);
        text(
            left + 3.0,
            header.center().y,
            Align2::LEFT_CENTER,
            if self.relative_to.is_some() {
                "相对偏移"
            } else {
                "地址"
            },
            theme::MUTED,
        );
        text(
            layout.ascii_left,
            header.center().y,
            Align2::LEFT_CENTER,
            "ASCII",
            theme::MUTED,
        );
        for column in 0..layout.columns {
            text(
                layout.byte_left(column) + layout.byte_width / 2.0,
                header.center().y,
                Align2::CENTER_CENTER,
                &format!("{column:02X}"),
                theme::MUTED,
            );
        }
        for row in 0..rows {
            let start = layout.first_offset + row * layout.columns;
            if start >= image.len() {
                break;
            }
            let rect = line(row + 1);
            if !row.is_multiple_of(2) {
                painter.rect_filled(rect, 0.0, theme::PAPER);
            }
            let row_address = base + start as u64;
            let addr = if let Some(stamp) = self.relative_to {
                let suffix = row_address.abs_diff(stamp);
                let prefix = if stamp > row_address { "-" } else { "+" };
                format!("{prefix}{suffix:X}")
            } else {
                format!("{row_address:016X}")
            };
            text(
                left + 2.0,
                rect.center().y,
                Align2::LEFT_CENTER,
                &addr,
                theme::MUTED,
            );
            for column in 0..layout.columns {
                let offset = start + column;
                let Some(&byte) = image.bytes().get(offset) else {
                    break;
                };
                let address = base + offset as u64;
                let selected = self.contains(address);
                let changed = self
                    .reference
                    .as_ref()
                    .is_some_and(|before| before.bytes()[offset] != byte);
                let hex = Rect::from_min_size(
                    egui::pos2(layout.byte_left(column), rect.top()),
                    egui::vec2(layout.byte_width, ROW_HEIGHT),
                );
                let ascii = Rect::from_min_size(
                    egui::pos2(layout.ascii_left + ASCII_WIDTH * column as f32, rect.top()),
                    egui::vec2(ASCII_WIDTH, ROW_HEIGHT),
                );
                let highlight = if selected {
                    Some(theme::ACCENT)
                } else if Some(offset) == hovered {
                    Some(theme::SOFT)
                } else if changed {
                    Some(Color32::from_rgb(255, 234, 195))
                } else {
                    None
                };
                if let Some(color) = highlight {
                    painter.rect_filled(hex, 0.0, color);
                    painter.rect_filled(ascii, 0.0, color);
                }
                let fg = if selected {
                    Color32::WHITE
                } else if changed {
                    theme::AMBER
                } else {
                    theme::INK
                };
                if self.bookmarks.contains(&address) {
                    painter.line_segment(
                        [hex.left_bottom(), hex.right_bottom()],
                        egui::Stroke::new(3.0_f32, Color32::from_rgb(26, 158, 137)),
                    );
                }
                text(
                    hex.center().x,
                    rect.center().y,
                    Align2::CENTER_CENTER,
                    &format!("{byte:02X}"),
                    fg,
                );
                let display = if byte.is_ascii_graphic() || byte == b' ' {
                    byte as char
                } else {
                    '.'
                };
                text(
                    ascii.center().x,
                    rect.center().y,
                    Align2::CENTER_CENTER,
                    &display.to_string(),
                    fg,
                );
            }
        }
    }
}
