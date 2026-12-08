//! Reflow lyric slides while keeping the section order of each arrangement.

use std::collections::{HashMap, HashSet};

use crate::{Item, ItemType, Line, Show, Slide, SlideData};

pub const DEFAULT_LINES_PER_SLIDE: usize = 2;
pub const MAX_LINES_PER_SLIDE: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LyricSplit {
    Fixed(usize),
    Autoflow(usize),
    WholeSection,
}

impl LyricSplit {
    pub fn from_limit(limit: usize, autoflow: bool) -> Self {
        match (limit.min(MAX_LINES_PER_SLIDE), autoflow) {
            (0, _) => Self::WholeSection,
            (limit, false) => Self::Fixed(limit),
            (limit, true) => Self::Autoflow(limit),
        }
    }

    fn limit(self, lines: usize) -> usize {
        match self {
            Self::Fixed(limit) | Self::Autoflow(limit) => limit.clamp(1, MAX_LINES_PER_SLIDE),
            Self::WholeSection => lines,
        }
    }
}

pub struct ResplitSong {
    pub show: Show,
    pub custom_order: bool,
    /// For each old layout position, the new slide where its lyrics start.
    pub positions: HashMap<String, Vec<usize>>,
}

pub fn has_lyrics(show: &Show) -> bool {
    show.slides
        .values()
        .any(|slide| lyric_item(slide).is_some())
}

fn lyric_item(slide: &Slide) -> Option<(usize, &[Line])> {
    slide.items.iter().enumerate().find_map(|(index, item)| {
        if !matches!(item.item_type, None | Some(ItemType::Text)) {
            return None;
        }
        let lines = item.lines.as_deref().filter(|lines| !lines.is_empty())?;
        Some((index, lines))
    })
}

fn group(slide: &Slide) -> (Option<&str>, Option<&str>) {
    (slide.group.as_deref(), slide.global_group.as_deref())
}

/// The importers that shipped before sections were recorded have ordered IDs.
fn numbered_id(id: &str) -> Option<(u64, u64)> {
    if let Some(id) = id.strip_prefix("os-") {
        return Some((u64::from_str_radix(id, 16).ok()?, 0));
    }
    let id = id
        .strip_prefix("slide-")
        .or_else(|| id.strip_prefix("pro6-"))?;
    match id.split_once('-') {
        Some((first, part)) => Some((first.parse().ok()?, part.parse().ok()?)),
        None => Some((id.parse().ok()?, 0)),
    }
}

