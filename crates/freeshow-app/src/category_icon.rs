//! Library category icons for the Library and service order.

use eframe::egui;

/// Icon for a show's library category. Unknown or missing categories get the generic show icon.
pub(super) fn category_icon(category: Option<&str>) -> egui::ImageSource<'static> {
    let category = category.unwrap_or_default().to_ascii_lowercase();
    for word in category.split(|c: char| !c.is_alphanumeric()) {
        let icon = match word {
            "song" | "songs" | "worship" | "music" | "hymn" | "hymns" => {
                egui::include_image!("../assets/icons/fs_audio.svg")
            }
            "scripture" | "scriptures" | "bible" | "verse" | "verses" | "reading" | "readings" => {
                egui::include_image!("../assets/icons/fs_scripture.svg")
            }
            "media" | "video" | "videos" | "image" | "images" | "photo" | "photos" => {
                egui::include_image!("../assets/icons/fs_video_camera.svg")
            }
            "sermon" | "sermons" | "message" | "messages" | "preaching" => {
                egui::include_image!("../assets/icons/fs_message.svg")
            }
            "announcement" | "announcements" | "welcome" => {
                egui::include_image!("../assets/icons/fs_megaphone.svg")
            }
            _ => continue,
        };
        return icon;
    }

    egui::include_image!("../assets/icons/fs_show.svg")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn category_keywords_choose_embedded_icons() {
        let cases: &[(&str, &[&str])] = &[
            ("fs_audio.svg", &["Songs", "WORSHIP", "Music", "Hymn"]),
            (
                "fs_scripture.svg",
                &["Scripture", "BIBLE", "Verse", "Sunday_Reading"],
            ),
            (
                "fs_video_camera.svg",
                &["Media", "VIDEO", "Lobby Images", "Photo"],
            ),
            ("fs_message.svg", &["Sermon", "MESSAGE", "Preaching"]),
            ("fs_megaphone.svg", &["Announcements", "WELCOME"]),
            ("fs_show.svg", &["", "Miscellaneous", "University"]),
        ];

        for (file, categories) in cases {
            let uri = format!("bytes://../assets/icons/{file}");
            for category in *categories {
                assert_eq!(category_icon(Some(category)).uri(), Some(uri.as_str()));
            }
        }
        assert_eq!(
            category_icon(None).uri(),
            Some("bytes://../assets/icons/fs_show.svg")
        );
    }
}
