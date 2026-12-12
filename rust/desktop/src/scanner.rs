use crate::{
    FileTask, Studio, Tab, egui, invalid,
    theme::{self, ACCENT, AMBER, INK, MUTED, PANEL, SOFT, heading, mono, muted, quiet},
};
use ce_core::{
    Error, FloatMode, Kind, MAX_BATCH_ROWS, Mode, Progress, Query, Result, ResultRows, RowEdit,
    Search, SearchFamily, SearchHit, SearchOptions, Snapshot, ValueType,
};
use egui::{
    Align, Color32, ComboBox, Key, Layout, Pos2, Rect, RichText, ScrollArea, Sense, Stroke,
    TextEdit, Ui, Vec2,
};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::mpsc::{Receiver, TryRecvError, channel},
    thread,
    time::{Duration, Instant},
};

mod controls;
mod dialogs;
mod jobs;
mod labels;
mod model;
mod sources;
mod workspace;
pub(crate) use ce_core::ScanWorkspace;
mod results;
use labels::*;
pub(crate) use model::Scanner;
use model::*;
use results::snapshot_value;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
enum Action {
    Start,
    New,
    Close,
    Rename,
    Reset,
    Switch(usize),
    File(FileTask),
    SaveReference,
    RemoveReference,
    Add,
    Open(u64),
    Copy(bool),
    Filter(bool),
    Edit(bool),
}

impl Studio {
    pub(crate) fn has_scan_modal(&self) -> bool {
        self.scanner.modal.is_some()
    }
    pub(crate) fn has_unsaved_scans(&self) -> bool {
        self.scanner.running()
            || self.scanner.workspace_changed()
            || self.scanner.pages.iter().any(Page::has_unsaved)
    }
    fn scans_available(&self) -> bool {
        self.file_job.is_none() && !self.scanner.running() && !self.has_scan_modal()
    }
    pub(crate) fn install_imported_scan(
        &mut self,
        search: Search,
        sources: Vec<PathBuf>,
    ) -> Result<()> {
        if self.live.is_some() || self.scanner.running() || self.has_scan_modal() {
            return Err(invalid("请先停止扫描并打开离线快照。"));
        }
        let current = self
            .snapshot()
            .ok_or_else(|| invalid("请先打开离线快照。"))?;
        if !current.same_layout(search.image())
            || (!std::ptr::eq(current.bytes(), search.image().bytes())
                && current.bytes() != search.image().bytes())
        {
            return Err(invalid("导入时的快照已变更，请在当前快照上重新核验。"));
        }
        self.scanner.import_numeric(search)?;
        self.scanner.page_mut().imported_paths = sources;
        self.tab = Tab::Scan;
        Ok(())
    }
    pub(crate) fn new_scan_tab(&mut self) {
        if !self.scans_available() {
            return;
        }
        self.tab = Tab::Scan;
        if let Err(error) = self.scanner.new_tab() {
            self.error(error);
        }
    }
    pub(crate) fn reset_scan_tab(&mut self) {
        if !self.scans_available() {
            return;
        }
        self.tab = Tab::Scan;
        self.scanner.page_mut().auto = None;
        if self.scanner.page().has_unsaved() && self.scanner.result().is_some() {
            self.scanner.modal = Some(dialogs::Dialog::Reset);
        } else {
            self.scanner.page_mut().reset();
        }
    }
    pub(crate) fn close_scan_tab(&mut self) {
        if !self.scans_available() {
            return;
        }
        self.tab = Tab::Scan;
        self.scanner.page_mut().auto = None;
        if self.scanner.page().has_unsaved() {
            self.scanner.modal = Some(dialogs::Dialog::Close);
        } else {
            self.scanner.close_tab();
        }
    }

    pub(super) fn scan_shortcuts(&mut self, ctx: &egui::Context) {
        if self.tab != Tab::Scan || self.has_scan_modal() {
            return;
        }
        let action = ctx.input_mut(|input| {
            if take_shortcut(input, egui::Modifiers::NONE, Key::Escape) {
                self.scanner.page_mut().auto = None;
                if let Some(job) = &self.scanner.job {
                    job.progress.cancel();
                }
            }
            if take_shortcut(input, egui::Modifiers::NONE, Key::F5) {
                return Some(Action::Start);
            }
            if take_shortcut(input, egui::Modifiers::COMMAND, Key::N) {
                return Some(Action::New);
            }
            if take_shortcut(input, egui::Modifiers::COMMAND, Key::W) {
                return Some(Action::Close);
            }
            None
        });
        if let Some(action) = action {
            self.scan_action(ctx, action);
        }
    }

