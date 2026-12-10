//! Task #08: inline rich-text editing semantics, ported field-for-field from the real
//! app's `src/frontend/components/edit/scripts/textStyle.ts` (`addStyle`, `combine`,
//! `addStyleString`) plus plain insert/delete logic the DOM's `contentEditable` handles
//! implicitly in the real app and has no direct JS counterpart to port. Deliberately
//! UI-framework-agnostic (no egui) so it's unit-testable against the exact JS semantics
//! without a GUI harness.
//!
//! Positions are char counts (not byte offsets) into a line's plain concatenated text,
//! matching how the real app measures `text.length` on decoded strings.

use crate::{Item, Line, TextRun};

/// One line's selection range, or `None` if that line has no selection - mirrors the real
/// app's `selection: { start: number; end: number }[]` sparse-by-line array.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineSelection {
    pub start: usize,
    pub end: usize,
}

/// A style change to apply to a selection: either a single CSS declaration merged into
/// each affected run's existing style string (`addStyleString`'s `[key, value]` form,
/// `value: None` removes the declaration), or a full style-string replacement (the plain
/// `string` form `addStyle` also accepts).
pub enum StyleChange<'a> {
    KeyValue {
        key: &'a str,
        value: Option<&'a str>,
    },
    Replace(&'a str),
}

/// Port of `addStyleString`: removes any existing declaration for `key` and appends the
/// new one (unless `value` is `None`, which just removes it - a style toggle-off). `font`
/// and `font-family` get special ordering so a `font` shorthand doesn't get overridden by
/// a stale `font-family` declaration placed after it.
pub fn add_style_string(old_style: &str, key: &str, value: Option<&str>) -> String {
    if old_style.is_empty() {
        return match value {
            Some(v) => format!("{key}:{v};"),
            None => String::new(),
        };
    }

    let mut decls: Vec<String> = old_style.split(';').map(str::to_string).collect();
    if decls.last().is_some_and(String::is_empty) {
        decls.pop();
    }
    decls.retain(|d| d.split(':').next().map(str::trim) != Some(key) && !d.is_empty());

    if key == "font-family" {
        decls.retain(|d| !d.contains("font:"));
    }

    if key == "font" {
        if let Some(v) = value {
            decls.insert(0, format!("{key}:{v}"));
        }
        if let Some(pos) = decls.iter().position(|d| d.contains("font-family")) {
            let moved = decls.remove(pos);
            decls.insert(0, moved);
        }
    } else if let Some(v) = value {
        decls.push(format!("{key}:{v}"));
    }

    let mut joined = decls.join(";");
    if !joined.ends_with(';') {
        joined.push(';');
    }
    joined
}

/// Port of `combine`: merges adjacent runs in a line that carry the identical style
/// string (ignoring whitespace/trailing-semicolon differences, as the original does).
pub fn combine_line(line: &mut Line) {
    let normalize = |s: &str| s.replace(' ', "").replace(';', "");
    let mut i = 0;
    while i + 1 < line.text.len() {
        if normalize(&line.text[i].style) == normalize(&line.text[i + 1].style) {
            let next_value = line.text[i + 1].value.clone();
            line.text[i].value.push_str(&next_value);
            line.text.remove(i + 1);
        } else {
            i += 1;
        }
    }
}

/// Port of `addStyle` + `combine`: splits each selected line's runs at the selection
/// boundaries and applies `change` to the slice inside `[selection.start, selection.end)`,
/// leaving untouched runs (including whole lines with no selection) exactly as they were.
pub fn apply_style_to_selection(
    item: &mut Item,
    selection: &[Option<LineSelection>],
    change: &StyleChange,
) {
    let Some(lines) = item.lines.as_mut() else {
        return;
    };

    for (i, line) in lines.iter_mut().enumerate() {
        let Some(sel) = selection.get(i).copied().flatten() else {
            continue;
        };

        let mut new_text: Vec<TextRun> = Vec::new();
        let mut pos = 0usize;
        for run in &line.text {
            let value: Vec<char> = run.value.chars().collect();
            let length = value.len();

            let mut from = 0usize;
            let mut to = length;
            if pos < sel.start && pos + length > sel.start {
                from = sel.start - pos;
            }
            if pos < sel.end && pos + length > sel.end {
                to = sel.end - pos;
            }

            let overlaps = (pos < sel.start && pos + length > sel.start)
                || (pos < sel.end && pos + length > sel.end)
                || (pos >= sel.start && pos + length <= sel.end);

            if overlaps {
                if from > 0 {
                    new_text.push(TextRun {
                        value: value[..from].iter().collect(),
                        style: run.style.clone(),
                        custom_type: run.custom_type.clone(),
                        source_dynamic_key: run.source_dynamic_key.clone(),
                    });
                }
                if (to > from || length == 0) && to <= length {
                    let new_style = match change {
                        StyleChange::KeyValue { key, value } => {
                            add_style_string(&run.style, key, *value)
                        }
                        StyleChange::Replace(s) => s.to_string(),
                    };
                    new_text.push(TextRun {
                        value: value[from..to].iter().collect(),
                        style: new_style,
                        custom_type: run.custom_type.clone(),
                        source_dynamic_key: run.source_dynamic_key.clone(),
                    });
                }
                if to < length {
                    new_text.push(TextRun {
                        value: value[to..].iter().collect(),
                        style: run.style.clone(),
                        custom_type: run.custom_type.clone(),
                        source_dynamic_key: run.source_dynamic_key.clone(),
                    });
                }
            } else {
                new_text.push(run.clone());
            }

            pos += length;
        }

        if new_text.is_empty() {
            if let Some(first) = line.text.first() {
                new_text.push(first.clone());
            }
        }

        line.text = new_text;
        combine_line(line);
    }
}

