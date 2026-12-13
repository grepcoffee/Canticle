//! "Type in English": Malayalam typed with English letters in a text field, converted a
//! word at a time when you type a space, punctuation or Enter. The scheme itself lives in
//! `canticle_model::malayalam`.

use canticle_model::{
    languages::is_section_label,
    malayalam::{is_phonetic_letter, to_malayalam},
};
use eframe::egui;

/// Language code that offers "Type in English".
pub(super) const MALAYALAM: &str = "ml";

/// Text after the help button: the scheme in a few lines, for volunteers.
const HELP: &[(&str, &str)] = &[
    ("yeshu", "യേശു"),
    ("daivam", "ദൈവം"),
    ("sthothram", "സ്തോത്രം"),
    ("kartthaav", "കർത്താവ്"),
    ("krupa", "കൃപ"),
    ("ente", "എന്റെ"),
    ("ningaL", "നിങ്ങൾ"),
    ("mazha", "മഴ"),
];

const RULES: &[&str] = &[
    "Space, punctuation or Enter converts the word you just typed.",
    "Long vowels: aa, ee, oo. Capital E and O are always long.",
    "th ത · t ട · d ദ · dh ധ · zh ഴ · nj ഞ · ng ങ്ങ · nt ന്റ · nd ണ്ട",
    "Capitals inside a word: T ട · D ഡ · N ണ · L ള · R റ · S ഷ · M ം (kaNNu → കണ്ണു)",
    "A capital first letter is just capitalisation: Thiru → തിരു, Nanni → നന്നി.",
    "n, l, r, N, L at the end of a word become ൻ ൽ ർ ൺ ൾ.",
    "Type _ to keep a ് instead: avan_ → അവന്, sun_daram → സുന്ദരം",
    "Type M for ം before a letter: saMgeetham → സംഗീതം",
    "Labels like Verse 1 or [Chorus] stay in English.",
];

/// The run of phonetic letters ending at char index `end`, as a char range.
fn word_ending_at(chars: &[char], end: usize) -> Option<(usize, usize)> {
    let mut start = end;
    while start > 0 && is_phonetic_letter(chars[start - 1]) {
        start -= 1;
    }
    (start < end).then_some((start, end))
}

/// The Latin word being typed: the letters just before `cursor` (a char index).
pub(super) fn pending_word(text: &str, cursor: usize) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let cursor = cursor.min(chars.len());
    let (start, end) = word_ending_at(&chars, cursor)?;
    Some(chars[start..end].iter().collect())
}

/// After a delimiter is typed at `cursor - 1`, converts the Latin word before it.
/// Returns the new text and cursor, or `None` when nothing changes. Words on section
/// label lines (`Verse 1`, `[Chorus]`) are left in English.
pub(super) fn commit_before_cursor(text: &str, cursor: usize) -> Option<(String, usize)> {
    let chars: Vec<char> = text.chars().collect();
    if cursor == 0 || cursor > chars.len() || is_phonetic_letter(chars[cursor - 1]) {
        return None;
    }
    let (start, end) = word_ending_at(&chars, cursor - 1)?;
    let line_start = chars[..start]
        .iter()
        .rposition(|&c| c == '\n')
        .map_or(0, |at| at + 1);
    let line: String = chars[line_start..cursor - 1].iter().collect();
    if is_section_label(&line) {
        return None;
    }
    let word: String = chars[start..end].iter().collect();
    let converted = to_malayalam(&word);
    if converted == word {
        return None;
    }
    let mut out: String = chars[..start].iter().collect();
    out.push_str(&converted);
    out.extend(&chars[end..]);
    Some((out, cursor - (end - start) + converted.chars().count()))
}

/// Converts every Latin word, except on section label lines. For pasted Manglish.
pub(super) fn convert_all(text: &str) -> String {
    let mut lines = Vec::new();
    for line in text.split('\n') {
        lines.push(if is_section_label(line) {
            line.to_owned()
        } else {
            to_malayalam(line)
        });
    }
    lines.join("\n")
}

/// The "Type in English" toggle with its help popover. Remembered per `id_salt`.
pub(super) fn toggle(ui: &mut egui::Ui, id_salt: &str) -> bool {
    let id = egui::Id::unique(("phonetic_input", id_salt));
    let mut on = ui.data_mut(|data| *data.get_persisted_mut_or(id, false));
    ui.horizontal(|ui| {
        if ui
            .toggle_value(&mut on, "Type in English")
            .on_hover_text("Type Malayalam with English letters: yeshu → യേശു")
            .changed()
        {
            ui.data_mut(|data| data.insert_persisted(id, on));
        }
        let help = ui.small_button("?").on_hover_text("How to type");
        egui::Popup::menu(&help)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_max_width(320.0);
                ui.strong("Type in English");
                egui::Grid::new("phonetic_examples")
                    .num_columns(2)
                    .spacing([16.0, 2.0])
                    .show(ui, |ui| {
                        for (latin, script) in HELP {
                            ui.monospace(*latin);
                            ui.label(*script);
                            ui.end_row();
                        }
                    });
                ui.separator();
                for rule in RULES {
                    ui.label(egui::RichText::new(*rule).small());
                }
            });
    });
    on
}