fn original_sections(show: &Show) -> Vec<Vec<&str>> {
    let mut layouts: Vec<_> = show.layouts.iter().collect();
    layouts.sort_by_key(|(id, _)| (*id != &show.settings.active_layout, id.as_str()));
    let mut ids = Vec::new();
    let mut legacy_anchors = HashMap::new();
    for (_, layout) in layouts {
        let mut previous = None;
        for entry in &layout.slides {
            let id = entry.id.as_str();
            let Some(slide) = show.slides.get(id) else {
                previous = None;
                continue;
            };
            ids.push(id);
            let label = group(slide);
            if label == (None, None) || numbered_id(id).is_some() {
                previous = None;
                continue;
            }
            // Opaque IDs have no canonical sequence. The first arrangement to
            // show each slide can identify adjacent, same-label parts, while a
            // different section (even a repeated chorus) ends that run.
            let anchor = *legacy_anchors.entry(id).or_insert_with(|| {
                previous
                    .filter(|&(old_label, _)| old_label == label)
                    .map_or(id, |(_, anchor)| anchor)
            });
            previous = Some((label, anchor));
        }
    }
    let mut all: Vec<_> = show.slides.keys().map(String::as_str).collect();
    all.sort_unstable();
    ids.extend(all);
    let mut seen = HashSet::new();
    ids.retain(|id| seen.insert(*id));

    let mut explicit = HashMap::new();
    for &parent in &ids {
        if let Some(children) = &show.slides[parent].children {
            explicit.entry(parent).or_insert(parent);
            for child in children.iter().filter(|id| show.slides.contains_key(*id)) {
                explicit.entry(child.as_str()).or_insert(parent);
            }
        }
    }

    // Sort legacy numbered slides by their original sequence. For opaque IDs, the
    // first arrangement that references them supplies the only recoverable order.
    ids.sort_by_key(|id| numbered_id(id).unwrap_or((u64::MAX, 0)));
    let mut sections: Vec<Vec<&str>> = Vec::new();
    let mut pco = HashMap::new();
    let mut legacy_groups = HashMap::new();
    let mut included = HashSet::new();
    let mut previous_numbered: Option<(u64, (Option<&str>, Option<&str>), usize)> = None;
    for id in ids {
        if let Some(&parent) = explicit.get(id) {
            if included.insert(parent) {
                let children = show.slides[parent]
                    .children
                    .iter()
                    .flatten()
                    .map(String::as_str)
                    .filter(|child| explicit.get(child) == Some(&parent) && included.insert(child));
                sections.push(std::iter::once(parent).chain(children).collect());
                previous_numbered = None;
            }
            continue;
        }
        let numbered = numbered_id(id);
        let label = group(&show.slides[id]);
        let index = if show.origin.as_deref() == Some("pco") && id.starts_with("slide-") {
            numbered
                .map(|(section, _)| *pco.entry(section).or_insert(sections.len()))
                .unwrap_or(sections.len())
        } else if label == (None, None) {
            sections.len()
        } else if let Some((number, _)) = numbered {
            previous_numbered
                .filter(|&(previous, old_label, _)| {
                    previous.checked_add(1) == Some(number) && old_label == label
                })
                .map_or(sections.len(), |(_, _, index)| index)
        } else {
            let anchor = legacy_anchors.get(id).copied().unwrap_or(id);
            *legacy_groups.entry(anchor).or_insert(sections.len())
        };
        if let Some((number, _)) = numbered {
            previous_numbered = Some((number, label, index));
        } else {
            previous_numbered = None;
        }
        if index == sections.len() {
            sections.push(Vec::new());
        }
        sections[index].push(id);
    }
    sections
}

fn split_embedded_line(line: &Line) -> Vec<Line> {
    // Older shows can contain line breaks inside a rich-text run.
    if line.text.iter().all(|run| !run.value.contains('\n')) {
        return vec![line.clone()];
    }
    let mut lines = vec![Line {
        text: Vec::new(),
        ..line.clone()
    }];
    for run in &line.text {
        for (index, part) in run.value.split('\n').enumerate() {
            if index > 0 {
                lines.push(Line {
                    align: line.align.clone(),
                    text: Vec::new(),
                    chords: None,
                });
            }
            let mut run = run.clone();
            run.value = part.strip_suffix('\r').unwrap_or(part).to_owned();
            lines.last_mut().unwrap().text.push(run);
        }
    }
    lines
}

struct Section {
    /// Where each old slide starts in the rebuilt section.
    positions: Vec<usize>,
    /// The new IDs and the source slides carrying their layout overrides.
    slides: Vec<(String, usize)>,
}

fn other_items(slide: &Slide, lyric_index: usize) -> impl Iterator<Item = &Item> {
    slide
        .items
        .iter()
        .enumerate()
        .filter_map(move |(index, item)| (index != lyric_index).then_some(item))
}

fn restyle(line: &mut Line, template: &Line) {
    line.align.clone_from(&template.align);
    for (index, run) in line.text.iter_mut().enumerate() {
        if let Some(style) = template.text.get(index).or_else(|| template.text.last()) {
            run.style.clone_from(&style.style);
        }
    }
}