/// Finds the char length of a line's plain concatenated text.
pub fn line_text_len(line: &Line) -> usize {
    line.text.iter().map(|r| r.value.chars().count()).sum()
}

/// Inserts `text` at char position `pos` within a line, splitting the run it lands in.
/// Typed text inherits the style of the run immediately before the cursor (matching the
/// real contentEditable's natural behavior of continuing the preceding run's formatting),
/// falling back to the following run's style, then an empty style for a wholly empty line.
pub fn insert_text(line: &mut Line, pos: usize, text: &str) {
    if text.is_empty() {
        return;
    }

    let mut cursor = 0usize;
    for i in 0..line.text.len() {
        let len = line.text[i].value.chars().count();
        if pos >= cursor && pos <= cursor + len {
            let offset = pos - cursor;
            let chars: Vec<char> = line.text[i].value.chars().collect();
            let mut new_value: String = chars[..offset].iter().collect();
            new_value.push_str(text);
            new_value.extend(chars[offset..].iter());
            line.text[i].value = new_value;
            return;
        }
        cursor += len;
    }

    // position is past the end of every run (or the line has no runs at all)
    if let Some(last) = line.text.last_mut() {
        last.value.push_str(text);
    } else {
        line.text.push(TextRun {
            value: text.to_string(),
            style: String::new(),
            custom_type: None,
            source_dynamic_key: None,
        });
    }
}

