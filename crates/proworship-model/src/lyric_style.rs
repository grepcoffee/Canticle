//! ProWorship's default look for song lyrics, following Renewed Vision's "Top 5 fonts for
//! worship lyrics": bold, tall, clean type. The default is Bebas Neue (bundled, SIL OFL)
//! in white with a dark shadow, two lines centred on a 1920x1080 slide.

use crate::Show;

/// The starter theme this style matches (`themes.rs` "Lyrics").
pub const LYRIC_THEME_ID: &str = "pw-lyrics";
/// Text box: centred, with safe margins on a 1920x1080 slide.
pub const LYRIC_ITEM_STYLE: &str = "left:100px;top:140px;width:1720px;height:800px;";
pub const LYRIC_LINE_ALIGN: &str = "text-align:center;";
pub const LYRIC_RUN_STYLE: &str =
    "font-family:Bebas Neue;font-size:124px;color:#FFFFFF;line-height:1.12;text-shadow:3px 4px #000000;";

/// The plain text box geometry ProWorship's song builders use before styling.
const PLAIN_ITEM_STYLE: &str = "left:50px;top:120px;width:1820px;height:840px;";

/// Give a newly built song the default lyric look. Only unstyled text is changed, so
/// formatting that came from the source (e.g. a ProPresenter file) is kept.
pub fn apply_default_lyric_style(show: &mut Show) {
    let mut styled = false;
    for slide in show.slides.values_mut() {
        for item in &mut slide.items {
            let Some(lines) = &mut item.lines else {
                continue;
            };
            let plain_runs = lines
                .iter()
                .flat_map(|l| &l.text)
                .all(|run| run.style.trim().is_empty());
            if !plain_runs {
                continue;
            }
            for line in lines.iter_mut() {
                if line.align.trim().is_empty() {
                    line.align = LYRIC_LINE_ALIGN.into();
                }
                for run in &mut line.text {
                    run.style = LYRIC_RUN_STYLE.into();
                }
            }
            if item.style.trim().is_empty() || compact(&item.style) == compact(PLAIN_ITEM_STYLE) {
                item.style = LYRIC_ITEM_STYLE.into();
            }
            styled = true;
        }
    }
    if styled && show.settings.template.is_none() {
        show.settings.template = Some(LYRIC_THEME_ID.into());
    }
}

fn compact(style: &str) -> String {
    let mut parts: Vec<String> = style
        .split(';')
        .map(|p| p.replace(' ', ""))
        .filter(|p| !p.is_empty())
        .collect();
    parts.sort();
    parts.join(";")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(run_style: &str) -> Show {
        serde_json::from_value(serde_json::json!({
            "name": "Song", "timestamps": {"created": 0}, "settings": {"activeLayout": "l", "template": null},
            "slides": {"s": {"group": "Verse", "color": null, "notes": "", "settings": {}, "items": [{
                "type": "text", "style": PLAIN_ITEM_STYLE,
                "lines": [{"align": "", "text": [{"value": "Amazing grace", "style": run_style}]}]
            }]}},
            "layouts": {"l": {"name": "Default", "notes": "", "slides": [{"id": "s"}]}}
        })).unwrap()
    }

    #[test]
    fn plain_songs_get_the_default_lyric_look() {
        let mut s = show("");
        apply_default_lyric_style(&mut s);
        let item = &s.slides["s"].items[0];
        assert_eq!(item.style, LYRIC_ITEM_STYLE);
        let line = &item.lines.as_ref().unwrap()[0];
        assert_eq!(line.align, LYRIC_LINE_ALIGN);
        assert!(line.text[0].style.contains("Bebas Neue"));
        assert_eq!(s.settings.template.as_deref(), Some(LYRIC_THEME_ID));
    }

    #[test]
    fn styled_source_text_is_left_alone() {
        let mut s = show("font-family:Arial;font-size:80px;");
        apply_default_lyric_style(&mut s);
        let item = &s.slides["s"].items[0];
        assert_eq!(item.style, PLAIN_ITEM_STYLE);
        assert_eq!(
            item.lines.as_ref().unwrap()[0].text[0].style,
            "font-family:Arial;font-size:80px;"
        );
        assert_eq!(s.settings.template, None);
    }
}
