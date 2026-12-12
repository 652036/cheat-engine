use crate::{
    Confirmation, Studio, Tab, egui,
    theme::{ACCENT, AMBER, SOFT, heading, mono, muted, primary, quiet},
};
use ce_core::{Demo, Kind, Mode, Patch, Snapshot, ValueType};
use egui::{Align, ComboBox, Frame, Layout, Ui};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Exercise {
    #[default]
    Health,
    Unknown,
    Float,
    Double,
    Text,
    Pointer,
}

impl Exercise {
    const ALL: [Self; 6] = [
        Self::Health,
        Self::Unknown,
        Self::Float,
        Self::Double,
        Self::Text,
        Self::Pointer,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::Health => "整数 · 生命值",
            Self::Unknown => "未知初始值",
            Self::Float => "单精度浮点",
            Self::Double => "双精度浮点",
            Self::Text => "UTF-8 文本",
            Self::Pointer => "多级指针",
        }
    }

    const fn scan(self) -> (Kind, Mode, &'static str) {
        match self {
            Self::Health | Self::Pointer => (Kind::U32, Mode::Exact, "100"),
            Self::Unknown => (Kind::I32, Mode::Unknown, ""),
            Self::Float => (Kind::F32, Mode::Exact, "37.5"),
            Self::Double => (Kind::F64, Mode::Exact, "62.125"),
            Self::Text => (Kind::Utf8, Mode::Exact, "练习开始"),
        }
    }

    const fn address(self) -> u64 {
        match self {
            Self::Health | Self::Pointer => Demo::HEALTH,
            Self::Unknown => Demo::HIDDEN,
            Self::Float => Demo::FLOAT,
            Self::Double => Demo::DOUBLE,
            Self::Text => Demo::TEXT,
        }
    }

    const fn change(self) -> (usize, Mode, &'static str) {
        match self {
            Self::Health | Self::Pointer => (4, Mode::Decreased, "模拟受伤"),
            Self::Unknown => (4, Mode::Changed, "改变隐藏值"),
            Self::Float => (4, Mode::Decreased, "改变浮点值"),
            Self::Double => (8, Mode::Decreased, "改变浮点值"),
            Self::Text => (16, Mode::Changed, "改变文本"),
        }
    }

    fn current_value(self, image: &Snapshot) -> Option<String> {
        let (kind, mode, _) = self.scan();
        if mode == Mode::Unknown {
            return None;
        }
        let (len, _, _) = self.change();
        let ty = ValueType::new(kind, len).ok()?;
        ty.format(image.read(self.address(), len).ok()?, false).ok()
    }
}

pub(super) struct Tutorial {
    demo: Demo,
    exercise: Exercise,
}

impl Tutorial {
    pub(super) fn health_display(&self, image: &Snapshot) -> Option<u32> {
        Some(u32::from_le_bytes(
            image.read(Demo::HEALTH, 4).ok()?.try_into().ok()?,
        ))
    }

    fn exercise_changed(&self, image: &Snapshot) -> bool {
        let address = self.exercise.address();
        let (len, _, _) = self.exercise.change();
        image.read(address, len).ok() != self.demo.initial().read(address, len).ok()
    }
}

impl Studio {
    pub(super) fn request_tutorial(&mut self) {
        if self.tutorial.is_some() {
            self.tab = Tab::Scan;
            return;
        }
        self.request_change(Confirmation::StartTutorial);
    }

    pub(super) fn start_tutorial(&mut self) {
        match Demo::new() {
            Ok(demo) => {
                if self.snapshot().is_none() {
                    self.scanner.clear();
                }
                self.replace_target(demo.initial().clone(), None, false);
                self.tutorial = Some(Tutorial {
                    demo,
                    exercise: Exercise::default(),
                });
                self.tab = Tab::Scan;
                if let Err(error) = self.scanner.tutorial_setup(Kind::U32, Mode::Exact, "100") {
                    self.error(error);
                    return;
                }
                self.notice("已载入教程快照，扫描数值 100 开始");
            }
            Err(error) => self.error(format!("无法加载教程 · {error}")),
        }
    }

