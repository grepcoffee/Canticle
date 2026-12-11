//! Languages on a song that already exists: read it back into line-up rows, write a
//! language into it in place, and step through Smart drafts.
//!
//! Writing never rebuilds the show. Slide ids, groups, notes, arrangements and every
//! other box stay as they are; only the language boxes on each slide change, and the
//! language boxes are re-stacked when one is added or removed.

use crate::lyric_style::LYRIC_ITEM_STYLE;
use crate::resplit::{lyric_item, original_sections, proportional_range, split_embedded_line};
use crate::{Item, Line, Show, Slide, TextRun};

use super::{
    infer_languages, item_rect, language_name, secondary_style, set_item_language, set_rect,
    set_song_languages, song_languages, stack_rects, text_language, union, AlignedRow,
    LanguageRole, PastedSection, SongLanguage, TALL_STACK_AREA,
};

/// An existing song lined up by section: one row per section of the song, with each
/// language's lines in `languages` order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SongLineUp {
    /// The song's languages, in display order (primary first).
    pub languages: Vec<SongLanguage>,
    pub rows: Vec<AlignedRow>,
    /// The slide ids that make up each row, in section order.
    sections: Vec<Vec<String>>,
    /// The main lyrics are an untagged box (an ordinary one-language song); writing a
    /// language tags it with the primary language's code.
    pub untagged: bool,
}

impl SongLineUp {
    /// Index of a language in [`Self::languages`] and each row's `lines`.
    pub fn column(&self, code: &str) -> Option<usize> {
        self.languages
            .iter()
            .position(|language| language.code == code)
    }

    /// One language's lines for every row.
    pub fn cells(&self, code: &str) -> Vec<Vec<String>> {
        let column = self.column(code);
        self.rows
            .iter()
            .map(|row| {
                column
                    .and_then(|column| row.lines.get(column))
                    .cloned()
                    .unwrap_or_default()
            })
            .collect()
    }
}

fn line_text(line: &Line) -> String {
    line.text.iter().map(|run| run.value.as_str()).collect()
}

fn item_lines(item: &Item) -> Vec<String> {
    item.lines
        .iter()
        .flatten()
        .flat_map(split_embedded_line)
        .map(|line| line_text(&line))
        .collect()
}

/// The main language's code guessed from its script, for an untagged song.
fn guess_code(text: &str) -> String {
    match super::dominant_script(text) {
        None | Some("latin") => "en".into(),
        Some(code) => code.into(),
    }
}

/// Whether each Latin box (by its order among a slide's Latin boxes) of an untagged
/// bilingual song is English, decided once for the whole song from all of that box's
/// text. Per slide, a short English line ("Hallelujah, Amen") would otherwise read as a
/// transliteration and be saved as one.
fn song_latin_english(show: &Show) -> Vec<bool> {
    let mut texts: Vec<String> = Vec::new();
    for slide in show.slides.values() {
        let mut rank = 0;
        for (item, language) in slide.items.iter().zip(infer_languages(&slide.items)) {
            if text_language(item).is_some() {
                break;
            }
            if matches!(language, Some((_, LanguageRole::Primary)) | None) {
                continue;
            }
            if texts.len() <= rank {
                texts.push(String::new());
            }
            texts[rank].push(' ');
            texts[rank].push_str(&super::item_text(item));
            rank += 1;
        }
    }
    texts
        .iter()
        .map(|text| super::looks_english(text))
        .collect()
}

/// The language boxes on a slide as (item index, code, role): the tags (or the script
/// of an untagged bilingual slide, with Latin boxes named by `latin_english`, see
/// [`song_latin_english`]); otherwise the main lyric box as `primary`.
fn slide_languages(
    slide: &Slide,
    primary: &str,
    latin_english: &[bool],
) -> Vec<(usize, String, LanguageRole)> {
    let tagged = slide.items.iter().any(|item| text_language(item).is_some());
    let mut inferred: Vec<_> = infer_languages(&slide.items)
        .into_iter()
        .enumerate()
        .filter_map(|(index, language)| language.map(|(code, role)| (index, code, role)))
        .collect();
    if !tagged {
        let main = inferred
            .iter()
            .find(|(.., role)| *role == LanguageRole::Primary)
            .map(|(_, code, _)| code.clone());
        let mut rank = 0;
        for (_, code, role) in &mut inferred {
            if *role == LanguageRole::Primary {
                continue;
            }
            if let (Some(&english), Some(main)) = (latin_english.get(rank), &main) {
                (*code, *role) = if english {
                    ("en".to_owned(), LanguageRole::Translation)
                } else {
                    (format!("{main}-Latn"), LanguageRole::Transliteration)
                };
            }
            rank += 1;
        }
    }
    if !inferred.is_empty() {
        return inferred;
    }
    lyric_item(slide)
        .map(|(index, _)| vec![(index, primary.to_owned(), LanguageRole::Primary)])
        .unwrap_or_default()
}

fn display_name(code: &str, role: LanguageRole) -> String {
    match (role, code.strip_suffix("-Latn")) {
        (LanguageRole::Transliteration, Some(base)) => {
            format!("{} (transliteration)", language_name(base))
        }
        _ => language_name(code).to_owned(),
    }
}

