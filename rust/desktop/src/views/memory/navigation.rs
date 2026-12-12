use super::MemoryView;
use crate::{FileTask, Studio, theme};
use ce_core::{Kind, Snapshot, parse_address};
use eframe::egui::{self, Key, Modifiers};

pub(super) fn consume(ctx: &egui::Context, expected: Modifiers, wanted: Key) -> bool {
    ctx.input_mut(|input| {
        let Some(index) = input.events.iter().position(|event| {
            matches!(event,egui::Event::Key{
            key,modifiers,pressed:true,..
        } if *key==wanted && modifiers.matches_exact(expected))
        }) else {
            return false;
        };
        input.events.remove(index);
        true
    })
}

pub(super) fn submitted(ui: &egui::Ui, response: &egui::Response) -> bool {
    ui.is_enabled()
        && response.enabled()
        && response.lost_focus()
        && !egui::Popup::is_any_open(ui.ctx())
        && ui.input(|input| {
            input.key_pressed(Key::Enter) && input.modifiers.matches_exact(Modifiers::NONE)
        })
}

pub(super) fn focus_shortcut(ui: &egui::Ui, key: Key, response: &egui::Response, text: &str) {
    if ui.is_enabled()
        && !egui::Popup::is_any_open(ui.ctx())
        && (!ui.ctx().wants_keyboard_input() || response.has_focus())
        && consume(ui.ctx(), Modifiers::COMMAND, key)
    {
        focus_text(ui, response, text);
    }
}

pub(super) fn focus_text(ui: &egui::Ui, response: &egui::Response, text: &str) {
    response.request_focus();
    response.scroll_to_me(None);
    if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), response.id) {
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(text.chars().count()),
            )));
        state.store(ui.ctx(), response.id);
    }
}

impl MemoryView {
    fn history(&mut self, backwards: bool) {
        let Some(cursor) = self.selected else { return };
        if backwards {
            if let Some(address) = self.back.pop_back() {
                self.forward.push(cursor);
                self.select(address);
            }
        } else if let Some(address) = self.forward.pop() {
            self.back.push_back(cursor);
            self.select(address);
        }
    }

    pub(super) fn keyboard(
        &mut self,
        ui: &mut egui::Ui,
        image: &Snapshot,
        columns: usize,
        rows: usize,
    ) {
        if !ui.is_enabled() || ui.ctx().wants_keyboard_input() || egui::Popup::is_any_open(ui.ctx())
        {
            return;
        }
        let cursor = self.selected.unwrap_or(image.base());
        let offset = (cursor - image.base()) as usize;
        let anchor = self.anchor.unwrap_or(cursor);
        let key = |modifiers, key| consume(ui.ctx(), modifiers, key);
        if key(Modifiers::NONE, Key::F2) {
            self.begin_edit(image, false);
        } else if key(Modifiers::ALT, Key::ArrowLeft) {
            self.history(true);
        } else if key(Modifiers::ALT, Key::ArrowRight) {
            self.history(false);
        } else if key(Modifiers::COMMAND, Key::B) {
            self.toggle_bookmark(cursor);
        } else if key(Modifiers::COMMAND, Key::A) {
            self.set_range(image.base(), image.last());
        } else if key(Modifiers::COMMAND, Key::C)
            || ui.input(|i| i.events.contains(&egui::Event::Copy))
        {
            self.copy(ui.ctx(), image, Kind::Bytes);
        } else {
            let mut extend = false;
            let mut movement = |modifiers: Modifiers, arrow: Key| {
                if key(modifiers | Modifiers::SHIFT, arrow) {
                    extend = true;
                    true
                } else {
                    key(modifiers, arrow)
                }
            };
            let delta = if movement(Modifiers::NONE, Key::ArrowLeft) {
                Some(offset.saturating_sub(1))
            } else if movement(Modifiers::NONE, Key::ArrowRight) {
                Some(offset + 1)
            } else if movement(Modifiers::NONE, Key::ArrowUp) {
                Some(offset.saturating_sub(columns))
            } else if movement(Modifiers::NONE, Key::ArrowDown) {
                Some(offset + columns)
            } else if movement(Modifiers::NONE, Key::PageUp) {
                Some(offset.saturating_sub(columns * rows))
            } else if movement(Modifiers::NONE, Key::PageDown) {
                Some(offset + columns * rows)
            } else if movement(Modifiers::COMMAND, Key::Home) {
                Some(0)
            } else if movement(Modifiers::COMMAND, Key::End) {
                Some(image.len() - 1)
            } else if movement(Modifiers::NONE, Key::Home) {
                Some(offset / columns * columns)
            } else if movement(Modifiers::NONE, Key::End) {
                Some(offset / columns * columns + columns - 1)
            } else {
                None
            };
            if let Some(new) = delta {
                let address = image.base() + new.min(image.len() - 1) as u64;
                if extend {
                    self.set_range(anchor, address);
                } else {
                    self.select(address);
                }
            }
        }
    }

