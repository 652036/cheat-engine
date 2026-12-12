//! No operating-system hooks. Every key event comes from this window. The
//! imported CE Enabled flag alone never creates a live binding.
use super::*;
use egui::{Event, Key, Modifiers};

impl Studio {
    pub(crate) fn record_shortcuts(&mut self, ctx: &egui::Context) {
        if self.file_job.is_some()
            || self.modal_open()
            || egui::Popup::is_any_open(ctx)
            || ctx.wants_keyboard_input()
            || !ctx.input(|i| i.focused)
        {
            return;
        }
        let panel = self.tab == Tab::Table
            || self.tab == Tab::Scan && self.settings.show_dock && self.views.table.focused;
        let state = &mut self.views.table;
        let action = ctx.input(|input| {
            // Native clipboard events contain the actual platform clipboard.
            // Prefer them over a co-delivered keydown or the internal fallback.
            if panel {
                for event in &input.events {
                    match event {
                        Event::Copy if state.selected.is_some() => return Some(Action::Copy),
                        Event::Cut if state.selected.is_some() => return Some(Action::Cut),
                        Event::Paste(data) => return Some(Action::Paste(Some(data.clone()))),
                        _ => {}
                    }
                }
            }
            for event in &input.events {
                if let Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } = event
                    && let Some(action) = state.key(&self.table, *key, *modifiers, panel)
                {
                    return Some(action);
                }
            }
            None
        });
        if let Some(action) = action {
            self.record_action(ctx, action);
        }
    }
}

impl WatchView {
    fn key(
        &mut self,
        table: &Table,
        key: Key,
        modifiers: Modifiers,
        panel: bool,
    ) -> Option<Action> {
        let ctrl = modifiers.ctrl || modifiers.command;
        if modifiers.alt && modifiers.ctrl && !modifiers.shift && !modifiers.mac_cmd {
            let key = key.name();
            if key.len() == 1 {
                let key = key.chars().next()?;
                if self.armed.contains_key(&key) {
                    return Some(Action::Trigger(key));
                }
            }
            return None;
        }
        if !panel {
            return None;
        }
        if ctrl && !modifiers.alt && !modifiers.shift {
            return match key {
                Key::A => {
                    self.select_all(table);
                    None
                }
                Key::C if self.selected.is_some() => Some(Action::Copy),
                Key::V => Some(Action::Paste(None)),
                Key::X if self.selected.is_some() => Some(Action::Cut),
                Key::D if self.selected.is_some() => Some(Action::Duplicate),
                _ => None,
            };
        }
        if modifiers.alt && !ctrl && !modifiers.shift {
            return match key {
                Key::Z => Some(Action::Undo),
                Key::Y => Some(Action::Redo),
                Key::ArrowUp if self.selected.is_some() => Some(Action::Reorder(RecordMove::Up)),
                Key::ArrowDown if self.selected.is_some() => {
                    Some(Action::Reorder(RecordMove::Down))
                }
                _ => None,
            };
        }
        if !ctrl && !modifiers.alt && matches!(key, Key::ArrowUp | Key::ArrowDown) {
            self.step_selection(table, key == Key::ArrowUp, modifiers.shift);
            return None;
        }
        if !modifiers.is_none() {
            return None;
        }
        match key {
            Key::Insert => Some(Action::New(None, false)),
            Key::Delete if self.selected.is_some() => Some(Action::Delete),
            Key::Enter => self.selected.map(Action::Edit),
            Key::Space if self.selected.is_some() => Some(self.toggle(self.multi.clone())),
            _ => None,
        }
    }
}