fn row_label(slide: &Slide, number: usize) -> String {
    if let Some(group) = slide
        .group
        .as_deref()
        .filter(|group| !group.trim().is_empty())
    {
        return group.to_owned();
    }
    match slide.global_group.as_deref() {
        Some(group) if !group.is_empty() => {
            let group = group.replace('_', "-");
            let mut chars = group.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        }
        _ => format!("Section {number}"),
    }
}

/// Read a song back into line-up rows: one row per section (a group of slides), each
/// language's lines joined across the section's slides. Sections without lyrics are
/// left out. `None` when the song has no lyrics.
pub fn song_lineup(show: &Show) -> Option<SongLineUp> {
    let mut languages = song_languages(show);
    let primary = languages
        .iter()
        .find(|language| language.role == LanguageRole::Primary)
        .map(|language| language.code.clone());
    let guess = primary.clone().unwrap_or_else(|| {
        let text = show
            .slides
            .values()
            .filter_map(|slide| lyric_item(slide).map(|(index, _)| &slide.items[index]))
            .map(|item| item_lines(item).join(" "))
            .collect::<Vec<_>>()
            .join(" ");
        guess_code(&text)
    });

    let latin_english = song_latin_english(show);
    let mut untagged = false;
    let mut found: Vec<Vec<(String, LanguageRole, Vec<String>)>> = Vec::new();
    let mut sections = Vec::new();
    for ids in original_sections(show) {
        let ids: Vec<_> = ids
            .into_iter()
            .filter(|id| show.slides.contains_key(*id))
            .collect();
        let mut columns: Vec<(String, LanguageRole, Vec<String>)> = Vec::new();
        for id in &ids {
            let slide = &show.slides[*id];
            for (index, code, role) in slide_languages(slide, &guess, &latin_english) {
                untagged |= text_language(&slide.items[index]).is_none();
                let lines = item_lines(&slide.items[index]);
                match columns.iter_mut().find(|(known, ..)| *known == code) {
                    Some((.., existing)) => existing.extend(lines),
                    None => columns.push((code, role, lines)),
                }
            }
        }
        if columns.iter().all(|(.., lines)| lines.is_empty()) {
            continue;
        }
        for (code, role, _) in &columns {
            if !languages.iter().any(|language| &language.code == code) {
                languages.push(SongLanguage {
                    code: code.clone(),
                    name: display_name(code, *role),
                    role: *role,
                    draft: false,
                    reviewed: Vec::new(),
                });
            }
        }
        sections.push(ids.into_iter().map(str::to_owned).collect::<Vec<_>>());
        found.push(columns);
    }
    if sections.is_empty() {
        return None;
    }
    languages.sort_by_key(|language| language.role.display_order());
    let rows = found
        .into_iter()
        .zip(&sections)
        .enumerate()
        .map(|(number, (columns, ids))| AlignedRow {
            label: row_label(&show.slides[&ids[0]], number + 1),
            lines: languages
                .iter()
                .map(|language| {
                    columns
                        .iter()
                        .find(|(code, ..)| *code == language.code)
                        .map(|(.., lines)| lines.clone())
                        .unwrap_or_default()
                })
                .collect(),
        })
        .collect();
    Some(SongLineUp {
        languages,
        rows,
        sections,
        untagged,
    })
}

