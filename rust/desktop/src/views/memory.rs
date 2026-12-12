//! Bounded, page-independent cursor and selection state for the byte inspector.

mod editor;
mod find;
mod grid;
mod inspector;
mod io;
mod navigation;

use crate::{FileTask, Studio, theme};
use ce_core::{Kind, LegacyEncoding, Snapshot, ValueType};
use eframe::egui;
use std::collections::{BTreeSet, VecDeque};

use super::{TypeInput, analysis::jobs::Job};
use find::Finder;

fn text_kinds() -> impl Iterator<Item = (Kind, &'static str)> {
    [(Kind::Utf8, "UTF-8"), (Kind::Utf16, "UTF-16 LE")]
        .into_iter()
        .chain(
            LegacyEncoding::ALL
                .into_iter()
                .map(|encoding| (Kind::CodePage(encoding), encoding.label())),
        )
}

const MAX_PATCH_BYTES: usize = 4096;
const MAX_HISTORY: usize = 128;

#[derive(Default)]
pub(super) struct MemoryView {
    selected: Option<u64>,
    anchor: Option<u64>,
    relative_to: Option<u64>,
    bookmarks: BTreeSet<u64>,
    back: VecDeque<u64>,
    forward: Vec<u64>,
    first_row: usize,
    dimensions: (usize, usize),
    reveal: bool,
    dragging_from: Option<u64>,
    reference: Option<Snapshot>,
    reference_path: Option<std::path::PathBuf>,
    pub(super) io: Job<io::MemoryEvent>,
    pending_save: Option<(std::path::PathBuf, io::SaveRange)>,
    finder: Finder,
    address_input: String,
    span_input: String,
    raw_input: String,
    edit_focus: Option<editor::EditFocus>,
    value_input: String,
    ty: TypeInput,
    hex: bool,
    big_endian_preview: bool,
    text_preview: Option<Kind>,
    message: String,
}

impl Studio {
    pub(crate) fn memory_view(&mut self, ui: &mut egui::Ui) {
        if self.modal_open() {
            ui.disable();
        }
        let Some(image) = self.snapshot().cloned() else {
            theme::card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    theme::section(ui, "内存查看");
                    ui.label(theme::muted("请打开一个数据源。"));
                    for (task, text) in [
                        (FileTask::OpenSnapshot, "打开快照…"),
                        (FileTask::OpenDump, "打开转储…"),
                    ] {
                        if theme::quiet(ui, text).clicked() {
                            self.open_file_dialog(task);
                        }
                    }
                });
            });
            return;
        };
        let mut state = std::mem::take(&mut self.views.memory);
        if state
            .selected
            .is_none_or(|address| image.offset(address).is_err())
        {
            state.select(image.base());
        }
        if let Some(address) = self.jump_address.take() {
            if image.offset(address).is_ok() {
                state.jump(address);
            } else {
                state.message = "要跳转的地址不在当前快照范围内。".into();
            }
        }
        state.poll_find(ui.ctx(), &image);
        let width = ui.available_width();
        let side_width = (width * 0.30).clamp(326.0, 380.0);
        let split = width >= 745.0;
        let grid_width = if split {
            width - side_width - ui.spacing().item_spacing.x
        } else {
            width
        };
        let columns = if grid_width >= 690.0 { 16 } else { 8 };
        state.navigation(ui, self, &image);
        let height = ui.available_height().max(200.0);
        let rows = ((height - 107.0) / grid::ROW_HEIGHT)
            .floor()
            .clamp(4.0, 256.0) as usize;
        state.keyboard(ui, &image, columns, rows);

        let mut patch = None;
        let mut show_editor = |state: &mut MemoryView, ui: &mut egui::Ui, studio: &Studio| {
            let can_edit = studio.can_apply_patches();
            patch = state.edit_panel(ui, &image, can_edit, |address, len| {
                studio
                    .live
                    .as_ref()
                    .map_or(can_edit, |_| studio.can_write_range(address, len))
            });
            state.inspect(ui, &image);
        };
        if split {
            ui.horizontal_top(|ui| {
                let layout = egui::Layout::top_down(egui::Align::Min);
                ui.allocate_ui_with_layout(egui::vec2(grid_width, height), layout, |ui| {
                    state.byte_grid(ui, &image, columns, rows);
                    state.selection_tools(ui, self, &image);
                });
                ui.allocate_ui_with_layout(egui::vec2(side_width, height), layout, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("memory_sidebar")
                        .auto_shrink([false, false])
                        .max_height(height)
                        .show(ui, |ui| show_editor(&mut state, ui, self));
                });
            });
        } else {
            egui::ScrollArea::vertical()
                .id_salt("memory_single_column")
                .show(ui, |ui| {
                    state.byte_grid(ui, &image, columns, rows);
                    state.selection_tools(ui, self, &image);
                    show_editor(&mut state, ui, self);
                });
        }
        self.views.memory = state;
        if let Some(patch) = patch {
            match self.apply_patches(vec![patch]) {
                Ok(true) => {
                    self.views.memory.raw_input.clear();
                    self.views.memory.value_input.clear();
                    if self.live.is_none() {
                        self.notice("快照字节已修改");
                    }
                }
                Ok(false) => self.notice("字节内容与当前快照一致"),
                Err(error) => self.views.memory.message = format!("写入失败：{error}"),
            }
        }
    }
}

