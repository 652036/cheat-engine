use super::{Job, MemoryView};
use ce_core::{
    ByteMatch, FindOptions, Kind, Pattern, Progress, Snapshot, find_difference, find_pattern,
};
use eframe::egui::{self, Key, Modifiers};

struct Found {
    source: Snapshot,
    hit: Option<ByteMatch>,
    difference: bool,
}

pub(super) struct Finder {
    text: String,
    case_sensitive: bool,
    kind: Kind,
    previous: Option<(bool, u64)>,
    job: Job<Found>,
    progress: Progress,
}

impl Default for Finder {
    fn default() -> Self {
        Self {
            text: String::new(),
            case_sensitive: true,
            kind: Kind::Bytes,
            previous: None,
            job: Job::default(),
            progress: Progress::default(),
        }
    }
}

impl Drop for Finder {
    fn drop(&mut self) {
        self.progress.cancel();
    }
}

impl Finder {
    pub(super) fn cancel(&mut self) {
        self.progress.cancel();
        self.previous = None;
    }
}

impl MemoryView {
    pub(super) fn set_reference(&mut self, reference: Option<Snapshot>) {
        self.finder.cancel();
        self.reference = reference;
        self.reference_path = None;
        self.message.clear();
    }

    pub(super) fn poll_find(&mut self, ctx: &egui::Context, image: &Snapshot) {
        let Some(result) = self.finder.job.poll(ctx) else {
            return;
        };
        if self.finder.progress.is_cancelled() {
            return;
        }
        match result {
            Ok(found) if !std::ptr::eq(image.bytes(), found.source.bytes()) => {
                self.message = "查找期间字节已更新，请重新查找。".into();
            }
            Ok(Found {
                hit: Some(hit),
                difference,
                ..
            }) => {
                self.jump(hit.address);
                self.set_range(hit.address + (hit.length - 1) as u64, hit.address);
                self.finder.previous = Some((difference, hit.address));
            }
            Ok(Found {
                hit: None,
                difference,
                ..
            }) => {
                self.message = if difference {
                    if self.finder.previous.is_some_and(|(diff, _)| diff) {
                        "没有其他差异。"
                    } else {
                        "与参照快照一致。"
                    }
                } else if self.finder.previous.is_some_and(|(diff, _)| !diff) {
                    "没有其他匹配内容。"
                } else {
                    "找不到匹配内容。"
                }
                .into();
            }
            Err(error) => self.message = error.to_string(),
        }
    }

    fn find(&mut self, image: &Snapshot, backwards: bool, difference: bool) -> ce_core::Result<()> {
        let reference = self.reference.clone();
        let pattern = if difference {
            None
        } else {
            Some(Pattern::parse(
                self.finder.kind,
                &self.finder.text,
                self.finder.case_sensitive,
            )?)
        };
        let (address, len) = self.selection().unwrap_or((image.base(), 1));
        let repeat = self.finder.previous == Some((difference, address));
        let start = if difference && repeat && !backwards {
            address + (len - 1) as u64
        } else {
            address
        };
        let options = FindOptions {
            start: Some(start),
            backwards,
            wrap: true,
            skip_current: repeat,
        };
        let progress = Progress::default();
        self.finder.progress = progress.clone();
        self.message.clear();
        let source = image.clone();
        self.finder.job.start("ce-find-in-snapshot", move || {
            let hit = match (pattern, reference) {
                (Some(pattern), _) => find_pattern(&source, &pattern, options, &progress)?,
                (_, Some(reference)) => find_difference(&source, &reference, options, &progress)?,
                _ => return Err(ce_core::Error::Invalid("请先选择参照快照。".into())),
            };
            Ok(Found {
                source,
                hit,
                difference,
            })
        })
    }

    pub(super) fn find_bar(&mut self, ui: &mut egui::Ui, image: &Snapshot) {
        let mut changed = false;
        let mut seek = None;
        ui.horizontal_wrapped(|ui| {
            ui.label("查找");
            let options = || {
                std::iter::once((Kind::Bytes, "十六进制"))
                    .chain(super::text_kinds())
                    .chain(
                        super::super::VALUE_KINDS
                            .into_iter()
                            .filter(|kind| kind.is_numeric())
                            .map(|kind| (kind, super::super::kind_label(kind))),
                    )
            };
            let label = options()
                .find(|(kind, _)| *kind == self.finder.kind)
                .map_or("自定义数值", |(_, label)| label);
            egui::ComboBox::from_id_salt("inspect_find_kind")
                .width(109.0)
                .selected_text(label)
                .show_ui(ui, |ui| {
                    if let Some(kind) = crate::views::custom::options(ui, self.finder.kind) {
                        self.finder.kind = kind;
                        changed = true;
                    }
                    for (kind, label) in options() {
                        changed |= ui
                            .selectable_value(&mut self.finder.kind, kind, label)
                            .changed();
                    }
                });
            changed |= crate::views::custom::editor(ui, &mut self.finder.kind);
            let input = ui.add(
                egui::TextEdit::singleline(&mut self.finder.text)
                    .desired_width(188.0)
                    .char_limit(4096)
                    .hint_text(if self.finder.kind == Kind::Bytes {
                        "例如 64 00 ?? 00"
                    } else if self.finder.kind.is_numeric() {
                        "输入数值"
                    } else {
                        "文本内容"
                    }),
            );
            changed |= input.changed();
            super::navigation::focus_shortcut(ui, Key::F, &input, &self.finder.text);
            if self.finder.kind.is_text() {
                changed |= ui
                    .checkbox(&mut self.finder.case_sensitive, "区分大小写")
                    .changed();
            }
            if self.finder.job.running() {
                ui.spinner();
                if ui.button("停止查找").clicked() {
                    self.finder.cancel();
                }
            } else {
                let allow_key = ui.is_enabled()
                    && !egui::Popup::is_any_open(ui.ctx())
                    && (!ui.ctx().wants_keyboard_input() || input.has_focus());
                let ctx = ui.ctx().clone();
                let key =
                    |modifiers| allow_key && super::navigation::consume(&ctx, modifiers, Key::F3);
                if ui.button("上一处").on_hover_text("Shift+F3").clicked() || key(Modifiers::SHIFT)
                {
                    seek = Some((true, false));
                } else if ui.button("下一处").on_hover_text("F3").clicked()
                    || key(Modifiers::NONE)
                    || super::navigation::submitted(ui, &input)
                {
                    seek = Some((false, false));
                }
                if self.reference.is_some() {
                    ui.separator();
                    if ui.button("上个差异").clicked() {
                        seek = Some((true, true));
                    }
                    if ui.button("下个差异").clicked() {
                        seek = Some((false, true));
                    }
                }
            }
        });
        if changed {
            self.finder.cancel();
        }
        if let Some((backwards, difference)) = seek
            && let Err(error) = self.find(image, backwards, difference)
        {
            self.message = error.to_string();
        }
    }
}