fn normalized_label(label: &str) -> String {
    label
        .trim()
        .trim_end_matches(':')
        .trim()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Line pasted sections up against a song's existing rows. A pasted section whose
/// label matches a row's label goes to the next row with that label still empty (so a
/// second pasted chorus fills the second Chorus row; a repeat with no such row left is
/// skipped); other sections fill the next empty row after the last one filled. A label
/// pasted once fills every row with that label (a chorus sung twice). Lines left over
/// when the rows run out go on the last row.
pub fn align_to_rows(rows: &[AlignedRow], pasted: &[PastedSection]) -> Vec<Vec<String>> {
    let mut cells = vec![Vec::new(); rows.len()];
    if rows.is_empty() {
        return cells;
    }
    let labels: Vec<_> = rows
        .iter()
        .map(|row| normalized_label(&row.label))
        .collect();
    let mut filled = vec![false; rows.len()];
    // The first pasted section for each matched label, to repeat on rows left empty.
    let mut by_label: Vec<(String, usize)> = Vec::new();
    let mut cursor = 0;
    for (number, section) in pasted.iter().enumerate() {
        let label = normalized_label(&section.label);
        if labels.contains(&label) {
            if !by_label.iter().any(|(known, _)| *known == label) {
                by_label.push((label.clone(), number));
            }
            if let Some(index) =
                (0..rows.len()).find(|&index| labels[index] == label && !filled[index])
            {
                cells[index].clone_from(&section.lines);
                filled[index] = true;
                cursor = index + 1;
            }
            continue;
        }
        match (cursor..rows.len()).find(|&index| !filled[index]) {
            Some(index) => {
                cells[index].clone_from(&section.lines);
                filled[index] = true;
                cursor = index + 1;
            }
            None => cells
                .last_mut()
                .expect("rows is not empty")
                .extend(section.lines.iter().cloned()),
        }
    }
    for (label, number) in by_label {
        for index in 0..rows.len() {
            if labels[index] == label && !filled[index] {
                cells[index].clone_from(&pasted[number].lines);
                filled[index] = true;
            }
        }
    }
    cells
}

fn styled_line(text: &str, template: Option<&Line>, run_style: Option<&str>) -> Line {
    let run = template.and_then(|line| line.text.first());
    Line {
        align: template.map(|line| line.align.clone()).unwrap_or_default(),
        text: vec![TextRun {
            value: text.to_owned(),
            style: run_style
                .map(str::to_owned)
                .or_else(|| run.map(|run| run.style.clone()))
                .unwrap_or_default(),
            custom_type: None,
            source_dynamic_key: None,
        }],
        chords: None,
    }
}

/// Re-stack the language boxes on a slide inside the area they cover together (plus
/// `removed`, the place of a box just taken off).
fn restack(slide: &mut Slide, removed: Option<(f32, f32, f32, f32)>) {
    let tagged: Vec<usize> = (0..slide.items.len())
        .filter(|&index| text_language(&slide.items[index]).is_some())
        .collect();
    let Some(rects) = tagged
        .iter()
        .map(|&index| item_rect(&slide.items[index].style))
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    let Some(mut area) = union(rects.into_iter().chain(removed)) else {
        return;
    };
    if tagged.len() >= 3 && Some(area) == item_rect(LYRIC_ITEM_STYLE) {
        area = TALL_STACK_AREA;
    }
    let roles: Vec<_> = tagged
        .iter()
        .map(|&index| super::item_role(&slide.items[index]))
        .collect();
    for (&index, rect) in tagged.iter().zip(stack_rects(area, &roles)) {
        set_rect(&mut slide.items[index], rect);
    }
}

/// Put `lines` for `language` on a slide: replace the lines of its existing box
/// (keeping that box's place and styling), add a box styled from the main language, or
/// remove the box when there are no lines.
fn place(slide: &mut Slide, language: &SongLanguage, lines: &[String]) {
    let existing = slide
        .items
        .iter()
        .position(|item| text_language(item) == Some(language.code.as_str()));
    if lines.is_empty() {
        if let Some(index) = existing {
            let removed = slide.items.remove(index);
            restack(slide, item_rect(&removed.style));
        }
        return;
    }
    if let Some(index) = existing {
        let item = &mut slide.items[index];
        let old = item.lines.clone().unwrap_or_default();
        // Lines whose text is unchanged stay exactly as they were (runs, chords and all).
        let mut used = vec![false; old.len()];
        item.lines = Some(
            lines
                .iter()
                .enumerate()
                .map(|(at, text)| {
                    let same = (0..old.len())
                        .find(|&known| !used[known] && line_text(&old[known]) == *text);
                    match same {
                        Some(known) => {
                            used[known] = true;
                            old[known].clone()
                        }
                        None => styled_line(text, old.get(at).or(old.last()), None),
                    }
                })
                .collect(),
        );
        return;
    }
    let tagged: Vec<usize> = (0..slide.items.len())
        .filter(|&index| text_language(&slide.items[index]).is_some())
        .collect();
    let Some(&main) = tagged
        .iter()
        .find(|&&index| super::item_role(&slide.items[index]) == LanguageRole::Primary)
        .or(tagged.first())
    else {
        return;
    };
    let mut item = slide.items[main].clone();
    let template = item.lines.as_ref().and_then(|lines| lines.first()).cloned();
    let main_style = template
        .as_ref()
        .and_then(|line| line.text.first())
        .map_or_else(
            || crate::lyric_style::LYRIC_RUN_STYLE.to_owned(),
            |run| run.style.clone(),
        );
    let style = secondary_style(&main_style, language.role);
    item.lines = Some(
        lines
            .iter()
            .map(|text| styled_line(text, template.as_ref(), Some(&style)))
            .collect(),
    );
    set_item_language(&mut item, &language.code, language.role);
    let order = language.role.display_order();
    let at = tagged
        .iter()
        .rev()
        .find(|&&index| super::item_role(&slide.items[index]).display_order() <= order)
        .map_or(main, |&index| index + 1);
    slide.items.insert(at, item);
    restack(slide, None);
}

/// Write one language's lines (one entry per row of `lineup`) into the song, in place.
///
/// For each section the lines are spread over the section's slides in proportion to
/// the main language's lines on each slide, the same split [`crate::resplit`] and
/// [`super::build_song`] use, so the languages stay in step on a later reflow. A
/// language the song already has keeps its boxes and their styling; a new language gets
/// a box styled from the main language ([`secondary_style`]) and the language boxes are
/// re-stacked. An untagged main lyric box is tagged with the primary language. Slide
/// ids, groups, notes and arrangements are untouched. The song's language list gets the
/// new (or updated) language.
pub fn set_language_lines(
    show: &Show,
    lineup: &SongLineUp,
    language: &SongLanguage,
    cells: &[Vec<String>],
) -> Show {
    let latin_english = song_latin_english(show);
    let mut show = show.clone();
    let primary = lineup
        .languages
        .iter()
        .find(|language| language.role == LanguageRole::Primary)
        .or(lineup.languages.first())
        .map_or_else(|| "en".to_owned(), |language| language.code.clone());
    for (row, ids) in lineup.sections.iter().enumerate() {
        let cell = cells.get(row).map_or(&[][..], Vec::as_slice);
        let mut counts = Vec::new();
        for id in ids {
            let Some(slide) = show.slides.get_mut(id) else {
                counts.push(0);
                continue;
            };
            let found = slide_languages(slide, &primary, &latin_english);
            for (index, code, role) in &found {
                if text_language(&slide.items[*index]).is_none() {
                    set_item_language(&mut slide.items[*index], code, *role);
                }
            }
            let main = found
                .iter()
                .find(|(_, _, role)| *role == LanguageRole::Primary)
                .or(found.first());
            counts.push(main.map_or(0, |(index, ..)| item_lines(&slide.items[*index]).len()));
        }
        let current: Vec<String> = ids
            .iter()
            .filter_map(|id| show.slides.get(id))
            .flat_map(|slide| {
                slide
                    .items
                    .iter()
                    .filter(|item| text_language(item) == Some(language.code.as_str()))
                    .flat_map(item_lines)
            })
            .collect();
        if current == cell {
            // Unchanged: leave this section's boxes exactly as they are.
            continue;
        }
        let total: usize = counts.iter().sum();
        let mut start = 0;
        for (position, id) in ids.iter().enumerate() {
            // A section without main lyrics puts everything on its first slide.
            let (range, total) = if total == 0 {
                (if position == 0 { 0..1 } else { 1..1 }, 1)
            } else {
                let range = start..start + counts[position];
                start = range.end;
                (range, total)
            };
            let slice = proportional_range(&range, total, cell.len());
            if let Some(slide) = show.slides.get_mut(id) {
                place(slide, language, &cell[slice]);
            }
        }
    }
    let mut languages = lineup.languages.clone();
    match languages
        .iter_mut()
        .find(|known| known.code == language.code)
    {
        Some(known) => *known = language.clone(),
        None => languages.push(language.clone()),
    }
    languages.sort_by_key(|language| language.role.display_order());
    set_song_languages(&mut show, &languages);
    show
}

/// Mark a language as drafted by Smart (or reviewed by a person). Clearing the draft
/// also drops its saved review progress, which is only needed while it is a draft.
pub fn set_language_draft(show: &mut Show, code: &str, draft: bool) {
    let mut languages = song_languages(show);
    if let Some(language) = languages.iter_mut().find(|language| language.code == code) {
        language.draft = draft;
        if !draft {
            language.reviewed.clear();
        }
        set_song_languages(show, &languages);
    }
}

/// Save which sections of a drafted language have been accepted so far
/// ([`DraftReview::fingerprints`]). Only the song's language list changes.
pub fn set_language_review(show: &mut Show, code: &str, reviewed: &[String]) {
    let mut languages = song_languages(show);
    if let Some(language) = languages.iter_mut().find(|language| language.code == code) {
        language.reviewed = reviewed.to_vec();
        set_song_languages(show, &languages);
    }
}

/// A stable fingerprint of one section of a draft: its main lyrics and drafted lines
/// (trimmed). Editing either one changes it, so a changed section asks for review again.
/// FNV-1a, so it is the same on every build and platform.
pub fn section_fingerprint(main: &[String], draft: &[String]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for &byte in bytes {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    };
    for (part, lines) in [main, draft].into_iter().enumerate() {
        feed(&[0x1e, part as u8]);
        for line in lines.iter().map(|line| line.trim()) {
            feed(line.as_bytes());
            feed(&[0x1f]);
        }
    }
    format!("{hash:016x}")
}

/// Stepping through a Smart-drafted language one section at a time. Sections with no
/// drafted lines need no review. The draft flag may be cleared only when
/// [`Self::is_complete`]; a draft with no lines at all is never complete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftReview {
    pub reviewed: Vec<bool>,
    pub current: usize,
    /// Some section has drafted lines.
    pub has_lines: bool,
}

