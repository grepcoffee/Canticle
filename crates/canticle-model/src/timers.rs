//! Task #17 (Timers drawer tab): timer items are already modeled loosely via
//! `Item::timer_id`/`Item.extra["timer"]` (the real `Item.timer` field is typed `any` in
//! the TS source, so this crate's `extra` catch-all already covers it structurally - see
//! `item.rs`). This module adds the two pieces a basic Timers tab needs: listing the real
//! timer items already present on a slide, and building a new one (the tab's core
//! action - "add a countdown timer to the current slide").

use crate::{Extra, Item, ItemType, Line};
use serde_json::json;

/// A timer item found on a slide, summarized for display.
#[derive(Debug, Clone, PartialEq)]
pub struct TimerSummary {
    pub id: String,
    pub name: String,
    pub seconds: i64,
}

/// Scans a slide's items for real timer items (`extra.timer` present, matching
/// `Item::timer_id`'s own lookup), returning a display summary for each.
pub fn find_timers(items: &[Item]) -> Vec<TimerSummary> {
    items
        .iter()
        .filter_map(|item| {
            let timer = item.extra.get("timer")?;
            let id = item.timer_id()?.to_string();
            let name = timer
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("Timer")
                .to_string();
            let seconds = timer.get("seconds").and_then(|v| v.as_i64()).unwrap_or(0);
            Some(TimerSummary { id, name, seconds })
        })
        .collect()
}

/// Builds a new countdown-timer `Item` - the Timers tab's core action. `id` should be a
/// fresh unique id (callers generate it; this crate doesn't depend on a UUID generator).
pub fn make_timer_item(id: &str, name: &str, seconds: i64) -> Item {
    let mut extra = Extra::default();
    extra.insert(
        "timer".to_string(),
        json!({ "id": id, "name": name, "type": "countdown", "seconds": seconds }),
    );

    Item {
        id: None,
        link_id: None,
        lines: Some(vec![Line {
            align: String::new(),
            text: vec![],
            chords: None,
        }]),
        list: None,
        text_fit: None,
        auto_font_size: None,
        style: "top:40px;left:40px;width:400px;height:150px;".to_string(),
        align: None,
        special_style: None,
        media: None,
        cropping: None,
        item_type: Some(ItemType::Timer),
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
        extra,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn make_timer_item_round_trips_and_is_found_by_find_timers() {
        let item = make_timer_item("t1", "Countdown", 300);
        assert_eq!(item.timer_id(), Some("t1"));

        let found = find_timers(&[item]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Countdown");
        assert_eq!(found[0].seconds, 300);
    }

    #[test]
    fn find_timers_ignores_non_timer_items() {
        let text_item = Item {
            id: None,
            link_id: None,
            lines: Some(vec![Line {
                align: String::new(),
                text: vec![],
                chords: None,
            }]),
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
            extra: Extra::default(),
        };
        assert!(find_timers(&[text_item]).is_empty());
    }

    #[test]
    fn make_timer_item_round_trips_through_json() {
        let item = make_timer_item("t2", "Sermon", 1800);
        let json = serde_json::to_string(&item).unwrap();
        let reloaded: Item = serde_json::from_str(&json).unwrap();
        assert_eq!(reloaded.timer_id(), Some("t2"));
        assert_eq!(reloaded, item);
    }
}