/// Call after showing a text field: while `typing`, converts the Latin word before the
/// cursor when a delimiter was just typed. `before` is the text's char count before the
/// field was shown. Returns the response and the Latin word still being typed, for
/// [`hint`].
pub(super) fn after_edit(
    ui: &egui::Ui,
    typing: bool,
    before: usize,
    output: egui::text_edit::TextEditOutput,
    text: &mut String,
) -> (egui::Response, Option<String>) {
    let mut response = output.response.response;
    if !typing {
        return (response, None);
    }
    let cursor = output.cursor_range.map(|range| range.primary.index.0);
    if response.changed() && text.chars().count() == before + 1 {
        if let Some((converted, at)) = cursor.and_then(|at| commit_before_cursor(text, at)) {
            *text = converted;
            let mut state = output.state;
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(
                    egui::text::CCursor::new(at),
                )));
            state.store(ui.ctx(), response.id);
            response.mark_changed();
            return (response, None);
        }
    }
    let word = response
        .has_focus()
        .then(|| cursor.and_then(|at| pending_word(text, at)))
        .flatten();
    (response, word)
}

/// One line under a "Type in English" field: the word being typed and what it becomes.
pub(super) fn hint(ui: &mut egui::Ui, word: Option<&str>) {
    match word {
        Some(word) => ui.label(
            egui::RichText::new(format!("{word} → {}", to_malayalam(word)))
                .color(egui::Color32::from_gray(0xa1)),
        ),
        None => ui.weak("Type in English letters. Space converts the word."),
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &str) -> Option<(String, usize)> {
        commit_before_cursor(text, text.chars().count())
    }

    #[test]
    fn space_converts_the_word_before_it() {
        assert_eq!(typed("yeshu "), Some(("യേശു ".into(), 5)));
        assert_eq!(typed("യേശു daivam,"), Some(("യേശു ദൈവം,".into(), 10)));
        assert_eq!(typed("sthothram\n"), Some(("സ്തോത്രം\n".into(), 9)));
    }

    #[test]
    fn nothing_happens_mid_word_or_after_digits() {
        assert_eq!(typed("yesh"), None);
        assert_eq!(typed("123 "), None);
        assert_eq!(typed(""), None);
        assert_eq!(typed("യേശു "), None);
    }

    #[test]
    fn converts_mid_text_and_keeps_the_cursor_after_the_delimiter() {
        let text = "ente  യേശു";
        // The space at index 4 was just typed.
        let (out, cursor) = commit_before_cursor(text, 5).unwrap();
        assert_eq!(out, "എന്റെ  യേശു");
        assert_eq!(out.chars().nth(cursor - 1), Some(' '));
        assert_eq!(cursor, 6);
    }

    #[test]
    fn section_labels_stay_in_english() {
        assert_eq!(typed("Verse "), None);
        assert_eq!(typed("Chorus\n"), None);
        assert_eq!(typed("[Pre "), None);
        assert_eq!(
            typed("[Verse 1]\nyeshu "),
            Some(("[Verse 1]\nയേശു ".into(), 15))
        );
    }

    #[test]
    fn pending_word_is_the_latin_before_the_cursor() {
        assert_eq!(pending_word("യേശു kart", 9), Some("kart".into()));
        assert_eq!(pending_word("യേശു ", 5), None);
        assert_eq!(pending_word("abc", 99), Some("abc".into()));
    }

    #[test]
    fn convert_all_skips_label_lines() {
        assert_eq!(
            convert_all("[Verse 1]\nyeshu daivam\n\nChorus\nkrupa"),
            "[Verse 1]\nയേശു ദൈവം\n\nChorus\nകൃപ"
        );
    }

    #[test]
    fn help_examples_are_what_typing_gives() {
        for (latin, script) in HELP {
            assert_eq!(canticle_model::malayalam::to_malayalam(latin), *script);
        }
        for (latin, script) in [
            ("kaNNu", "കണ്ണു"),
            ("Thiru", "തിരു"),
            ("Nanni", "നന്നി"),
            ("avan_", "അവന്"),
            ("sun_daram", "സുന്ദരം"),
            ("saMgeetham", "സംഗീതം"),
        ] {
            assert!(RULES
                .iter()
                .any(|rule| rule.contains(&format!("{latin} → {script}"))));
            assert_eq!(canticle_model::malayalam::to_malayalam(latin), script);
        }
    }
}
