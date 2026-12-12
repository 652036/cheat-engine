//! Small lexical highlighter for ordinary Lua source. The Lua VM still owns
//! parsing and diagnostics. The renderer has no access to the interpreter.
use crate::{
    egui::{self, Color32, FontId, RichText, TextEdit, Ui, text::LayoutJob},
    theme,
};
use ce_core::extensions::MAX_SCRIPT_BYTES;

const COMMENT: Color32 = Color32::from_rgb(35, 112, 68);
const LITERAL: Color32 = Color32::from_rgb(162, 66, 41);
const KEYWORD: Color32 = Color32::from_rgb(33, 73, 170);
const BUILTIN: Color32 = Color32::from_rgb(109, 58, 152);

fn highlight(text: &str, font: FontId) -> LayoutJob {
    let mut job = LayoutJob::default();
    if text.len() > 16 * 1024 {
        job.append(text, 0., egui::TextFormat::simple(font, theme::INK));
        return job;
    }
    let mut at = 0;
    let bytes = text.as_bytes();
    while at < bytes.len() {
        let begin = at;
        let first = bytes[at];
        let color = if text[at..].starts_with("--") {
            at += text[at..].find('\n').unwrap_or(text.len() - at);
            COMMENT
        } else if first == b'"' || first == b'\'' {
            at += 1;
            while at < bytes.len() {
                let byte = bytes[at];
                at += 1;
                if byte == b'\\' && at < bytes.len() {
                    at += 1;
                } else if byte == first || byte == b'\n' {
                    break;
                }
            }
            LITERAL
        } else if first.is_ascii_alphanumeric() || first == b'_' {
            at += 1;
            while at < bytes.len() && (bytes[at].is_ascii_alphanumeric() || bytes[at] == b'_') {
                at += 1;
            }
            match &text[begin..at] {
                "local" | "function" | "end" | "then" | "if" | "else" | "elseif" | "for" | "in"
                | "do" | "while" | "repeat" | "until" | "return" | "break" | "and" | "or"
                | "not" | "goto" => KEYWORD,
                "nil" | "false" | "true" => LITERAL,
                _ if first.is_ascii_digit() => LITERAL,
                _ if bytes.get(at) == Some(&b'(') => BUILTIN,
                _ => theme::INK,
            }
        } else {
            at += text[at..].chars().next().expect("nonempty text").len_utf8();
            theme::INK
        };
        // Quotes and newlines are ASCII, so quoted ranges always end at a
        // character boundary even when an escape precedes a Unicode scalar.
        job.append(
            &text[begin..at],
            0.,
            egui::TextFormat::simple(font.clone(), color),
        );
    }
    job
}

pub(super) fn source_editor(ui: &mut Ui, source: &mut String, id: u64) -> bool {
    let height = ui.available_height().max(70.0);
    let width = ui.available_width();
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let line_height = ui.fonts_mut(|fonts| fonts.row_height(&font));
    let lines = source.bytes().filter(|&v| v == b'\n').count() + 1;
    let mut changed = false;
    egui::ScrollArea::both()
        .id_salt(("lua-source", id))
        .max_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                if lines <= 4096 {
                    let gutter = (1..=lines)
                        .map(|n| format!("{n:>3}"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    ui.add(
                        egui::Label::new(
                            RichText::new(gutter).font(font.clone()).color(theme::MUTED),
                        )
                        .selectable(false)
                        .extend(),
                    );
                    ui.separator();
                }
                let mut layouter = |ui: &Ui, buf: &dyn egui::TextBuffer, _: f32| {
                    let job = highlight(buf.as_str(), font.clone());
                    ui.fonts_mut(|fonts| fonts.layout_job(job))
                };
                let response = TextEdit::multiline(source)
                    .id_salt(("lua-editor", id))
                    .code_editor()
                    .frame(false)
                    .margin(0.)
                    .hint_text("-- 输入 Lua 5.4 脚本")
                    .char_limit(MAX_SCRIPT_BYTES + 1)
                    .desired_rows(((height - 12.) / line_height).floor().max(3.) as usize)
                    .desired_width((width - 74.).max(96.))
                    .layouter(&mut layouter)
                    .show(ui);
                changed = response.response.changed();
            });
        });
    changed
}

pub(super) fn source_view(ui: &mut Ui, source: &str, id: &str, max_height: f32) {
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    egui::ScrollArea::both()
        .id_salt(("lua-read", id))
        .max_height(max_height.max(36.))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(highlight(source, font))
                    .extend()
                    .selectable(true),
            );
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn highlighter_preserves_unicode_and_incomplete_source() {
        for text in [
            "",
            "local a = '草🌱' -- 输入\nreturn a",
            "print(\"\\中a",
            "b=\"x\\",
            "--\n'\\🌱'",
        ] {
            assert_eq!(highlight(text, FontId::monospace(13.)).text, text);
        }
    }
}
