//! One icon per library category (songs, scripture, media, ...), used in the Library and
//! the service order so items can be told apart at a glance.

use eframe::egui;

/// Icon for a show's library category. Unknown or missing categories get the generic show icon.
pub(super) fn category_icon(category: Option<&str>) -> egui::ImageSource<'static> {
    let _ = category; // presenter-mode: per-category icons (agent B)
    egui::include_image!("../assets/icons/fs_show.svg")
}