impl DraftReview {
    pub fn new(cells: &[Vec<String>]) -> Self {
        let reviewed: Vec<bool> = cells
            .iter()
            .map(|lines| lines.iter().all(|line| line.trim().is_empty()))
            .collect();
        let current = reviewed.iter().position(|done| !done).unwrap_or(0);
        let has_lines = reviewed.iter().any(|done| !done);
        Self {
            reviewed,
            current,
            has_lines,
        }
    }

    pub fn pending(&self) -> usize {
        self.reviewed.iter().filter(|done| !**done).count()
    }

    pub fn is_complete(&self) -> bool {
        self.has_lines && self.pending() == 0
    }

    /// The next section still to review after the current one, wrapping around.
    pub fn next_pending(&self) -> Option<usize> {
        let count = self.reviewed.len();
        (1..=count)
            .map(|offset| (self.current + offset) % count)
            .find(|&index| !self.reviewed[index])
    }

    /// Accept the current section and move to the next one still to review.
    pub fn accept(&mut self) {
        if let Some(done) = self.reviewed.get_mut(self.current) {
            *done = true;
        }
        if let Some(next) = self.next_pending() {
            self.current = next;
        }
    }

    /// Like [`Self::new`], but sections whose [`section_fingerprint`] is in `reviewed`
    /// (saved progress, [`SongLanguage::reviewed`]) start accepted. `main` holds the main
    /// lyrics of each section, in the same order as `cells`.
    pub fn resume(main: &[Vec<String>], cells: &[Vec<String>], reviewed: &[String]) -> Self {
        let mut review = Self::new(cells);
        for (index, done) in review.reviewed.iter_mut().enumerate() {
            let source = main.get(index).map_or(&[][..], Vec::as_slice);
            if !*done && reviewed.contains(&section_fingerprint(source, &cells[index])) {
                *done = true;
            }
        }
        review.current = review.reviewed.iter().position(|done| !done).unwrap_or(0);
        review
    }

