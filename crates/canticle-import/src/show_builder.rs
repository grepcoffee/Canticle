use canticle_model::{
    Item, ItemType, Layout, Line, Media, MediaType, Show, ShowMeta, ShowSettings, Slide, SlideData,
    TextRun, Timestamps,
};
use std::collections::HashMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::library_scan::SongSection;

const DEFAULT_LAYOUT: &str = "default";
pub(crate) const DEFAULT_LINES_PER_SLIDE: usize = 2;
pub(crate) const TEXT_BOX: &str = "left:50px;top:120px;width:1820px;height:840px;";

pub(crate) fn new_show(name: &str, origin: &str) -> Show {
    Show {
        name: name.into(),
        id: None,
        origin: Some(origin.into()),
        private: None,
        locked: None,
        category: None,
        quick_access: None,
        reference: None,
        settings: ShowSettings {
            active_layout: DEFAULT_LAYOUT.into(),
            ..Default::default()
        },
        timestamps: Timestamps {
            created: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |time| time.as_millis() as i64),
            ..Default::default()
        },
        metadata: None,
        meta: ShowMeta {
            title: Some(name.into()),
            ..Default::default()
        },
        slides: HashMap::new(),
        layouts: HashMap::from([(
            DEFAULT_LAYOUT.into(),
            Layout {
                id: None,
                name: "Default".into(),
                notes: String::new(),
                timeline: None,
                recording: None,
                slides: Vec::new(),
            },
        )]),
        media: HashMap::new(),
        midi: None,
        extra: Default::default(),
    }
}

pub(crate) fn append_slide(
    show: &mut Show,
    group: Option<String>,
    global_group: Option<String>,
    items: Vec<Item>,
    background: Option<(&Path, &str)>,
) {
    let number = show.slides.len() + 1;
    let id = format!("slide-{number}");
    let background = background.map(|(path, name)| {
        let media_id = format!("image-{number}");
        show.media.insert(
            media_id.clone(),
            Media {
                id: None,
                name: Some(name.into()),
                path: Some(path.to_string_lossy().into_owned()),
                camera_group: None,
                media_type: Some(MediaType::Image),
                video_type: None,
                muted: None,
                media_loop: None,
                filters: None,
                base64: None,
                cloud: None,
                extra: Default::default(),
            },
        );
        media_id
    });
    show.slides.insert(
        id.clone(),
        Slide {
            id: None,
            group,
            color: None,
            global_group,
            locked: None,
            settings: Default::default(),
            children: None,
            notes: String::new(),
            items,
            timeline: None,
            custom_dynamic_values: None,
            extra: Default::default(),
        },
    );
    show.layouts
        .get_mut(DEFAULT_LAYOUT)
        .expect("an imported show has a default layout")
        .slides
        .push(SlideData {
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
            background,
            overlays: None,
            effects: None,
            audio: None,
            actions: None,
            bindings: None,
            break_duration: None,
            extra: Default::default(),
        });
}

pub(crate) fn text_item(lines: &[String], style: &str) -> Item {
    Item {
        style: TEXT_BOX.into(),
        lines: Some(
            lines
                .iter()
                .map(|text| Line {
                    align: String::new(),
                    text: vec![TextRun {
                        value: text.clone(),
                        style: style.into(),
                        custom_type: None,
                        source_dynamic_key: None,
                    }],
                    chords: None,
                })
                .collect(),
        ),
        item_type: Some(ItemType::Text),
        ..Default::default()
    }
}

pub(crate) fn append_sections(show: &mut Show, sections: &[SongSection], max_lines: usize) {
    for (index, section) in sections.iter().enumerate() {
        let label = if section.label.trim().is_empty() {
            format!("Verse {}", index + 1)
        } else {
            section.label.trim().to_owned()
        };
        for lines in section.lines.chunks(max_lines.max(1)) {
            append_slide(
                show,
                Some(label.clone()),
                Some(label.to_lowercase()),
                vec![text_item(lines, "")],
                None,
            );
        }
    }
}
