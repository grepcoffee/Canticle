//! Build ProWorship shows from Planning Center songs, so a plan item whose song isn't
//! in the library still plays. Port of FreeShow
//! `src/electron/contentProviders/planningCenter/request.ts` (processSongItem,
//! parseChordChartIntoSections, htmlDetailsToSections, getOrderedSections, the
//! repeat/chord line parsing, getShow).
//!
//! PUBLIC API CONTRACT - the app is written against exactly these items.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use proworship_model::{
    Chords, Item, ItemType, Layout, Line, Show, ShowMeta, ShowSettings, Slide, SlideData, TextRun,
    Timestamps,
};
use serde_json::{json, Value};

use crate::pco::{get_response_at, PlanItem, API_BASE};

mod lines;
mod sections;

use lines::{section_lines, LyricLine};
use sections::{find_section, lyric_sections, merge_chart, parse_chart, Section};

/// Everything needed to build a show for one song arrangement.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SongSource {
    pub song_id: String,
    pub arrangement_id: Option<String>,
    pub title: String,
    pub author: Option<String>,
    pub ccli: Option<String>,
    pub copyright: Option<String>,
    pub key: Option<String>,
    pub arrangement_name: Option<String>,
    /// Arrangement chord chart, with any additional API sections merged in.
    pub chord_chart: Option<String>,
    /// Arrangement `lyrics`, when present.
    pub lyrics: Option<String>,
    /// Arrangement `sequence` labels in play order, e.g. ["Verse 1", "Chorus", ...].
    pub sequence: Vec<String>,
}

/// Fetch the song and arrangement behind a plan item, including arrangement
/// sections where Planning Center exposes them. Returns `Ok(None)` for items
/// without a song resource.
pub async fn fetch_song_source(
    token: &str,
    service_type_id: &str,
    plan_id: &str,
    item: &PlanItem,
) -> anyhow::Result<Option<SongSource>> {
    fetch_song_source_at(API_BASE, token, service_type_id, plan_id, item).await
}

async fn resource_at(base_url: &str, token: &str, path: &str) -> anyhow::Result<Value> {
    let response = get_response_at(token, base_url, path).await?;
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(Value::Null);
    }
    if !status.is_success() {
        anyhow::bail!(
            "PCO API request to {path} failed: HTTP {status} - {}",
            response.text().await.unwrap_or_default()
        );
    }
    let response: Value = response.json().await?;
    Ok(match &response["data"] {
        Value::Array(resources) => resources.first().cloned().unwrap_or_default(),
        resource => resource.clone(),
    })
}

fn non_blank(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned)
}