    /// The progress to save: a [`section_fingerprint`] for each accepted section that has
    /// drafted lines, in section order, without repeats.
    pub fn fingerprints(&self, main: &[Vec<String>], cells: &[Vec<String>]) -> Vec<String> {
        let mut saved = Vec::new();
        for (index, lines) in cells.iter().enumerate() {
            if !self.reviewed.get(index).copied().unwrap_or(false)
                || lines.iter().all(|line| line.trim().is_empty())
            {
                continue;
            }
            let source = main.get(index).map_or(&[][..], Vec::as_slice);
            let fingerprint = section_fingerprint(source, lines);
            if !saved.contains(&fingerprint) {
                saved.push(fingerprint);
            }
        }
        saved
    }

    pub fn accept_all(&mut self) {
        self.reviewed.iter_mut().for_each(|done| *done = true);
    }

    /// Move to the previous (`-1`) or next (`1`) section, stopping at the ends.
    pub fn step(&mut self, delta: isize) {
        let last = self.reviewed.len().saturating_sub(1);
        self.current = self.current.saturating_add_signed(delta).min(last);
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        align, build_song, item_language, item_role, parse_sections, LANGUAGE_KEY,
        SHOW_LANGUAGES_KEY,
    };
    use super::*;
    use crate::resplit::{resplit_song, LyricSplit};

    fn language(code: &str, role: LanguageRole, draft: bool) -> SongLanguage {
        SongLanguage {
            code: code.into(),
            name: display_name(code, role),
            role,
            draft,
            reviewed: Vec::new(),
        }
    }

    const GRACE: &str = "[Verse 1]\nAmazing grace! How sweet the sound\nThat saved a wretch like me!\nI once was lost, but now am found;\nWas blind, but now I see.\n\n[Verse 2]\n'Twas grace that taught my heart to fear,\nAnd grace my fears relieved;";
    const GRACIA: &str = "[Verse 1]\n¡Sublime gracia del Señor,\nque a mí, pecador, salvó!\nFui ciego mas hoy veo yo,\nperdido y Él me halló.\n\n[Verse 2]\nSu gracia me enseñó a temer,\nmis dudas ahuyentó;";

    fn english_song() -> Show {
        let rows = align(&[parse_sections(GRACE)]);
        let mut show = build_song(
            "Amazing Grace",
            &[language("en", LanguageRole::Primary, false)],
            &rows,
            LyricSplit::Fixed(2),
        );
        // An ordinary song: untagged, with notes and a custom box we must keep.
        for slide in show.slides.values_mut() {
            for item in &mut slide.items {
                item.extra.remove(LANGUAGE_KEY);
                item.extra.remove(super::super::LANGUAGE_ROLE_KEY);
            }
        }
        set_song_languages(&mut show, &[]);
        let first = show.layouts["default"].slides[0].id.clone();
        let slide = show.slides.get_mut(&first).unwrap();
        slide.notes = "Slow start".into();
        slide.items[0].lines.as_mut().unwrap()[0].text[0].style =
            "font-size:80px;color:#EEEEEE;".into();
        show
    }

    #[test]
    fn reads_an_ordinary_song_back_into_rows() {
        let show = english_song();
        let lineup = song_lineup(&show).unwrap();
        assert!(lineup.untagged);
        assert_eq!(lineup.languages.len(), 1);
        assert_eq!(lineup.languages[0].code, "en");
        assert_eq!(lineup.rows.len(), 2);
        assert_eq!(lineup.rows[0].label, "Verse 1");
        assert_eq!(lineup.rows[0].lines[0].len(), 4);
        assert_eq!(lineup.rows[1].lines[0][1], "And grace my fears relieved;");
        assert_eq!(
            lineup.cells("en")[0][0],
            "Amazing grace! How sweet the sound"
        );
        assert!(lineup.cells("es").iter().all(Vec::is_empty));
    }

    #[test]
    fn adds_a_translation_in_place_and_keeps_ids_groups_notes_and_styling() {
        let show = english_song();
        let lineup = song_lineup(&show).unwrap();
        let spanish = language("es", LanguageRole::Translation, true);
        let cells = align_to_rows(&lineup.rows, &parse_sections(GRACIA));
        let updated = set_language_lines(&show, &lineup, &spanish, &cells);

        let mut before: Vec<_> = show.slides.keys().collect();
        let mut after: Vec<_> = updated.slides.keys().collect();
        before.sort();
        after.sort();
        assert_eq!(before, after);
        assert_eq!(show.layouts, updated.layouts);
        let entries = &updated.layouts["default"].slides;
        let first = &updated.slides[&entries[0].id];
        assert_eq!(first.notes, "Slow start");
        assert_eq!(first.group.as_deref(), Some("Verse 1"));
        assert_eq!(first.items.len(), 2);
        assert_eq!(item_language(&first.items[0]), Some("en"));
        assert_eq!(item_role(&first.items[0]), LanguageRole::Primary);
        assert_eq!(item_language(&first.items[1]), Some("es"));
        // The main language's run style is untouched; the translation derives from it.
        assert_eq!(
            first.items[0].lines.as_ref().unwrap()[0].text[0].style,
            "font-size:80px;color:#EEEEEE;"
        );
        let translation_style = &first.items[1].lines.as_ref().unwrap()[0].text[0].style;
        assert!(translation_style.contains("font-size:72px"));
        assert!(translation_style.contains("#FFD966"));
        // Two lines of Spanish per two-line English slide, stacked below.
        let lines = |item: &Item| item_lines(item);
        assert_eq!(
            lines(&first.items[1]),
            ["¡Sublime gracia del Señor,", "que a mí, pecador, salvó!"]
        );
        let second = &updated.slides[&entries[1].id];
        assert_eq!(
            lines(&second.items[1]),
            ["Fui ciego mas hoy veo yo,", "perdido y Él me halló."]
        );
        let primary = item_rect(&first.items[0].style).unwrap();
        let translation = item_rect(&first.items[1].style).unwrap();
        assert!(primary.1 + primary.3 < translation.1);
        let languages = song_languages(&updated);
        assert_eq!(
            languages
                .iter()
                .map(|l| (l.code.as_str(), l.draft))
                .collect::<Vec<_>>(),
            [("en", false), ("es", true)]
        );

        // Reflowing keeps the languages in step.
        let reflowed = resplit_song(&updated, LyricSplit::Fixed(1)).show;
        let slides: Vec<_> = reflowed.layouts["default"]
            .slides
            .iter()
            .map(|entry| &reflowed.slides[&entry.id])
            .collect();
        assert_eq!(slides.len(), 6);
        assert_eq!(lines(&slides[1].items[0]), ["That saved a wretch like me!"]);
        assert_eq!(lines(&slides[1].items[1]), ["que a mí, pecador, salvó!"]);
        assert_eq!(item_language(&slides[5].items[1]), Some("es"));
    }

