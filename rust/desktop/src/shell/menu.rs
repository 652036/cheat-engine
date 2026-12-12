use super::{commands::Command, icons::Icon};
use crate::{FileTask, Studio, Tab, documents::file_label, theme};
use Command::*;
use FileTask::*;
use eframe::egui::{self, Align, Context, Key, Layout, Modifiers, Popup, RichText, Ui};

#[derive(Clone, Copy)]
enum Item {
    Run(Command),
    Separator,
    RecentFiles,
    LegacyFiles,
}
use Item::*;

struct Menu {
    title: &'static str,
    key: Key,
    entries: &'static [Item],
}

const MENUS: &[Menu] = &[
    Menu {
        title: "文件(F)",
        key: Key::F,
        entries: &[
            Run(NewImage),
            Run(File(OpenSnapshot)),
            Run(File(SaveSnapshot)),
            Run(File(OpenDump)),
            RecentFiles,
            Separator,
            Run(File(OpenScanWorkspace)),
            Run(File(SaveScanWorkspace)),
            Run(File(OpenScanSession)),
            Run(File(SaveScanSession)),
            Run(File(OpenPointers)),
            LegacyFiles,
            Separator,
            Run(File(ConnectLive)),
            Run(Disconnect),
            Run(CloseTarget),
            Separator,
            Run(Quit),
        ],
    },
    Menu {
        title: "编辑(E)",
        key: Key::E,
        entries: &[
            Run(Undo),
            Run(Redo),
            Separator,
            Run(Panel(Tab::Memory)),
            Run(File(CompareSnapshot)),
            Separator,
            Run(Settings),
        ],
    },
    Menu {
        title: "扫描(S)",
        key: Key::S,
        entries: &[
            Run(StartScan),
            Run(ResetScan),
            Separator,
            Run(NewScanTab),
            Run(CloseScanTab),
            Separator,
            Run(File(OpenNext)),
            Run(File(OpenScanReference)),
            Run(File(SaveScanReference)),
            Run(File(ExportScanResults)),
            Separator,
            Run(Panel(Tab::Pointers)),
            Run(File(OpenPointers)),
        ],
    },
    Menu {
        title: "地址表(A)",
        key: Key::A,
        entries: &[
            Run(NewTable),
            Run(File(ImportTable)),
            Run(File(ExportTable)),
            Separator,
            Run(NewRecord),
            Run(Unfreeze),
            Separator,
            Run(Panel(Tab::Table)),
            Run(ToggleDock),
        ],
    },
    Menu {
        title: "工具(T)",
        key: Key::T,
        entries: &[
            Run(File(OpenAnalysis)),
            Run(File(OpenManaged)),
            Run(File(ImportStructure)),
            Separator,
            Run(Panel(Tab::Debug)),
            Run(File(OpenDebug)),
            Separator,
            Run(Panel(Tab::Extensions)),
            Run(File(OpenScript)),
            Run(File(SaveScript)),
            Run(File(ImportPlugin)),
        ],
    },
    Menu {
        title: "视图(V)",
        key: Key::V,
        entries: &[
            Run(Panel(Tab::Scan)),
            Run(Panel(Tab::Memory)),
            Run(Panel(Tab::Table)),
            Run(Panel(Tab::Pointers)),
            Run(Panel(Tab::Analysis)),
            Run(Panel(Tab::Debug)),
            Run(Panel(Tab::Extensions)),
            Separator,
            Run(Toolbar),
            Run(ToggleDock),
            Run(Fullscreen),
            Separator,
            Run(ZoomIn),
            Run(ZoomOut),
            Run(ResetZoom),
            Run(ResetLayout),
        ],
    },
    Menu {
        title: "帮助(H)",
        key: Key::H,
        entries: &[Run(Tutorial), Run(Shortcuts), Separator, Run(About)],
    },
];

fn menu_item(ui: &mut Ui, app: &Studio, command: Command) -> egui::Response {
    let marker = if command.selected(app, ui.ctx()) {
        "✓ "
    } else {
        "    "
    };
    let label = format!("{marker}{}", command.label());
    let button = egui::Button::new(label).shortcut_text(command.shortcut(app.tab));
    ui.add_enabled(command.enabled(app), button)
}