    fn scan_action(&mut self, ctx: &egui::Context, action: Action) {
        if !self.scans_available() {
            return;
        }
        match action {
            Action::Start => self.start_scan(),
            Action::New => self.new_scan_tab(),
            Action::Close => self.close_scan_tab(),
            Action::Reset => self.reset_scan_tab(),
            Action::Rename => {
                self.scanner.modal =
                    Some(dialogs::Dialog::rename(self.scanner.page().name.clone()));
            }
            Action::Switch(index) => self.scanner.switch_tab(index),
            Action::File(task) => {
                self.scanner.page_mut().auto = None;
                self.open_file_dialog(task);
            }
            Action::SaveReference => {
                if let Some(image) = self.snapshot().cloned() {
                    self.scanner.page_mut().auto = None;
                    let name = (1..)
                        .map(|id| format!("参照 {id}"))
                        .find(|name| {
                            !self
                                .scanner
                                .page()
                                .saved
                                .iter()
                                .any(|item| item.name == *name)
                        })
                        .expect("finite reference list");
                    self.scanner.modal = Some(dialogs::Dialog::reference(name, image, None));
                }
            }
            Action::RemoveReference => {
                if matches!(self.scanner.page().draft.reference, Reference::Saved(_)) {
                    self.scanner.page_mut().auto = None;
                    self.scanner.modal = Some(dialogs::Dialog::RemoveReference);
                }
            }
            Action::Open(address) => self.open_memory_at(address),
            Action::Add => {
                let page = self.scanner.page();
                let Some(search) = page.result() else {
                    return;
                };
                let hex = page.show_hex;
                let result = search
                    .watch_hits(&page.selection)
                    .and_then(|hits| self.add_scan_hits(&hits, hex));
                match result {
                    Ok(count) => self.notice(format!("已将 {count} 项加入地址表。")),
                    Err(error) => self.error(error),
                }
            }
            Action::Filter(keep) => {
                if let Err(error) = self.scanner.filter(keep) {
                    self.error(error);
                }
            }
            Action::Copy(address_only) => {
                if let Some(image) = self.snapshot() {
                    match results::copy_text(self.scanner.page(), image, address_only) {
                        Ok(text) => {
                            ctx.copy_text(text);
                            self.notice("已复制所选结果。");
                        }
                        Err(error) => self.error(error),
                    }
                }
            }
            Action::Edit(restore) => {
                if self.live.is_some() || !self.can_apply_patches() {
                    self.error("仅支持编辑离线快照。");
                    return;
                }
                self.scanner.page_mut().auto = None;
                self.scanner.modal = Some(dialogs::Dialog::edit(self.scanner.page(), restore));
            }
        }
    }

    pub(super) fn scanner_view(&mut self, ui: &mut Ui) {
        let blocked = self.file_job.is_some() || self.scanner.running() || self.has_scan_modal();
        let editable = self.live.is_none() && self.can_apply_patches();
        let mut action = None;
        draw_tabs(ui, &mut self.scanner, blocked, &mut action);
        let frame = ui.available_rect_before_wrap();
        let width = (frame.width() - 6.0).max(1.0);
        let min = 280.0f32.min(width * 0.44);
        let max = (width - 410.0).max(min).min(width * 0.60);
        let desired = self.settings.scan_width.clamp(min, max);
        let split = frame.right() - desired - 6.0;
        let grip = Rect::from_min_size(
            Pos2::new(split, frame.top()),
            Vec2::new(6.0, frame.height()),
        );
        let response = ui
            .interact(grip, ui.id().with("scan-split"), Sense::drag())
            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        if response.dragged()
            && let Some(pos) = response.interact_pointer_pos()
        {
            self.settings.scan_width = (frame.right() - pos.x - 3.0).clamp(min, max);
        }
        if response.hovered() || response.dragged() {
            ui.painter().vline(
                grip.center().x,
                grip.y_range(),
                Stroke::new(2.0_f32, ACCENT),
            );
        }
        let mut left = frame;
        left.max.x = grip.left();
        let mut right = frame;
        right.min.x = grip.right();
        let page_id = self.scanner.page().id;
        let current = self.editor.as_ref().map(ce_core::Editor::image);
        ui.push_id(("snapshot-tab", page_id), |ui| {
            panel(ui, left, |ui| {
                let mut state = results::State {
                    image: current,
                    blocked,
                    editable,
                    action: &mut action,
                };
                results::draw(ui, self.scanner.page_mut(), &mut state);
            });
            panel(ui, right, |ui| {
                let progress = self.scanner.job.as_ref().map(|job| job.progress.clone());
                controls::draw(
                    ui,
                    self.scanner.page_mut(),
                    controls::State {
                        image: current,
                        progress,
                        live: self.live.is_some(),
                        blocked,
                        action: &mut action,
                    },
                );
            });
        });
        ui.advance_cursor_after_rect(frame);
        if let Some(action) = action {
            self.scan_action(ui.ctx(), action);
        }
        self.scan_dialog(ui.ctx());
    }
}