fn rebuild_section(
    ids: &[&str],
    show: &Show,
    rebuilt: &mut Show,
    reserved: &mut HashSet<String>,
    mode: LyricSplit,
) -> Section {
    let first = &show.slides[ids[0]];
    let mut result = Section {
        positions: Vec::new(),
        slides: Vec::new(),
    };
    let mut remaining = 0;
    while remaining < ids.len() {
        let start = remaining;
        let source = &show.slides[ids[start]];
        remaining += 1;
        let Some((item_index, source_lines)) = lyric_item(source) else {
            result.positions.push(result.slides.len());
            result.slides.push((ids[start].to_owned(), start));
            continue;
        };
        let (style_slide, style_index, style_lines) = lyric_item(first)
            .map_or((source, item_index, source_lines), |(index, lines)| {
                (first, index, lines)
            });
        let style = &style_slide.items[style_index];

        // A different set of other boxes is a content boundary. Keep those boxes
        // on their own slides so images, references, etc. aren't swallowed by a merge.
        let mut lines = Vec::new();
        let mut starts = Vec::new();
        for &id in &ids[start..] {
            let slide = &show.slides[id];
            let Some((index, chunk)) = lyric_item(slide) else {
                break;
            };
            if !other_items(slide, index).eq(other_items(source, item_index)) {
                break;
            }
            starts.push(lines.len());
            lines.extend(chunk.iter().flat_map(split_embedded_line));
        }
        remaining = start + starts.len();

        let mut cursor = 0;
        let mut new_number = 1;
        let mut source_index = 0;
        let limit = mode.limit(lines.len());
        let slide_count = lines.len().div_ceil(limit);
        for &id in &ids[start..remaining] {
            rebuilt.slides.remove(id);
        }
        for slide_number in 0..slide_count {
            let remaining_lines = lines.len() - cursor;
            let count = match mode {
                LyricSplit::Autoflow(_) => remaining_lines.div_ceil(slide_count - slide_number),
                _ => limit.min(remaining_lines),
            };
            let end = cursor + count;
            let first_source = source_index;
            let mut notes = Vec::new();
            while source_index < starts.len() && starts[source_index] < end {
                result.positions.push(result.slides.len());
                let note = &show.slides[ids[start + source_index]].notes;
                if !note.is_empty() {
                    notes.push(note.as_str());
                }
                source_index += 1;
            }
            // A continuation inherits the placement overrides of the slide whose
            // lyric lines opened it. Reuse any old ID starting within this chunk.
            let placement = starts.partition_point(|&at| at <= cursor) - 1;
            let id = if first_source < source_index {
                ids[start + first_source].to_owned()
            } else {
                loop {
                    let candidate = format!("{}-lyrics-{new_number}", ids[start]);
                    new_number += 1;
                    if reserved.insert(candidate.clone()) {
                        break candidate;
                    }
                }
            };
            let mut slide = show.slides[ids[start + placement]].clone();
            slide.items.clone_from(&source.items);
            slide.group.clone_from(&first.group);
            slide.global_group.clone_from(&first.global_group);
            slide.color.clone_from(&first.color);
            slide.children = None;
            if slide.id.is_some() {
                slide.id = Some(id.clone());
            }
            slide.notes = notes.join("\n");
            let mut item = style.clone();
            let mut lyrics = lines[cursor..end].to_vec();
            for (index, line) in lyrics.iter_mut().enumerate() {
                restyle(line, &style_lines[index.min(style_lines.len() - 1)]);
            }
            item.lines = Some(lyrics);
            slide.items[item_index] = item;
            result.slides.push((id.clone(), start + placement));
            rebuilt.slides.insert(id, slide);
            cursor = end;
        }
    }
    // Keep explicit membership for subsequent reflows, even when sections share a label.
    if ids.len() > 1 || result.slides.len() > 1 || first.children.is_some() {
        let children = result
            .slides
            .iter()
            .skip(1)
            .map(|(id, _)| id.clone())
            .collect();
        rebuilt
            .slides
            .get_mut(&result.slides[0].0)
            .unwrap()
            .children = Some(children);
    }
    result
}

fn replacement(entry: &SlideData, id: &str) -> SlideData {
    let mut entry = entry.clone();
    if entry.id != id {
        entry.id = id.to_owned();
    }
    entry.parent = None;
    entry.children = None;
    entry
}

enum Occurrence<'a> {
    Section {
        section: usize,
        entries: Vec<(usize, usize, &'a SlideData)>,
        implicit: bool,
    },
    Other {
        index: usize,
        entry: &'a SlideData,
    },
}

