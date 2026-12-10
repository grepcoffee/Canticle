//! Layout navigation: stepping through a show's active layout slide-by-slide, resolving
//! each layout entry's per-instance overrides (background/overlays/transition for that
//! specific appearance of a slide) on top of the base `Slide`.

use crate::common::Transition;
use crate::show::{Layout, Show, Slide, SlideData};

/// A layout entry resolved against its underlying slide - "what's actually showing" for
/// this specific position in the layout, with `SlideData`'s per-instance overrides
/// already applied on top of the base `Slide`.
pub struct ResolvedSlide<'a> {
    pub slide: &'a Slide,
    pub slide_data: &'a SlideData,
    /// `SlideData.transition` overrides the base slide for this layout position - there
    /// is no slide-level transition in the model to fall back to, so `None` here means
    /// "use whatever default the output/compositor applies," not "no override."
    pub transition: Option<&'a Transition>,
    pub background: Option<&'a str>,
    pub overlays: &'a [String],
}

/// Position within a show's active (or first available) layout. Does not itself hold a
/// `Show` reference, so it can be stored in app state independently of show loading/
/// reloading - callers pass the `Show` back in to each method.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutCursor {
    pub layout_id: String,
    pub index: usize,
}

impl LayoutCursor {
    pub fn new(show: &Show) -> Option<Self> {
        let (layout_id, _) = show
            .layouts
            .get_key_value(&show.settings.active_layout)
            .or_else(|| show.layouts.iter().next())?;
        Some(Self {
            layout_id: layout_id.clone(),
            index: 0,
        })
    }

    /// Cursor on `layout_id` when the show has it, else on the active layout.
    pub fn for_layout(show: &Show, layout_id: Option<&str>) -> Option<Self> {
        match layout_id.filter(|id| show.layouts.contains_key(*id)) {
            Some(id) => Some(Self {
                layout_id: id.to_string(),
                index: 0,
            }),
            None => Self::new(show),
        }
    }