    #[test]
    fn rewriting_a_language_keeps_its_boxes_and_removing_lines_drops_them() {
        let show = english_song();
        let lineup = song_lineup(&show).unwrap();
        let spanish = language("es", LanguageRole::Translation, true);
        let cells = align_to_rows(&lineup.rows, &parse_sections(GRACIA));
        let added = set_language_lines(&show, &lineup, &spanish, &cells);
        let entries = added.layouts["default"].slides.clone();
        let mut styled = added.clone();
        styled.slides.get_mut(&entries[0].id).unwrap().items[1]
            .style
            .push_str("background:#000;");

        let lineup = song_lineup(&styled).unwrap();
        assert!(!lineup.untagged);
        assert_eq!(lineup.column("es"), Some(1));
        let mut cells = lineup.cells("es");
        cells[0][0] = "¡Sublime gracia!".into();
        cells[1].clear();
        let reviewed = SongLanguage {
            draft: false,
            ..spanish
        };
        let updated = set_language_lines(&styled, &lineup, &reviewed, &cells);
        let first = &updated.slides[&entries[0].id];
        assert!(first.items[1].style.ends_with("background:#000;"));
        assert_eq!(item_lines(&first.items[1])[0], "¡Sublime gracia!");
        let last = &updated.slides[&entries[2].id];
        assert_eq!(last.items.len(), 1);
        assert_eq!(
            item_rect(&last.items[0].style),
            item_rect(LYRIC_ITEM_STYLE),
            "a lone language fills the lyric area again"
        );
        assert!(!song_languages(&updated)[1].draft);
    }

    #[test]
    fn aligns_pasted_sections_by_label_then_position() {
        let rows: Vec<_> = ["Verse 1", "Chorus", "Verse 2"]
            .iter()
            .map(|label| AlignedRow {
                label: (*label).into(),
                lines: vec![vec!["Holy, holy, holy!".into()]],
            })
            .collect();
        let pasted = parse_sections(
            "Chorus:\nSanto, santo, santo\n\nSanto otra vez\n\nCHORUS\nRepeated chorus\n\nExtra\nMore",
        );
        let cells = align_to_rows(&rows, &pasted);
        assert_eq!(cells[1], ["Santo, santo, santo"]);
        assert_eq!(cells[2], ["Santo otra vez", "Extra", "More"]);
        assert_eq!(cells[0], Vec::<String>::new());
        assert_eq!(
            align_to_rows(&rows[..1], &parse_sections("Uno\n\nDos")),
            [vec!["Uno".to_owned(), "Dos".to_owned()]]
        );
        assert!(align_to_rows(&[], &pasted).is_empty());
    }

    #[test]
    fn draft_review_steps_through_pending_sections() {
        let cells = vec![
            vec!["Santo, santo, santo".to_owned()],
            vec![],
            vec!["Señor omnipotente".to_owned()],
            vec!["Dios en tres personas".to_owned()],
        ];
        let mut review = DraftReview::new(&cells);
        assert_eq!(review.reviewed, [false, true, false, false]);
        assert_eq!(review.pending(), 3);
        review.accept();
        assert_eq!(review.current, 2);
        review.step(1);
        assert_eq!(review.current, 3);
        review.accept();
        assert_eq!(review.current, 2);
        assert!(!review.is_complete());
        review.accept();
        assert!(review.is_complete());
        review.step(10);
        assert_eq!(review.current, 3);
        review.step(-10);
        assert_eq!(review.current, 0);

        let mut all = DraftReview::new(&cells);
        all.accept_all();
        assert!(all.is_complete());

        let mut show = english_song();
        set_song_languages(
            &mut show,
            &[
                language("en", LanguageRole::Primary, false),
                language("es", LanguageRole::Translation, true),
            ],
        );
        set_language_draft(&mut show, "es", false);
        assert!(!song_languages(&show)[1].draft);
    }