/// Deletes the char range `[start, end)` from a line, splitting/trimming the runs it
/// overlaps and dropping any run left fully empty - the insert-side counterpart to
/// `apply_style_to_selection`'s splitting, but removing rather than restyling the slice.
pub fn delete_range(line: &mut Line, start: usize, end: usize) {
    if end <= start {
        return;
    }

    let mut new_text: Vec<TextRun> = Vec::new();
    let mut pos = 0usize;
    for run in &line.text {
        let value: Vec<char> = run.value.chars().collect();
        let length = value.len();
        let run_start = pos;
        let run_end = pos + length;
        pos += length;

        let cut_from = start.max(run_start) - run_start;
        let cut_to = end.min(run_end) - run_start;

        if cut_from >= cut_to || cut_to > length {
            // no overlap with the deleted range
            new_text.push(run.clone());
            continue;
        }

        let kept: String = value[..cut_from]
            .iter()
            .chain(value[cut_to..].iter())
            .collect();
        if !kept.is_empty() {
            new_text.push(TextRun {
                value: kept,
                style: run.style.clone(),
                custom_type: run.custom_type.clone(),
                source_dynamic_key: run.source_dynamic_key.clone(),
            });
        }
    }

    if new_text.is_empty() {
        if let Some(first) = line.text.first() {
            new_text.push(TextRun {
                value: String::new(),
                style: first.style.clone(),
                custom_type: None,
                source_dynamic_key: None,
            });
        }
    }

    line.text = new_text;
    combine_line(line);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ItemType;

    fn run(value: &str, style: &str) -> TextRun {
        TextRun {
            value: value.to_string(),
            style: style.to_string(),
            custom_type: None,
            source_dynamic_key: None,
        }
    }

    fn line(runs: Vec<TextRun>) -> Line {
        Line {
            align: String::new(),
            text: runs,
            chords: None,
        }
    }

    fn item_with_lines(lines: Vec<Line>) -> Item {
        Item {
            id: None,
            link_id: None,
            lines: Some(lines),
            list: None,
            text_fit: None,
            auto_font_size: None,
            style: String::new(),
            align: None,
            special_style: None,
            media: None,
            cropping: None,
            item_type: Some(ItemType::Text),
            decoration: None,
            src: None,
            fit: None,
            filter: None,
            flipped: None,
            flipped_y: None,
            blend: None,
            muted: None,
            media_loop: None,
            volume: None,
            speed: None,
            from_time: None,
            to_time: None,
            bindings: None,
            actions: None,
            click_reveal: None,
            line_reveal: None,
            from_template: None,
            conditions: None,
            extra: Default::default(),
        }
    }

    #[test]
    fn add_style_string_appends_new_declaration() {
        assert_eq!(
            add_style_string("", "color", Some("#ff0000")),
            "color:#ff0000;"
        );
        assert_eq!(
            add_style_string("font-size:24px;", "color", Some("#ff0000")),
            "font-size:24px;color:#ff0000;"
        );
    }

    #[test]
    fn add_style_string_replaces_existing_declaration_for_same_key() {
        let out = add_style_string("font-size:24px;color:#ff0000;", "color", Some("#00ff00"));
        assert_eq!(out, "font-size:24px;color:#00ff00;");
    }

    #[test]
    fn add_style_string_removes_declaration_when_value_is_none() {
        let out = add_style_string("font-size:24px;color:#ff0000;", "color", None);
        assert_eq!(out, "font-size:24px;");
    }

    #[test]
    fn add_style_string_font_family_change_drops_font_shorthand() {
        let out = add_style_string("font:bold 16px Arial;", "font-family", Some("Georgia"));
        assert!(!out.contains("font:"));
        assert!(out.contains("font-family:Georgia"));
    }

    #[test]
    fn combine_merges_adjacent_runs_with_identical_style() {
        let mut l = line(vec![
            run("foo", "color:red;"),
            run("bar", "color:red;"),
            run("baz", "color:blue;"),
        ]);
        combine_line(&mut l);
        assert_eq!(l.text.len(), 2);
        assert_eq!(l.text[0].value, "foobar");
        assert_eq!(l.text[1].value, "baz");
    }

    #[test]
    fn combine_ignores_whitespace_and_trailing_semicolon_differences() {
        let mut l = line(vec![run("foo", "color: red"), run("bar", "color:red;")]);
        combine_line(&mut l);
        assert_eq!(l.text.len(), 1);
        assert_eq!(l.text[0].value, "foobar");
    }

    #[test]
    fn apply_style_splits_run_at_partial_selection_and_restyles_only_the_middle() {
        // "Hello world" (11 chars), select "lo wo" = [3, 8)
        let mut item = item_with_lines(vec![line(vec![run("Hello world", "")])]);
        apply_style_to_selection(
            &mut item,
            &[Some(LineSelection { start: 3, end: 8 })],
            &StyleChange::KeyValue {
                key: "font-weight",
                value: Some("bold"),
            },
        );

        let text = &item.lines.as_ref().unwrap()[0].text;
        assert_eq!(text.len(), 3);
        assert_eq!(text[0].value, "Hel");
        assert_eq!(text[0].style, "");
        assert_eq!(text[1].value, "lo wo");
        assert_eq!(text[1].style, "font-weight:bold;");
        assert_eq!(text[2].value, "rld");
        assert_eq!(text[2].style, "");
    }

    #[test]
    fn apply_style_across_an_existing_run_boundary_splits_both_runs() {
        // "Hallelujah, " (len 12) + "praise" -> select [8, 14), spanning the tail of run 0
        // ("ah, ") and the head of run 1 ("pr"); each side keeps its own original style
        // merged with the new declaration, so they stay distinct runs (no combine merge)
        let mut item = item_with_lines(vec![line(vec![
            run("Hallelujah, ", "color:red;"),
            run("praise", ""),
        ])]);
        apply_style_to_selection(
            &mut item,
            &[Some(LineSelection { start: 8, end: 14 })],
            &StyleChange::KeyValue {
                key: "text-decoration",
                value: Some("underline"),
            },
        );

        let text = &item.lines.as_ref().unwrap()[0].text;
        assert_eq!(
            text.iter().map(|t| t.value.clone()).collect::<Vec<_>>(),
            vec!["Halleluj", "ah, ", "pr", "aise"]
        );
        assert_eq!(text[1].style, "color:red;text-decoration:underline;");
        assert_eq!(text[2].style, "text-decoration:underline;");
        assert_eq!(text[3].style, "");
    }

    #[test]
    fn apply_style_whole_run_selected_leaves_split_boundaries_untouched() {
        let mut item = item_with_lines(vec![line(vec![
            run("abc", "color:red;"),
            run("def", "color:red;"),
        ])]);
        apply_style_to_selection(
            &mut item,
            &[Some(LineSelection { start: 0, end: 3 })],
            &StyleChange::KeyValue {
                key: "font-weight",
                value: Some("bold"),
            },
        );
        let text = &item.lines.as_ref().unwrap()[0].text;
        // run 0 gets bold added, then combine() tries to merge - styles now differ (bold
        // vs not), so no merge happens; run 1 ("def") is untouched
        assert_eq!(text[0].value, "abc");
        assert_eq!(text[0].style, "color:red;font-weight:bold;");
        assert_eq!(text[1].value, "def");
        assert_eq!(text[1].style, "color:red;");
    }

    #[test]
    fn apply_style_then_combine_merges_when_the_whole_line_ends_up_the_same_style() {
        let mut item = item_with_lines(vec![line(vec![run("abc", ""), run("def", "")])]);
        apply_style_to_selection(
            &mut item,
            &[Some(LineSelection { start: 0, end: 6 })],
            &StyleChange::KeyValue {
                key: "font-weight",
                value: Some("bold"),
            },
        );
        let text = &item.lines.as_ref().unwrap()[0].text;
        assert_eq!(text.len(), 1);
        assert_eq!(text[0].value, "abcdef");
        assert_eq!(text[0].style, "font-weight:bold;");
    }

    #[test]
    fn unselected_lines_are_left_completely_untouched() {
        let mut item = item_with_lines(vec![
            line(vec![run("line one", "")]),
            line(vec![run("line two", "")]),
        ]);
        apply_style_to_selection(
            &mut item,
            &[Some(LineSelection { start: 0, end: 4 }), None],
            &StyleChange::KeyValue {
                key: "color",
                value: Some("#ff0000"),
            },
        );
        let lines = item.lines.as_ref().unwrap();
        assert_eq!(lines[1].text[0].value, "line two");
        assert_eq!(lines[1].text[0].style, "");
    }

    #[test]
    fn insert_text_splits_the_run_it_lands_in() {
        let mut l = line(vec![run("Hello world", "color:red;")]);
        insert_text(&mut l, 5, ",");
        assert_eq!(l.text[0].value, "Hello, world");
        assert_eq!(l.text.len(), 1);
    }

    #[test]
    fn insert_text_at_very_end_appends_to_last_run() {
        let mut l = line(vec![run("abc", ""), run("def", "")]);
        insert_text(&mut l, 6, "!");
        assert_eq!(l.text[1].value, "def!");
    }

    #[test]
    fn insert_text_into_empty_line_creates_a_run() {
        let mut l = line(vec![]);
        insert_text(&mut l, 0, "hi");
        assert_eq!(l.text.len(), 1);
        assert_eq!(l.text[0].value, "hi");
    }

    #[test]
    fn delete_range_removes_middle_slice_spanning_two_runs() {
        // "abc" + "def" -> delete [2, 4) = "cd"
        let mut l = line(vec![run("abc", "color:red;"), run("def", "color:blue;")]);
        delete_range(&mut l, 2, 4);
        assert_eq!(
            l.text.iter().map(|t| t.value.clone()).collect::<Vec<_>>(),
            vec!["ab", "ef"]
        );
        assert_eq!(l.text[0].style, "color:red;");
        assert_eq!(l.text[1].style, "color:blue;");
    }

    #[test]
    fn delete_range_dropping_a_run_entirely_removes_it() {
        let mut l = line(vec![
            run("abc", "color:red;"),
            run("def", "color:blue;"),
            run("ghi", "color:green;"),
        ]);
        delete_range(&mut l, 3, 6);
        assert_eq!(
            l.text.iter().map(|t| t.value.clone()).collect::<Vec<_>>(),
            vec!["abc", "ghi"]
        );
    }

    #[test]
    fn delete_range_covering_everything_leaves_one_empty_run_with_first_style() {
        let mut l = line(vec![run("abc", "color:red;"), run("def", "color:blue;")]);
        delete_range(&mut l, 0, 6);
        assert_eq!(l.text.len(), 1);
        assert_eq!(l.text[0].value, "");
        assert_eq!(l.text[0].style, "color:red;");
    }

    #[test]
    fn line_text_len_counts_chars_across_runs() {
        let l = line(vec![run("abc", ""), run("de", "")]);
        assert_eq!(line_text_len(&l), 5);
    }
}