fn recent_menu(ui: &mut Ui, app: &Studio, selection: &mut Option<Command>) {
    ui.set_min_width(265.);
    if app.settings.recent.is_empty() {
        ui.label(theme::muted(if app.settings.remember_files {
            "还没有最近文件"
        } else {
            "已停用最近文件"
        }));
        return;
    }
    for (index, entry) in app.settings.recent.iter().enumerate() {
        let title = format!(
            "{:>2}   {}",
            index + 1,
            theme::preview(&file_label(&entry.path), 32)
        );
        let item = egui::Button::new(title).shortcut_text(entry.task().title());
        if ui
            .add(item)
            .on_hover_text(entry.path.to_string_lossy())
            .clicked()
        {
            *selection = Some(Recent(index));
            ui.close_kind(egui::UiKind::Menu);
        }
    }
    ui.separator();
    if menu_item(ui, app, ClearRecent).clicked() {
        *selection = Some(ClearRecent);
        ui.close_kind(egui::UiKind::Menu);
    }
}

impl Studio {
    pub(super) fn menu_bar(&mut self, ui: &mut Ui, ctx: &Context) {
        let mut selection = None;
        let available =
            !self.modal_open() && self.file_job.is_none() && !self.structure_job_running();
        let mnemonic = if available { take_mnemonic(ctx) } else { None };
        egui::MenuBar::new().ui(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.;
            ui.spacing_mut().button_padding.x = 6.;
            let (rect, _) = ui.allocate_exact_size(egui::vec2(22., 20.), egui::Sense::hover());
            Icon::Brand.draw(ui.painter(), rect.center());
            for menu in MENUS {
                let response = ui
                    .add_enabled_ui(available, |ui| {
                        ui.menu_button(menu.title, |ui| {
                            ui.set_min_width(235.);
                            ui.spacing_mut().item_spacing.y = 2.;
                            ui.spacing_mut().button_padding.x = 7.;
                            for item in menu.entries {
                                match item {
                                    Separator => {
                                        ui.separator();
                                    }
                                    Run(command) => {
                                        let entry = menu_item(ui, self, *command);
                                        if self.shell.menu_focus == Some(menu.key)
                                            && entry.enabled()
                                        {
                                            entry.request_focus();
                                            self.shell.menu_focus = None;
                                        }
                                        if entry.clicked() {
                                            selection = Some(*command);
                                            ui.close();
                                        }
                                    }
                                    RecentFiles => {
                                        ui.menu_button("    最近文件", |ui| {
                                            recent_menu(ui, self, &mut selection)
                                        });
                                    }
                                    LegacyFiles => {
                                        ui.menu_button("    导入原版 CE 数据", |ui| {
                                            ui.set_min_width(180.);
                                            for task in [ImportLegacyPointers, ImportLegacyScan] {
                                                let command = File(task);
                                                if menu_item(ui, self, command).clicked() {
                                                    selection = Some(command);
                                                    ui.close_kind(egui::UiKind::Menu);
                                                }
                                            }
                                        });
                                    }
                                }
                            }
                        })
                        .response
                    })
                    .inner;
                if mnemonic == Some(menu.key) {
                    self.shell.menu_focus = Some(menu.key);
                    Popup::open_id(ctx, Popup::default_response_id(&response));
                    ctx.request_repaint();
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(5.);
                if ui.available_width() > 160. {
                    ui.label(
                        RichText::new(concat!(
                            "Cheat Engine   ·   Rust ",
                            env!("CARGO_PKG_VERSION")
                        ))
                        .size(12.)
                        .color(theme::MUTED),
                    );
                }
            });
        });
        if let Some(command) = selection {
            command.perform(self, ctx);
        }
    }
}

/// Read the modifiers attached to the event: a short Alt chord can be released
/// by the time egui receives the next frame.
fn take_mnemonic(ctx: &Context) -> Option<Key> {
    ctx.input_mut(|input| {
        let mut key = None;
        input.events.retain(|event| {
            if let egui::Event::Key {
                key: pressed,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } = event
                && modifiers.matches_exact(Modifiers::ALT)
                && MENUS.iter().any(|menu| menu.key == *pressed)
            {
                key = Some(*pressed);
                false
            } else {
                true
            }
        });
        key
    })
}
