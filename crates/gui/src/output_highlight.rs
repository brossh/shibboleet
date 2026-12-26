//! Words that stand out in terminal output: errors, warnings and what the user asked for.
//! Only the picture changes; text a program has coloured itself is left alone.

use crate::i18n::tr;
use std::ops::Range;

use egui::Color32;
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

const ERRORS: &str = r"\b(?:errors?|err|failed|failures?|failing|fatal|critical|panic(?:ked)?|denied|refused|unreachable|timed out|segfault|segmentation fault|no such file or directory|command not found|out of memory)\b";
const WARNINGS: &str = r"\b(?:warn(?:ing)?s?|deprecated|degraded|retry(?:ing)?)\b";
/// Longer lines are data, not messages.
const LINE_LIMIT: usize = 2000;
const WORD_LIMIT: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HighlightWord {
    /// A word or phrase, or a pattern between slashes: `/user \w+/`.
    pub text: String,
    pub color: [u8; 3],
}

impl Default for HighlightWord {
    fn default() -> Self { Self { text: String::new(), color: [97, 175, 239] } }
}

impl HighlightWord {
    fn pattern(&self) -> Result<Option<Regex>, String> {
        let text = self.text.trim();
        if text.is_empty() { return Ok(None); }
        if text.chars().count() > WORD_LIMIT { return Err(tr!("longer than {WORD_LIMIT} characters", WORD_LIMIT)); }
        let pattern = match text.strip_prefix('/').and_then(|t| t.strip_suffix('/')) {
            Some(pattern) if !pattern.is_empty() => pattern.to_owned(),
            _ => regex::escape(text),
        };
        RegexBuilder::new(&pattern).case_insensitive(true).size_limit(1 << 20).build().map(Some)
            .map_err(|_| tr("this is not a valid pattern").into())
    }

    pub fn problem(&self) -> Option<String> { self.pattern().err() }
}

/// The later rule wins where two meet.
#[derive(Default)]
pub struct Highlighter {
    rules: Vec<(Regex, Color32)>,
    made_from: Option<(bool, Vec<HighlightWord>, [Color32; 2])>,
}

impl Highlighter {
    /// `None` when these are the settings it was made from.
    pub fn renewed(&self, messages: bool, words: &[HighlightWord], warning: Color32, danger: Color32) -> Option<Self> {
        if self.made_from.as_ref().is_some_and(|(m, w, c)| *m == messages && w == words && *c == [warning, danger]) { return None; }
        let mut rules = Vec::new();
        if messages {
            for (pattern, color) in [(WARNINGS, warning), (ERRORS, danger)] {
                if let Ok(regex) = RegexBuilder::new(pattern).case_insensitive(true).build() { rules.push((regex, color)); }
            }
        }
        for word in words {
            if let Ok(Some(regex)) = word.pattern() { rules.push((regex, Color32::from_rgb(word.color[0], word.color[1], word.color[2]))); }
        }
        Some(Self { rules, made_from: Some((messages, words.to_vec(), [warning, danger])) })
    }

    pub fn is_empty(&self) -> bool { self.rules.is_empty() }

    /// Byte ranges of the line with their colours.
    pub fn find(&self, line: &str) -> Vec<(Range<usize>, Color32)> {
        if line.len() > LINE_LIMIT { return Vec::new(); }
        self.rules.iter().flat_map(|(regex, color)| regex.find_iter(line).filter(|m| !m.is_empty()).map(|m| (m.range(), *color))).collect()
    }
}

pub fn settings_ui(ui: &mut egui::Ui, t: &crate::theme::Tokens, messages: &mut bool, words: &mut Vec<HighlightWord>) {
    crate::automation::check(crate::classic::checkbox(ui, messages, tr("Show errors and warnings in colour")), "highlight.messages");
    crate::dialogs::description(ui, tr("Only text that the program has not coloured itself, and not in full-screen programs."));
    let mut remove = None;
    for (index, word) in words.iter_mut().enumerate() {
        ui.push_id(("highlight-word", index), |ui| {
            ui.horizontal(|ui| {
                crate::automation::named(ui.color_edit_button_srgb(&mut word.color), &format!("highlight.word.{}.color", index + 1));
                let edit = egui::TextEdit::singleline(&mut word.text).hint_text(tr("a word, or /a pattern/")).desired_width((ui.available_width() - 40.0).max(80.0));
                let name = tr!("Word to highlight {}", index + 1);
                let edit = ui.add(edit);
                edit.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, &name));
                crate::automation::field(edit, &format!("highlight.word.{}.text", index + 1));
                if crate::automation::named(ui.add(crate::buttons::Button::icon(crate::icons::TRASH, tr("Remove this word"))), &format!("highlight.word.{}.remove", index + 1)).clicked() { remove = Some(index); }
            });
            if let Some(problem) = word.problem() { crate::automation::problem(&ui.colored_label(t.danger, crate::i18n::shown(problem))); }
        });
    }
    if let Some(index) = remove { words.remove(index); }
    if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::PLUS, tr("Highlight a word"))), "output_highlight.settings_ui.highlight_a_word").clicked() { words.push(HighlightWord::default()); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_and_own_words_are_found() {
        let words = [HighlightWord { text: "a.b".into(), color: [1, 2, 3] }, HighlightWord { text: r"/user \w+/".into(), color: [4, 5, 6] }, HighlightWord { text: "/(/".into(), ..Default::default() }];
        assert!(words[2].problem().is_some());
        let h = Highlighter::default().renewed(true, &words, Color32::YELLOW, Color32::RED).unwrap();
        let found = |line: &str| h.find(line).into_iter().map(|(r, c)| (line[r].to_owned(), c)).collect::<Vec<_>>();
        assert_eq!(found("Warning: open failed, a.b axb"), [("Warning".to_owned(), Color32::YELLOW), ("failed".to_owned(), Color32::RED), ("a.b".to_owned(), Color32::from_rgb(1, 2, 3))]);
        assert_eq!(found("ошибка: user root"), [("user root".to_owned(), Color32::from_rgb(4, 5, 6))]);
        assert!(found("terror mirrors").is_empty(), "parts of other words do not count");
        assert!(h.renewed(true, &words, Color32::YELLOW, Color32::RED).is_none());
    }
}
