//! Source text is supplied by the program. File names are display labels only.
use super::*;
use ce_core::debugger::Frame;
use std::collections::BTreeSet;

pub(super) struct SourceView<'a> {
    pub frame: &'a Frame,
    pub state: Option<&'a DebugState>,
    pub trace: &'a Trace,
    pub enabled: bool,
}

impl SourceView<'_> {
    /// The gutter offers only known locations in the published history.
    fn locations(&self) -> BTreeSet<u32> {
        self.trace
            .events
            .iter()
            .flat_map(|event| &event.point.frames)
            .filter(|frame| frame.file == self.frame.file)
            .map(|frame| frame.line)
            .collect()
    }

    fn breakpoint(&self, line: u32) -> Breakpoint {
        Breakpoint {
            trigger: Trigger::Line {
                file: self.frame.file.clone(),
                line,
            },
            condition: None,
        }
    }

    fn active(&self, line: u32) -> Option<u64> {
        let rules = &self.state?.rules;
        rules.iter().find(|rule|rule.breakpoint.condition.is_none() &&
            matches!(&rule.breakpoint.trigger,Trigger::Line{file,line:at} if *at==line && file==&self.frame.file)
        ).map(|rule|rule.id)
    }

    fn toggle(&self, line: u32) -> DebugCommand {
        if let Some(id) = self.active(line) {
            DebugCommand::Remove { id }
        } else {
            DebugCommand::Add {
                breakpoint: self.breakpoint(line),
            }
        }
    }

    pub(super) fn show(&self, ui: &mut Ui, statement: &str) -> Option<DebugCommand> {
        let mut action = None;
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let frame = self.frame;
            let title = format!("{}    {}:{}", frame.function, frame.file, frame.line);
            ui.horizontal(|ui| {
                theme::section(ui, "源码");
                ui.add_sized(
                    [(ui.available_width() - 100.).max(35.), 22.],
                    Label::new(theme::mono(&title).color(theme::DEEP)).truncate(),
                )
                .on_hover_text(title);
                let button = if self.active(frame.line).is_some() {
                    "移除行断点"
                } else {
                    "本行断点"
                };
                if self.state.is_some()
                    && ui.add_enabled(self.enabled, Button::new(button)).clicked()
                {
                    action = Some(self.toggle(frame.line));
                }
            });
            let Some(excerpt) = &frame.source else {
                if statement.is_empty() {
                    ui.label(theme::muted("此帧未发布源码片段。"));
                } else {
                    ui.add(
                        Label::new(theme::mono(statement).color(theme::DEEP))
                            .truncate()
                            .selectable(true),
                    )
                    .on_hover_text(statement);
                }
                return;
            };
            let known = self.locations();
            let gutter = if frame.line < 9999 { 55. } else { 104. };
            ui.separator();
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                ui.spacing_mut().interact_size.y = 18.;
                ui.spacing_mut().button_padding.y = 0.;
                for (offset, text) in excerpt.lines.iter().enumerate() {
                    let line = excerpt.first_line + offset as u32;
                    let selected = frame.line == line;
                    let active = self.active(line).is_some();
                    let fill = if selected {
                        theme::SOFT
                    } else if active {
                        egui::Color32::from_rgb(255, 240, 227)
                    } else {
                        theme::PANEL
                    };
                    egui::Frame::new().fill(fill).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let enabled = self.enabled && known.contains(&line);
                            let accent = if active {
                                theme::ERROR
                            } else if selected || enabled {
                                theme::ACCENT
                            } else {
                                theme::MUTED
                            };
                            let mark = if active {
                                "*"
                            } else if selected {
                                ">"
                            } else if enabled {
                                "+"
                            } else {
                                " "
                            };
                            let number = theme::mono(format!("{mark} {line:>3}")).color(accent);
                            if enabled {
                                let hint = if active {
                                    "移除此行的无条件断点"
                                } else {
                                    "在此已发布位置添加断点"
                                };
                                if ui
                                    .add_sized(
                                        [gutter, 18.],
                                        Button::new(number).frame_when_inactive(false),
                                    )
                                    .on_hover_text(hint)
                                    .clicked()
                                {
                                    action = Some(self.toggle(line));
                                }
                            } else {
                                ui.add_sized([gutter, 18.], Label::new(number).selectable(false));
                            }
                            let code = theme::mono(text).color(if selected {
                                theme::ACCENT
                            } else {
                                theme::INK
                            });
                            ui.add(Label::new(code).truncate().selectable(true))
                                .on_hover_text(text);
                        });
                    });
                }
            });
        });
        action
    }
}