async fn fetch_song_source_at(
    base_url: &str,
    token: &str,
    service_type_id: &str,
    plan_id: &str,
    item: &PlanItem,
) -> anyhow::Result<Option<SongSource>> {
    if item.item_type != "song" && item.song_id.is_none() {
        return Ok(None);
    }

    let song = resource_at(
        base_url,
        token,
        &format!(
            "/service_types/{service_type_id}/plans/{plan_id}/items/{}/song",
            item.id
        ),
    )
    .await?;
    let Some(song_id) = non_blank(&song["id"]) else {
        return Ok(None);
    };
    let attributes = &song["attributes"];
    let mut source = SongSource {
        song_id,
        arrangement_id: item.arrangement_id.clone(),
        title: non_blank(&attributes["title"])
            .or_else(|| item.title.clone())
            .unwrap_or_default(),
        author: non_blank(&attributes["author"]),
        ccli: non_blank(&attributes["ccli_number"]).or_else(|| {
            attributes["ccli_number"]
                .as_number()
                .map(ToString::to_string)
        }),
        copyright: non_blank(&attributes["copyright"]),
        key: item.key_name.clone(),
        arrangement_name: item.arrangement_name.clone(),
        lyrics: non_blank(&attributes["lyrics"]),
        sequence: item.custom_arrangement_sequence.clone().unwrap_or_default(),
        ..SongSource::default()
    };

    if let Some(arrangement_id) = &source.arrangement_id {
        let path = format!("/songs/{}/arrangements/{arrangement_id}", source.song_id);
        let arrangement = resource_at(base_url, token, &path).await?;
        if let Some(id) = non_blank(&arrangement["id"]) {
            source.arrangement_id = Some(id);
            let attrs = &arrangement["attributes"];
            source.arrangement_name = non_blank(&attrs["name"]).or(source.arrangement_name);
            source.key = source.key.or_else(|| non_blank(&attrs["chord_chart_key"]));
            source.lyrics = non_blank(&attrs["lyrics"]).or(source.lyrics);
            if item.custom_arrangement_sequence.is_none() {
                source.sequence = attrs["sequence"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
            }

            let response = resource_at(base_url, token, &format!("{path}/sections")).await?;
            let api_sections = response["attributes"]["sections"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|section| {
                    Some(Section {
                        label: non_blank(&section["label"])?,
                        lyrics: section["lyrics"].as_str().unwrap_or_default().into(),
                        repeat: 1,
                    })
                })
                .collect();
            let chart = attrs["chord_chart"].as_str().unwrap_or_default();
            source.chord_chart =
                merge_chart(chart, api_sections).or_else(|| non_blank(&attrs["chord_chart"]));
        }
    }
    Ok(Some(source))
}

const ITEM_STYLE: &str = "left:50px;top:120px;width:1820px;height:840px;";

fn text_item(lines: Vec<LyricLine>, chord_number: &mut usize) -> Item {
    let lines = lines
        .into_iter()
        .map(|line| Line {
            align: String::new(),
            text: vec![TextRun {
                value: line.text,
                style: String::new(),
                custom_type: None,
                source_dynamic_key: None,
            }],
            chords: (!line.chords.is_empty()).then(|| {
                line.chords
                    .into_iter()
                    .map(|chord| {
                        *chord_number += 1;
                        Chords {
                            id: format!("chord-{chord_number}"),
                            pos: chord.pos as i64,
                            key: chord.key,
                        }
                    })
                    .collect()
            }),
        })
        .collect();
    Item {
        style: ITEM_STYLE.into(),
        lines: Some(lines),
        item_type: Some(ItemType::Text),
        ..Item::default()
    }
}

fn slide_entry(id: String) -> SlideData {
    SlideData {
        id,
        disabled: None,
        parent: None,
        children: None,
        color: None,
        next_timer: None,
        transition: None,
        media_transition: None,
        filter: None,
        end: None,
        timer: None,
        background: None,
        overlays: None,
        effects: None,
        audio: None,
        actions: None,
        bindings: None,
        break_duration: None,
        extra: Default::default(),
    }
}

fn build_slides(
    mut sections: Vec<Section>,
    sequence: &[String],
    lines_per_slide: usize,
) -> (HashMap<String, Slide>, Vec<SlideData>) {
    sections.retain(|section| !section.lyrics.trim().is_empty());
    // Unlabelled blocks (plain lyrics with blank lines between stanzas) become
    // "Verse 1", "Verse 2"... so every slide still carries a group.
    let unlabelled = sections
        .iter()
        .all(|section| section.label.trim().is_empty());
    let mut verse = 0;
    for section in &mut sections {
        if section.label.trim().is_empty() {
            verse += 1;
            section.label = format!("Verse {verse}");
        }
    }
    let order = if sequence.is_empty() || unlabelled {
        (0..sections.len()).collect()
    } else {
        let ordered = sequence
            .iter()
            .filter_map(|label| find_section(label, &sections))
            .collect::<Vec<_>>();
        if ordered.is_empty() {
            (0..sections.len()).collect()
        } else {
            ordered
        }
    };

    let mut slides = HashMap::new();
    let mut layout = Vec::new();
    let mut built: HashMap<usize, Option<(Vec<String>, usize)>> = HashMap::new();
    let mut chord_number = 0;
    for index in order {
        let entry = built.entry(index).or_insert_with(|| {
            let section = &sections[index];
            let (lines, repeat) = section_lines(&section.lyrics);
            if lines.is_empty() {
                return None;
            }
            // FreeShow's "split lines": break a section into slides of N lines.
            // Each part is its own slide carrying the section's group, like
            // ProPresenter, so it plays the same in ProWorship and FreeShow.
            let size = if lines_per_slide == 0 {
                lines.len()
            } else {
                lines_per_slide
            };
            let mut ids = Vec::new();
            let mut lines = lines.into_iter().peekable();
            while lines.peek().is_some() {
                let part: Vec<LyricLine> = lines.by_ref().take(size).collect();
                let id = match ids.len() {
                    0 => format!("slide-{}", index + 1),
                    n => format!("slide-{}-{}", index + 1, n + 1),
                };
                slides.insert(
                    id.clone(),
                    Slide {
                        id: None,
                        group: Some(section.label.clone()),
                        color: None,
                        global_group: Some(section.label.to_lowercase()),
                        locked: None,
                        settings: Default::default(),
                        children: None,
                        notes: String::new(),
                        items: vec![text_item(part, &mut chord_number)],
                        timeline: None,
                        custom_dynamic_values: None,
                        extra: Default::default(),
                    },
                );
                ids.push(id);
            }
            Some((ids, repeat.max(section.repeat)))
        });

        if let Some((ids, repeat)) = entry {
            for _ in 0..*repeat {
                layout.extend(ids.iter().cloned().map(slide_entry));
            }
        }
    }
    (slides, layout)
}

/// Build a FreeShow-format show with section groups, chords, and an ordered
/// layout. Repeated sections reference the same slide. Returns `None` if there
/// are no usable lyrics.
pub fn song_to_show(source: &SongSource, category: &str) -> Option<Show> {
    song_to_show_split(source, category, 0)
}

/// Lines per slide ProWorship uses for songs it builds (FreeShow's "split lines").
pub const LINES_PER_SLIDE: usize = 2;

/// [`song_to_show`], with each section split into slides of `lines_per_slide`
/// lines (0 keeps a whole section on one slide).
pub fn song_to_show_split(
    source: &SongSource,
    category: &str,
    lines_per_slide: usize,
) -> Option<Show> {
    let chart = source.chord_chart.as_deref().unwrap_or_default();
    let mut sections = parse_chart(chart);
    if sections.is_empty() {
        sections = lyric_sections(chart);
    }
    let (mut slides, mut layout_slides) = build_slides(sections, &source.sequence, lines_per_slide);
    if slides.is_empty() {
        let lyrics = source.lyrics.as_deref().unwrap_or_default();
        (slides, layout_slides) =
            build_slides(lyric_sections(lyrics), &source.sequence, lines_per_slide);
    }
    if slides.is_empty() {
        return None;
    }

    let default_layout = "default".to_owned();
    let layout = Layout {
        id: None,
        name: "Default".into(),
        notes: String::new(),
        timeline: None,
        recording: None,
        slides: layout_slides,
    };
    let created = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_millis() as i64);
    Some(Show {
        name: source.title.clone(),
        id: None,
        origin: Some("pco".into()),
        private: None,
        locked: None,
        category: Some(category.into()),
        quick_access: None,
        reference: Some(json!({
            "type": "pco",
            "data": { "songId": source.song_id, "arrangementId": source.arrangement_id }
        })),
        settings: ShowSettings {
            active_layout: default_layout.clone(),
            ..Default::default()
        },
        timestamps: Timestamps {
            created,
            ..Default::default()
        },
        metadata: None,
        meta: ShowMeta {
            title: Some(source.title.clone()),
            author: source.author.clone(),
            publisher: source.arrangement_name.clone(),
            copyright: source.copyright.clone(),
            ccli: source.ccli.clone(),
            key: source.key.clone(),
            ..Default::default()
        },
        slides,
        layouts: HashMap::from([(default_layout, layout)]),
        media: HashMap::new(),
        midi: None,
        extra: Default::default(),
    })
}

#[cfg(test)]
mod tests;