    pub fn layout<'a>(&self, show: &'a Show) -> Option<&'a Layout> {
        show.layouts.get(&self.layout_id)
    }

    pub fn len(&self, show: &Show) -> usize {
        self.layout(show).map(|l| l.slides.len()).unwrap_or(0)
    }

    pub fn current<'a>(&self, show: &'a Show) -> Option<ResolvedSlide<'a>> {
        self.resolve_at(show, self.index)
    }

    /// Resolves an arbitrary layout position, not just the cursor's current one - the
    /// same `slide_data` -> `slide` lookup `current` already does, parameterized over
    /// `index` so a UI can resolve every slide in the layout (e.g. for a slide grid)
    /// without needing its own parallel lookup logic.
    pub fn resolve_at<'a>(&self, show: &'a Show, index: usize) -> Option<ResolvedSlide<'a>> {
        let layout = self.layout(show)?;
        let slide_data = layout.slides.get(index)?;
        let slide = show.slides.get(&slide_data.id)?;
        Some(ResolvedSlide {
            slide,
            slide_data,
            transition: slide_data.transition.as_ref(),
            background: slide_data.background.as_deref(),
            overlays: slide_data.overlays.as_deref().unwrap_or(&[]),
        })
    }

    /// Resolves every slide in the active layout, in order - skipping any position whose
    /// `slide_data.id` doesn't resolve to a real `Slide` (a dangling reference; schema
    /// drift or a corrupted show shouldn't crash a UI iterating this) rather than
    /// collecting an `Option` per slot the caller would have to filter anyway.
    pub fn resolve_all<'a>(&self, show: &'a Show) -> Vec<ResolvedSlide<'a>> {
        (0..self.len(show))
            .filter_map(|i| self.resolve_at(show, i))
            .collect()
    }

    /// Returns true if it actually moved (false at the end of the layout).
    pub fn next(&mut self, show: &Show) -> bool {
        self.go_to(show, self.index + 1)
    }

    /// Returns true if it actually moved (false at the start of the layout).
    pub fn prev(&mut self, show: &Show) -> bool {
        if self.index == 0 {
            return false;
        }
        self.go_to(show, self.index - 1)
    }

    pub fn go_to(&mut self, show: &Show, index: usize) -> bool {
        if index >= self.len(show) {
            return false;
        }
        self.index = index;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::{Extra, IndexMap};
    use crate::item::Item;
    use crate::show::{ShowMeta, ShowSettings, SlideSettings, Timestamps};

    fn minimal_slide(notes: &str) -> Slide {
        Slide {
            id: None,
            group: None,
            color: None,
            global_group: None,
            locked: None,
            settings: SlideSettings::default(),
            children: None,
            notes: notes.to_string(),
            items: Vec::<Item>::new(),
            timeline: None,
            custom_dynamic_values: None,
            extra: Extra::default(),
        }
    }

    fn minimal_slide_data(id: &str) -> SlideData {
        SlideData {
            id: id.to_string(),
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
            extra: Extra::default(),
        }
    }

    fn two_slide_show() -> Show {
        let mut slides = IndexMap::new();
        slides.insert("s1".to_string(), minimal_slide("first"));
        slides.insert("s2".to_string(), minimal_slide("second"));

        let mut slide_data_2 = minimal_slide_data("s2");
        slide_data_2.background = Some("bg-override.jpg".to_string());

        let layout = Layout {
            id: Some("l1".to_string()),
            name: "Default".to_string(),
            notes: String::new(),
            timeline: None,
            recording: None,
            slides: vec![minimal_slide_data("s1"), slide_data_2],
        };
        let mut layouts = IndexMap::new();
        layouts.insert("l1".to_string(), layout);

        Show {
            name: "Test".to_string(),
            id: None,
            origin: None,
            private: None,
            locked: None,
            category: None,
            quick_access: None,
            reference: None,
            settings: ShowSettings {
                active_layout: "l1".to_string(),
                template: None,
                custom_action: None,
                custom_fonts: None,
            },
            timestamps: Timestamps {
                created: 0,
                modified: None,
                used: None,
            },
            metadata: None,
            meta: ShowMeta::default(),
            slides,
            layouts,
            media: IndexMap::new(),
            midi: None,
            extra: Extra::default(),
        }
    }

    #[test]
    fn plan_entries_pick_a_chosen_or_pco_named_layout() {
        let mut show = two_slide_show();
        let mut short = show.layouts["l1"].clone();
        short.name = "Bethel Arrangement".into();
        short.slides.truncate(1);
        show.layouts.insert("l2".into(), short);

        let mut entry = crate::ProjectShowRef::show("show", "Test");
        assert_eq!(
            entry.layout_in(&show),
            None,
            "nothing chosen: active layout"
        );
        entry.set_pco_arrangement(Some(" bethel arrangement "));
        assert_eq!(
            entry.layout_in(&show),
            Some("l2"),
            "PCO arrangement matches by name"
        );
        entry.layout = Some("l1".into());
        assert_eq!(
            entry.layout_in(&show),
            Some("l1"),
            "an explicit choice wins"
        );
        entry.layout = Some("gone".into());
        assert_eq!(
            entry.layout_in(&show),
            Some("l2"),
            "a deleted layout falls back"
        );

        assert_eq!(
            LayoutCursor::for_layout(&show, Some("l2"))
                .unwrap()
                .len(&show),
            1
        );
        assert_eq!(
            LayoutCursor::for_layout(&show, Some("gone"))
                .unwrap()
                .layout_id,
            "l1"
        );
    }

    #[test]
    fn steps_forward_and_backward_through_a_layout() {
        let show = two_slide_show();
        let mut cursor = LayoutCursor::new(&show).expect("has an active layout");
        assert_eq!(cursor.index, 0);
        assert_eq!(cursor.current(&show).unwrap().slide.notes, "first");

        assert!(cursor.next(&show));
        assert_eq!(cursor.current(&show).unwrap().slide.notes, "second");

        assert!(!cursor.next(&show), "must not move past the last slide");
        assert_eq!(cursor.index, 1);

        assert!(cursor.prev(&show));
        assert_eq!(cursor.current(&show).unwrap().slide.notes, "first");
        assert!(!cursor.prev(&show), "must not move before the first slide");
    }

    #[test]
    fn per_instance_background_override_is_resolved_only_where_set() {
        let show = two_slide_show();
        let mut cursor = LayoutCursor::new(&show).unwrap();

        assert_eq!(
            cursor.current(&show).unwrap().background,
            None,
            "slide 1 has no override"
        );

        cursor.next(&show);
        assert_eq!(
            cursor.current(&show).unwrap().background,
            Some("bg-override.jpg"),
            "slide 2's per-instance override must be resolved"
        );
    }

    #[test]
    fn go_to_rejects_out_of_range_indices() {
        let show = two_slide_show();
        let mut cursor = LayoutCursor::new(&show).unwrap();
        assert!(!cursor.go_to(&show, 99));
        assert_eq!(cursor.index, 0, "a rejected go_to must not change position");
        assert!(cursor.go_to(&show, 1));
    }

    #[test]
    fn resolve_at_matches_current_once_the_cursor_reaches_that_index() {
        let show = two_slide_show();
        let mut cursor = LayoutCursor::new(&show).unwrap();
        assert_eq!(
            cursor.resolve_at(&show, 1).unwrap().background,
            Some("bg-override.jpg")
        );
        cursor.next(&show);
        assert_eq!(
            cursor.current(&show).unwrap().background,
            cursor.resolve_at(&show, 1).unwrap().background
        );
    }

    #[test]
    fn resolve_at_returns_none_out_of_range_without_moving_or_panicking() {
        let show = two_slide_show();
        let cursor = LayoutCursor::new(&show).unwrap();
        assert!(cursor.resolve_at(&show, 99).is_none());
    }

    #[test]
    fn resolve_all_resolves_every_slide_in_order_regardless_of_cursor_position() {
        let show = two_slide_show();
        let mut cursor = LayoutCursor::new(&show).unwrap();
        cursor.next(&show); // cursor sits on slide 2 - resolve_all must still return both, in order

        let all = cursor.resolve_all(&show);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].slide.notes, "first");
        assert_eq!(all[1].slide.notes, "second");
        assert_eq!(all[1].background, Some("bg-override.jpg"));
    }
}