    pub(super) fn navigation(&mut self, ui: &mut egui::Ui, studio: &mut Studio, image: &Snapshot) {
        let cursor = self.selected.unwrap_or(image.base());
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(!self.back.is_empty(), egui::Button::new("←"))
                    .on_hover_text("后退  Alt+←")
                    .clicked()
                {
                    self.history(true);
                }
                if ui
                    .add_enabled(!self.forward.is_empty(), egui::Button::new("→"))
                    .on_hover_text("前进  Alt+→")
                    .clicked()
                {
                    self.history(false);
                }
                ui.label("地址");
                let address = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.address_input)
                            .desired_width(174.0)
                            .font(egui::TextStyle::Monospace)
                            .char_limit(4096)
                            .hint_text("地址或模块+偏移"),
                    )
                    .on_hover_text("地址或地址表中的表达式，+10、-10 是相对当前光标的偏移");
                focus_shortcut(ui, Key::G, &address, &self.address_input);
                if theme::primary(ui, "跳转").clicked() || submitted(ui, &address) {
                    let input = self.address_input.trim();
                    let resolved = if let Some(delta) = input.strip_prefix('+') {
                        parse_address(delta)
                            .ok()
                            .and_then(|n| cursor.checked_add(n))
                            .ok_or_else(|| ce_core::Error::Invalid("相对地址无效".into()))
                    } else if let Some(delta) = input.strip_prefix('-') {
                        parse_address(delta)
                            .ok()
                            .and_then(|n| cursor.checked_sub(n))
                            .ok_or_else(|| ce_core::Error::Invalid("相对地址无效".into()))
                    } else {
                        let (width, modules) = studio.script_table_settings();
                        studio
                            .table
                            .resolve_expression(input, image, width, &modules)
                    };
                    match resolved.and_then(|address| image.offset(address).map(|_| address)) {
                        Ok(address) => self.jump(address),
                        Err(error) => self.message = format!("无法跳转：{error}"),
                    }
                }
                ui.separator();
                let marked = self.bookmarks.contains(&cursor);
                if theme::quiet(
                    ui,
                    if marked {
                        "取消标记"
                    } else {
                        "添加书签"
                    },
                )
                .on_hover_text("Ctrl+B")
                .clicked()
                {
                    self.toggle_bookmark(cursor);
                }
                ui.menu_button(format!("书签 ({})", self.bookmarks.len()), |ui| {
                    let mut selected = None;
                    egui::ScrollArea::vertical()
                        .max_height(244.0)
                        .show(ui, |ui| {
                            for &address in &self.bookmarks {
                                if ui.button(theme::mono(format!("{address:016X}"))).clicked() {
                                    selected = Some(address);
                                    ui.close();
                                }
                            }
                        });
                    if let Some(selected) = selected {
                        self.jump(selected);
                    }
                    ui.separator();
                    if ui.button("清空当前书签").clicked() {
                        self.bookmarks.clear();
                        ui.close();
                    }
                });
                let mut relative = self.relative_to.is_some();
                if ui.checkbox(&mut relative, "相对偏移").changed() {
                    self.relative_to = relative.then_some(cursor);
                }
                ui.separator();
                ui.menu_button("比较快照", |ui| {
                    if ui.button("固定当前字节作为参照").clicked() {
                        self.set_reference(Some(image.clone()));
                        ui.close();
                    }
                    if let Some(snapshot) = studio
                        .scanner
                        .result()
                        .map(|scan| scan.image())
                        .filter(|snapshot| snapshot.same_layout(image))
                        && ui.button("使用最近扫描时的字节").clicked()
                    {
                        self.set_reference(Some(snapshot.clone()));
                        ui.close();
                    }
                    if let Some(snapshot) = studio
                        .scanner
                        .reference_image()
                        .filter(|snapshot| snapshot.same_layout(image))
                        && ui.button("使用扫描器选定的参照").clicked()
                    {
                        self.set_reference(Some(snapshot.clone()));
                        ui.close();
                    }
                    if ui
                        .add_enabled(!self.io.running(), egui::Button::new("载入同长度快照…"))
                        .clicked()
                    {
                        studio.open_file_dialog(FileTask::CompareSnapshot);
                        ui.close();
                    }
                    if self.reference.is_some() && ui.button("清除参照").clicked() {
                        self.set_reference(None);
                        ui.close();
                    }
                });
                if self.reference.is_some() {
                    ui.label(egui::RichText::new("差异着色").color(theme::AMBER));
                }
            });
            self.find_bar(ui, image);
        });
    }
}