    pub(super) fn tutorial_banner(&mut self, ui: &mut Ui) {
        let Some(tutorial) = &self.tutorial else {
            return;
        };
        let old_exercise = tutorial.exercise;
        let mut exercise = old_exercise;
        let health = self
            .snapshot()
            .and_then(|image| tutorial.health_display(image))
            .unwrap_or_default();
        let success = exercise == Exercise::Health && health == 1000;
        let changed = self
            .snapshot()
            .is_some_and(|image| tutorial.exercise_changed(image));
        let round = self.scanner.result().map_or(0, ce_core::Search::round);
        let step = match exercise {
            Exercise::Health if success => "生命值已写入 1000。可撤销、重做，或继续其他练习。",
            Exercise::Health if round == 0 && changed => {
                "生命值已减少。先搜索 73，或重置教程重新练习精确扫描。"
            }
            Exercise::Health if round == 0 => {
                "先扫描 100，再模拟受伤，从多个候选地址中找出生命值。"
            }
            Exercise::Health if !changed => "模拟受伤后按“已减少”再次扫描。",
            Exercise::Health if round < 2 => "再次扫描，筛选生命值减少的地址。",
            Exercise::Health if self.scanner.result().is_some_and(ce_core::Search::is_all) => {
                "将 u32 匹配项加入地址表，再把生命值改为 1000。"
            }
            Exercise::Health => "将匹配项加入地址表，再把生命值改为 1000。",
            Exercise::Unknown if round == 0 => "首次扫描未知值，再触发变化，筛选已改变的地址。",
            Exercise::Unknown if !changed => "改变隐藏值，再按“已改变”筛选。",
            Exercise::Unknown => "用“已改变”筛选，再用“未改变”进一步核对。",
            Exercise::Pointer => "搜索引用当前生命值的指针链，再用迁移后的快照复查。",
            Exercise::Text if round == 0 => "搜索“练习开始”，再改变文本并筛选已改变的地址。",
            Exercise::Float | Exercise::Double if round == 0 => {
                "先按精确值扫描，再改变样本中的浮点值。"
            }
            _ if !changed => "触发样本变化，然后再次扫描。",
            _ => "再次扫描，检查当前结果与初次快照的差异。",
        };
        let mut mutate = false;
        let mut reset = false;
        let mut pointer = false;
        let mut examples = false;
        Frame::new()
            .fill(SOFT)
            .inner_margin(egui::Margin::symmetric(7, 3))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(heading("交互教程", 13.).color(ACCENT));
                    ui.add_enabled_ui(!self.scanner.running(), |ui| {
                        ComboBox::from_id_salt("tutorial-exercise")
                            .width(123.)
                            .selected_text(exercise.label())
                            .show_ui(ui, |ui| {
                                for item in Exercise::ALL {
                                    ui.selectable_value(&mut exercise, item, item.label());
                                }
                            });
                    });
                    if exercise == Exercise::Health {
                        ui.label(mono(format!("{health} HP")).color(if success {
                            ACCENT
                        } else {
                            AMBER
                        }));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        reset = quiet(ui, "重置教程").clicked();
                        if exercise == Exercise::Pointer {
                            pointer = primary(ui, "指针搜索").clicked();
                        } else {
                            ui.add_enabled_ui(
                                round > 0 && !changed && !self.scanner.running(),
                                |ui| {
                                    mutate = primary(ui, exercise.change().2).clicked();
                                },
                            );
                        }
                        examples = quiet(ui, "示例地址表")
                            .on_hover_text("载入 6 个已知地址，供核对练习结果")
                            .clicked();
                        ui.allocate_ui_with_layout(
                            ui.available_size(),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.add(egui::Label::new(muted(step)).truncate())
                                    .on_hover_text(step);
                            },
                        );
                    });
                });
            });
        if reset {
            self.request_change(Confirmation::ResetTutorial);
        } else if examples {
            match tutorial.demo.table() {
                Ok(table) => self.request_change(Confirmation::ExampleTable(table)),
                Err(error) => self.error(error),
            }
        } else if exercise != old_exercise {
            let (kind, mode, default_value) = exercise.scan();
            let value = self
                .snapshot()
                .and_then(|image| exercise.current_value(image))
                .unwrap_or_else(|| default_value.to_owned());
            match self.scanner.tutorial_setup(kind, mode, &value) {
                Ok(()) => {
                    if let Some(tutorial) = self.tutorial.as_mut() {
                        tutorial.exercise = exercise;
                    }
                    self.notice(format!("练习已切换为{}。", exercise.label()));
                }
                Err(error) => self.error(error),
            }
        } else if mutate {
            self.change_tutorial_value(exercise);
        } else if pointer {
            let comparison = tutorial.demo.relocated().clone();
            self.prepare_tutorial_pointers(Demo::HEALTH, comparison, Demo::RELOCATED_HEALTH);
            self.tab = Tab::Pointers;
            self.notice("指针搜索和迁移复查的目标及快照已填入。");
        }
    }

    fn change_tutorial_value(&mut self, exercise: Exercise) {
        let (len, mode, _) = exercise.change();
        let address = exercise.address();
        let Some(tutorial) = self.tutorial.as_ref() else {
            return;
        };
        let bytes = match tutorial.demo.damaged().read(address, len) {
            Ok(bytes) => bytes.to_vec(),
            Err(error) => {
                self.error(format!("无法读取教程数据 · {error}"));
                return;
            }
        };
        match self.apply_patches(vec![Patch { address, bytes }]) {
            Ok(_) => {
                self.scanner.tutorial_refine(mode);
                self.notice("教程快照已变化，可以继续扫描。");
            }
            Err(error) => self.error(format!("无法改变教程快照 · {error}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Studio;
    use ce_core::Result;

    #[test]
    fn training_health_changes_and_undo_updates_snapshot() -> Result<()> {
        let mut studio = Studio::default();
        studio.start_tutorial();
        assert_eq!(
            studio.snapshot().unwrap().read(Demo::HEALTH, 4)?,
            &100u32.to_le_bytes()
        );
        studio.change_tutorial_value(Exercise::Health);
        assert_eq!(
            studio.snapshot().unwrap().read(Demo::HEALTH, 4)?,
            &73u32.to_le_bytes()
        );
        studio.apply_patches(vec![Patch {
            address: Demo::HEALTH,
            bytes: 1000u32.to_le_bytes().to_vec(),
        }])?;
        assert_eq!(
            studio.snapshot().unwrap().read(Demo::HEALTH, 4)?,
            &1000u32.to_le_bytes()
        );
        studio.edit_history(false);
        assert_eq!(
            studio.snapshot().unwrap().read(Demo::HEALTH, 4)?,
            &73u32.to_le_bytes()
        );
        studio.edit_history(true);
        assert_eq!(
            studio.snapshot().unwrap().read(Demo::HEALTH, 4)?,
            &1000u32.to_le_bytes()
        );
        Ok(())
    }
}