    fn untagged(mut show: Show) -> Show {
        for slide in show.slides.values_mut() {
            for item in &mut slide.items {
                item.extra.remove(LANGUAGE_KEY);
                item.extra.remove(super::super::LANGUAGE_ROLE_KEY);
            }
        }
        set_song_languages(&mut show, &[]);
        show
    }

    const KOREAN: &str =
        "[Verse 1]\n나 같은 죄인 살리신\n주 은혜 놀라워\n\n[Ending]\n할렐루야 아멘";
    const ENGLISH: &str = "[Verse 1]\nAmazing grace! How sweet the sound\nThat saved a wretch like me!\n\n[Ending]\nHallelujah, Amen";

    fn korean_english_song() -> Show {
        let rows = align(&[parse_sections(KOREAN), parse_sections(ENGLISH)]);
        untagged(build_song(
            "Amazing Grace",
            &[
                language("ko", LanguageRole::Primary, false),
                language("en", LanguageRole::Translation, false),
            ],
            &rows,
            LyricSplit::Fixed(2),
        ))
    }

    #[test]
    fn short_english_lines_are_not_read_as_a_transliteration() {
        let show = korean_english_song();
        let lineup = song_lineup(&show).unwrap();
        let codes: Vec<_> = lineup.languages.iter().map(|l| l.code.as_str()).collect();
        assert_eq!(codes, ["ko", "en"]);
        assert_eq!(lineup.cells("en")[1], ["Hallelujah, Amen"]);

        let spanish = language("es", LanguageRole::Translation, false);
        let cells = align_to_rows(
            &lineup.rows,
            &parse_sections("[Verse 1]\nSublime gracia\n\n[Ending]\nAleluya, amén"),
        );
        let updated = set_language_lines(&show, &lineup, &spanish, &cells);
        let tags: std::collections::HashSet<_> = updated
            .slides
            .values()
            .flat_map(|slide| slide.items.iter().filter_map(item_language))
            .collect();
        assert!(!tags.contains("ko-Latn"), "{tags:?}");
        assert!(tags.contains("en") && tags.contains("es"));
    }

    #[test]
    fn hindi_transliteration_and_english_boxes_stay_three_languages() {
        let rows = align(&[
            parse_sections("पवित्र, पवित्र, पवित्र!\n\nहे प्रभु"),
            parse_sections("Pavitra, pavitra, pavitra!\n\nHe prabhu"),
            parse_sections(
                "Holy, holy, holy! Lord God Almighty!\n\nAll the saints adore Thee, my Lord",
            ),
        ]);
        let show = untagged(build_song(
            "Holy",
            &[
                language("hi", LanguageRole::Primary, false),
                language("hi-Latn", LanguageRole::Transliteration, false),
                language("en", LanguageRole::Translation, false),
            ],
            &rows,
            LyricSplit::Fixed(2),
        ));
        let lineup = song_lineup(&show).unwrap();
        let codes: Vec<_> = lineup.languages.iter().map(|l| l.code.as_str()).collect();
        assert_eq!(codes, ["hi", "hi-Latn", "en"]);
        assert_eq!(lineup.cells("hi-Latn")[1], ["He prabhu"]);
    }

    #[test]
    fn rewriting_keeps_unchanged_lines_and_sections_exactly() {
        let show = english_song();
        let lineup = song_lineup(&show).unwrap();
        let spanish = language("es", LanguageRole::Translation, true);
        let cells = align_to_rows(&lineup.rows, &parse_sections(GRACIA));
        let mut added = set_language_lines(&show, &lineup, &spanish, &cells);
        let entries = added.layouts["default"].slides.clone();
        // Hand-styled lines: italics in a second run, chords, a custom run type, and a
        // spread over the slides that differs from the proportional one.
        let first = added.slides.get_mut(&entries[0].id).unwrap();
        let line = &mut first.items[1].lines.as_mut().unwrap()[0];
        line.text[0].value = "¡Sublime gracia ".into();
        line.text.push(TextRun {
            value: "del Señor,".into(),
            style: "font-style:italic;".into(),
            custom_type: Some("emphasis".into()),
            source_dynamic_key: None,
        });
        line.chords = Some(vec![crate::item::Chords {
            id: "c1".into(),
            pos: 0,
            key: "G".into(),
        }]);
        let before = added.clone();

        let lineup = song_lineup(&added).unwrap();
        let reviewed = SongLanguage {
            draft: false,
            ..spanish.clone()
        };
        let unchanged = set_language_lines(&added, &lineup, &reviewed, &lineup.cells("es"));
        assert_eq!(
            unchanged.slides, before.slides,
            "no edits: slides untouched"
        );
        assert!(!song_languages(&unchanged)[1].draft);

        let mut cells = lineup.cells("es");
        cells[0][1] = "que a mí me salvó!".into();
        let edited = set_language_lines(&added, &lineup, &reviewed, &cells);
        let first = &edited.slides[&entries[0].id];
        assert_eq!(
            first.items[1].lines.as_ref().unwrap()[0],
            before.slides[&entries[0].id].items[1]
                .lines
                .as_ref()
                .unwrap()[0],
            "the unchanged line keeps its runs and chords"
        );
        assert_eq!(item_lines(&first.items[1])[1], "que a mí me salvó!");
        assert_eq!(edited.slides[&entries[2].id], before.slides[&entries[2].id]);
    }

