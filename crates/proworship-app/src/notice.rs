//! Sidebar library banners: success was previously painted with the error red.

use eframe::egui::Color32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoticeKind {
    Ok,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LibraryNotice {
    pub text: String,
    pub kind: NoticeKind,
}

impl LibraryNotice {
    pub fn ok(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            kind: NoticeKind::Ok,
        }
    }

    pub fn warn(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            kind: NoticeKind::Warn,
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            kind: NoticeKind::Error,
        }
    }

    pub fn color(&self) -> Color32 {
        // Same values as `theme::SYS_*` (sibling modules can't see a private `theme`).
        match self.kind {
            NoticeKind::Ok => Color32::from_rgb(48, 209, 88),
            NoticeKind::Warn => Color32::from_rgb(255, 214, 0),
            NoticeKind::Error => Color32::from_rgb(255, 66, 69),
        }
    }
}

impl std::ops::Deref for LibraryNotice {
    type Target = str;
    fn deref(&self) -> &str {
        &self.text
    }
}