impl MemoryView {
    /// Retain only address-space navigation and display preferences when the
    /// shell explicitly identifies a new sample of the same logical source.
    pub(super) fn same_layout_changed(&mut self) {
        self.dragging_from = None;
        self.edit_focus = None;
        self.reference = None;
        self.reference_path = None;
        self.io = Job::default();
        self.pending_save = None;
        self.finder = Finder::default();
        self.raw_input.clear();
        self.value_input.clear();
        self.message.clear();
        if let Some((_, length)) = self.selection() {
            self.address_input = format!("{:016X}", self.selected.unwrap_or_default());
            self.span_input = length.to_string();
        } else {
            self.address_input.clear();
            self.span_input.clear();
        }
    }

    pub(super) fn selection(&self) -> Option<(u64, usize)> {
        let cursor = self.selected?;
        let anchor = self.anchor.unwrap_or(cursor);
        Some((anchor.min(cursor), anchor.abs_diff(cursor) as usize + 1))
    }

    fn start_or(&self, fallback: u64) -> u64 {
        self.selection().map_or(fallback, |(address, _)| address)
    }

    fn select(&mut self, address: u64) {
        self.set_range(address, address);
    }

    fn set_range(&mut self, anchor: u64, address: u64) {
        if self.selected != Some(address) || self.anchor != Some(anchor) {
            self.raw_input.clear();
            self.value_input.clear();
            self.finder.cancel();
        }
        self.selected = Some(address);
        self.anchor = Some(anchor);
        self.address_input = format!("{address:016X}");
        self.span_input = (anchor.abs_diff(address) + 1).to_string();
        self.message.clear();
        self.reveal = true;
    }

    fn jump(&mut self, address: u64) {
        if let Some(previous) = self.selected
            && previous != address
        {
            if self.back.len() == MAX_HISTORY {
                self.back.pop_front();
            }
            self.back.push_back(previous);
            self.forward.clear();
        }
        self.select(address);
    }

    fn toggle_bookmark(&mut self, address: u64) {
        if !self.bookmarks.remove(&address) {
            if self.bookmarks.len() == MAX_HISTORY {
                self.message = "此数据源已记录 128 个书签。".into();
            } else {
                self.bookmarks.insert(address);
            }
        }
    }

    fn selection_tools(&mut self, ui: &mut egui::Ui, studio: &mut Studio, image: &Snapshot) {
        let Some((address, length)) = self.selection() else {
            return;
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(theme::mono(format!("{address:016X}")));
            ui.label("长度");
            let len = ui.add(
                egui::TextEdit::singleline(&mut self.span_input)
                    .char_limit(10)
                    .desired_width(66.0),
            );
            if theme::quiet(ui, "选取").clicked() || navigation::submitted(ui, &len) {
                match self.span_input.trim().parse::<usize>() {
                    Ok(n) if n != 0 && image.read(address, n).is_ok() => {
                        self.set_range(address, address + (n - 1) as u64)
                    }
                    _ => self.message = "选区长度超出快照，请输入有效的十进制字节数。".into(),
                }
            }
            ui.menu_button("复制", |ui| {
                for (kind, label) in
                    std::iter::once((Kind::Bytes, "十六进制字节")).chain(text_kinds())
                {
                    if ui.button(label).clicked() {
                        self.copy(ui.ctx(), image, kind);
                        ui.close();
                    }
                }
                if ui.button("起始地址").clicked() {
                    ui.ctx().copy_text(format!("{address:X}"));
                    ui.close();
                }
            });
            if ui
                .add_enabled(!self.io.running(), egui::Button::new("另存选区…"))
                .clicked()
            {
                self.pending_save = None;
                studio.open_file_dialog(FileTask::SaveSelection);
            }
        });
        ui.horizontal_wrapped(|ui| {
            if theme::quiet(ui, "加入地址表").clicked() {
                let ty = match self.ty.value_type() {
                    Ok(ty) if ty.width() == length || length == 1 => Ok(ty),
                    _ => ValueType::new(Kind::Bytes, length),
                };
                match ty.and_then(|ty| {
                    image.read(address, ty.width())?;
                    Ok(ty)
                }) {
                    Ok(ty) => studio.add_inspected_value(address, ty, format!("地址 {address:X}")),
                    Err(error) => self.message = error.to_string(),
                }
            }
            if theme::quiet(ui, "查看指令").clicked() {
                studio.inspect_instructions_at(address, (length > 1).then_some(length));
            }
            if theme::quiet(ui, "从此处分析结构").clicked() {
                studio.inspect_structure_at(address);
            }
            let label = format!("已选 {length} 字节");
            ui.label(theme::muted(label));
        });
    }

    fn copy(&mut self, ctx: &egui::Context, image: &Snapshot, kind: Kind) {
        let Some((address, len)) = self.selection() else {
            return;
        };
        if len > 65_536 {
            self.message = "复制上限为 64 KiB。较大选区请使用“另存选区”。".into();
            return;
        }
        if kind == Kind::Utf16 && !len.is_multiple_of(2) {
            self.message = "UTF-16 选区必须包含完整的两字节单元。".into();
            return;
        }
        let units = if kind == Kind::Utf16 { len / 2 } else { len };
        match ValueType::new(kind, units).and_then(|ty| ty.format(image.read(address, len)?, false))
        {
            Ok(value) => {
                ctx.copy_text(value);
                self.message.clear();
            }
            Err(error) => self.message = error.to_string(),
        }
    }
}