    #[test]
    fn a_repeated_label_fills_each_matching_row() {
        let rows: Vec<_> = ["Chorus", "Verse 2", "Chorus"]
            .iter()
            .map(|label| AlignedRow {
                label: (*label).into(),
                lines: vec![vec!["Holy, holy, holy!".into()]],
            })
            .collect();
        let cells = align_to_rows(
            &rows,
            &parse_sections("[Chorus]\nSanto\n\n[Verse 2]\nSeñor\n\n[Chorus]\nSanto otra vez"),
        );
        assert_eq!(cells[0], ["Santo"]);
        assert_eq!(cells[1], ["Señor"]);
        assert_eq!(cells[2], ["Santo otra vez"]);
        let once = align_to_rows(
            &rows,
            &parse_sections("[Chorus]\nSanto\n\n[Verse 2]\nSeñor"),
        );
        assert_eq!(once[2], ["Santo"]);
    }

    #[test]
    fn an_empty_draft_is_never_complete() {
        let review = DraftReview::new(&[vec![], vec![" ".to_owned()]]);
        assert_eq!(review.pending(), 0);
        assert!(!review.is_complete());
    }

    fn grace_with_spanish_draft() -> Show {
        let rows = align(&[parse_sections(GRACE), parse_sections(GRACIA)]);
        build_song(
            "Amazing Grace",
            &[
                language("en", LanguageRole::Primary, false),
                language("es", LanguageRole::Translation, true),
            ],
            &rows,
            LyricSplit::Fixed(2),
        )
    }

    /// Reads a song's lined-up main and Spanish cells.
    fn main_and_spanish(show: &Show) -> (Vec<Vec<String>>, Vec<Vec<String>>) {
        let lineup = song_lineup(show).unwrap();
        (lineup.cells("en"), lineup.cells("es"))
    }

    #[test]
    fn review_progress_survives_saving_and_reloading_the_song() {
        let mut show = grace_with_spanish_draft();
        let (main, cells) = main_and_spanish(&show);
        let mut review = DraftReview::resume(&main, &cells, &[]);
        assert_eq!(review.pending(), 2);
        review.accept();
        assert_eq!(review.pending(), 1);
        let progress = review.fingerprints(&main, &cells);
        assert_eq!(progress.len(), 1);
        set_language_review(&mut show, "es", &progress);

        // Through the song file, as after a restart.
        let json = serde_json::to_string(&show).unwrap();
        assert!(json.contains("\"reviewed\""));
        let reloaded: Show = serde_json::from_str(&json).unwrap();
        let spanish = &song_languages(&reloaded)[1];
        assert!(spanish.draft);
        assert_eq!(spanish.reviewed, progress);

        let (main, cells) = main_and_spanish(&reloaded);
        let resumed = DraftReview::resume(&main, &cells, &spanish.reviewed);
        assert_eq!(resumed.reviewed, [true, false]);
        assert_eq!(
            resumed.current, 1,
            "opens on the first section still to review"
        );
        assert!(!resumed.is_complete());

        // Editing an accepted section asks for it to be reviewed again.
        let mut edited = cells.clone();
        edited[0][0] = "¡Sublime gracia!".into();
        assert_eq!(
            DraftReview::resume(&main, &edited, &spanish.reviewed).pending(),
            2
        );
        // So does a change to the main lyrics beside it.
        let mut main_edited = main.clone();
        main_edited[0][0] = "Amazing grace!".into();
        assert_eq!(
            DraftReview::resume(&main_edited, &cells, &spanish.reviewed).pending(),
            2
        );

        // Clearing the draft drops the progress; the key is then left out of the file.
        let mut done = reloaded.clone();
        set_language_draft(&mut done, "es", false);
        assert!(song_languages(&done)[1].reviewed.is_empty());
        let languages = done.extra.get(SHOW_LANGUAGES_KEY).unwrap().clone();
        assert!(languages[1].get("reviewed").is_none());
    }

    #[test]
    fn review_progress_is_optional_in_song_files() {
        // Written by an older build: no "reviewed" key.
        let older = serde_json::json!([
            {"code": "en", "name": "English", "role": "primary"},
            {"code": "es", "name": "Spanish", "role": "translation", "draft": true}
        ]);
        let languages: Vec<SongLanguage> = serde_json::from_value(older).unwrap();
        assert!(languages
            .iter()
            .all(|language| language.reviewed.is_empty()));
        assert!(languages[1].draft);
        // An older build reads newer files as before: unknown keys are ignored.
        #[derive(serde::Deserialize)]
        #[allow(dead_code)]
        struct OlderSongLanguage {
            code: String,
            name: String,
            role: LanguageRole,
            #[serde(default)]
            draft: bool,
        }
        let newer = SongLanguage {
            reviewed: vec![section_fingerprint(&["a".into()], &["b".into()])],
            ..language("es", LanguageRole::Translation, true)
        };
        let value = serde_json::to_value(&newer).unwrap();
        let read: OlderSongLanguage = serde_json::from_value(value).unwrap();
        assert!(read.draft);
        // Fingerprints are stable text, the same on every build.
        assert_eq!(
            section_fingerprint(&["Amazing grace".into()], &["Sublime gracia".into()]),
            section_fingerprint(&[" Amazing grace ".into()], &["Sublime gracia".into()])
        );
        assert_eq!(section_fingerprint(&[], &[]).len(), 16);
    }
}