fn panel(ui: &mut Ui, rect: Rect, body: impl FnOnce(&mut Ui)) {
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
        |ui| {
            ui.set_clip_rect(ui.clip_rect().intersect(rect));
            theme::card().show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                body(ui);
            });
        },
    );
}

fn draw_tabs(ui: &mut Ui, scanner: &mut Scanner, blocked: bool, action: &mut Option<Action>) {
    ui.add_enabled_ui(!blocked, |ui| {
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 160.0).max(120.0);
            ui.allocate_ui_with_layout(
                Vec2::new(width, 25.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ScrollArea::horizontal()
                        .id_salt("scan-tabs")
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            for (index, page) in scanner.pages.iter().enumerate() {
                                let label = format!(
                                    "{}{}",
                                    theme::preview(&page.name, 20),
                                    if page.has_unsaved() { " *" } else { "" }
                                );
                                let response = ui
                                    .selectable_label(scanner.active == index, label)
                                    .on_hover_text(&page.name);
                                if response.clicked() {
                                    *action = Some(
                                        if repeated_click(ui, &mut scanner.tab_click, page.id)
                                            && scanner.active == index
                                        {
                                            Action::Rename
                                        } else {
                                            Action::Switch(index)
                                        },
                                    );
                                }
                                if scanner.active == index
                                    && ui.memory(|m| {
                                        m.data.get_temp::<usize>(ui.id().with("active"))
                                    }) != Some(page.id)
                                {
                                    response.scroll_to_me(None);
                                    ui.memory_mut(|m| {
                                        m.data.insert_temp(ui.id().with("active"), page.id)
                                    });
                                }
                            }
                        });
                },
            );
            if quiet(ui, "＋")
                .on_hover_text("新建扫描页  Ctrl+N")
                .clicked()
            {
                *action = Some(Action::New);
            }
            if quiet(ui, "重命名").clicked() {
                *action = Some(Action::Rename);
            }
            if quiet(ui, "关闭")
                .on_hover_text("关闭当前页  Ctrl+W")
                .clicked()
            {
                *action = Some(Action::Close);
            }
        });
    });
}

/// InputState::modifiers describes the end of a frame and may already be empty.
/// Compare the actual key event, including any extra Alt or Shift modifier.
fn take_shortcut(input: &mut egui::InputState, expected: egui::Modifiers, key: Key) -> bool {
    let allow_repeat = matches!(
        key,
        Key::ArrowUp | Key::ArrowDown | Key::PageDown | Key::PageUp
    );
    if let Some(index) = input.events.iter().position(|event| {
        matches!(event,
        egui::Event::Key{key:actual,modifiers,pressed:true,repeat,..}
        if *actual==key&&modifiers.matches_exact(expected)&&(!*repeat||allow_repeat))
    }) {
        input.events.remove(index);
        true
    } else {
        false
    }
}

/// egui's pointer click count uses global timings. Two fast clicks on
/// unrelated widgets must never add a row or rename a different tab.
pub(crate) fn repeated_click(ui: &Ui, previous: &mut Option<(usize, f64)>, key: usize) -> bool {
    let now = ui.input(|i| i.time);
    let threshold = ui.ctx().options(|o| o.input_options.max_double_click_delay);
    if previous
        .is_some_and(|(last, time)| last == key && now - time >= 0.0 && now - time < threshold)
    {
        *previous = None;
        true
    } else {
        *previous = Some((key, now));
        false
    }
}