/// Reflow all arrangements in a show. The caller must confirm a detected custom
/// order before storing the result. Missing or scrambled parts are restored in
/// canonical section order at the position where that section first appears.
pub fn resplit_song(show: &Show, mode: LyricSplit) -> ResplitSong {
    let original = original_sections(show);
    let memberships: HashMap<_, _> = original
        .iter()
        .enumerate()
        .flat_map(|(section, ids)| {
            ids.iter()
                .enumerate()
                .map(move |(part, id)| (*id, (section, part)))
        })
        .collect();
    let mut rebuilt = show.clone();
    let mut reserved = show.slides.keys().cloned().collect();
    let sections: Vec<_> = original
        .iter()
        .map(|ids| rebuild_section(ids, show, &mut rebuilt, &mut reserved, mode))
        .collect();
    let mut custom_order = false;
    let mut positions = HashMap::new();
    for (id, layout) in &show.layouts {
        let mut slides = Vec::new();
        let mut remap = vec![0; layout.slides.len()];
        let explicit_children: HashSet<_> = layout
            .slides
            .iter()
            .filter_map(|entry| {
                let &(section, part) = memberships.get(entry.id.as_str())?;
                (part > 0).then_some(section)
            })
            .collect();
        let mut occurrences = Vec::new();
        let mut open: HashMap<usize, usize> = HashMap::new();
        for (index, entry) in layout.slides.iter().enumerate() {
            let Some(&(section, part)) = memberships.get(entry.id.as_str()) else {
                occurrences.push(Occurrence::Other { index, entry });
                continue;
            };
            if let Some(Occurrence::Section { entries, .. }) =
                open.get(&section).and_then(|&i| occurrences.get_mut(i))
            {
                if !entries.iter().any(|&(_, present, _)| present == part) {
                    entries.push((index, part, entry));
                    if entries.len() == original[section].len() {
                        open.remove(&section);
                    }
                    continue;
                }
            }
            let old = &original[section];
            // OpenSong imported its explicit parent/child structure but only
            // stored parents in the layout. Its unlabeled children are implicit.
            let implicit = part == 0
                && old.len() > 1
                && show.origin.as_deref() == Some("opensong")
                && old[1..]
                    .iter()
                    .all(|child| group(&show.slides[*child]) == (None, None))
                && !explicit_children.contains(&section);
            if old.len() > 1 && !implicit {
                open.insert(section, occurrences.len());
            }
            occurrences.push(Occurrence::Section {
                section,
                entries: vec![(index, part, entry)],
                implicit,
            });
        }
        for occurrence in occurrences {
            match occurrence {
                Occurrence::Other { index, entry } => {
                    remap[index] = slides.len();
                    slides.push(entry.clone());
                }
                Occurrence::Section {
                    section,
                    entries,
                    implicit,
                } => {
                    let new = &sections[section];
                    let first = entries[0].2;
                    let complete = entries.len() == original[section].len()
                        && entries
                            .iter()
                            .enumerate()
                            .all(|(i, &(index, part, _))| i == part && index == entries[0].0 + i);
                    let parent = &show.slides[original[section][0]];
                    let deleted_child = parent
                        .children
                        .iter()
                        .flatten()
                        .any(|id| !show.slides.contains_key(id));
                    custom_order |= deleted_child || (!complete && !implicit);
                    for &(index, part, _) in &entries {
                        remap[index] = slides.len() + new.positions[part];
                    }
                    for (id, source) in &new.slides {
                        let entry = if complete {
                            entries[*source].2
                        } else {
                            entries
                                .iter()
                                .find(|&&(_, part, _)| part == *source)
                                .map_or(first, |&(_, _, entry)| entry)
                        };
                        if id == &entry.id && original[section].len() == 1 && new.slides.len() == 1
                        {
                            slides.push(entry.clone());
                        } else {
                            slides.push(replacement(entry, id));
                        }
                    }
                }
            }
        }
        positions.insert(id.clone(), remap);
        rebuilt.layouts.get_mut(id).unwrap().slides = slides;
    }
    ResplitSong {
        show: rebuilt,
        custom_order,
        positions,
    }
}

#[cfg(test)]
mod tests;
