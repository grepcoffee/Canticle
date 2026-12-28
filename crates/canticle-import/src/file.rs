use std::path::Path;

use anyhow::{bail, ensure, Context, Result};
use canticle_model::Show;

use crate::{
    chordpro, images, opensong, pdf, powerpoint, probundle, propresenter,
    show_builder::DEFAULT_LINES_PER_SLIDE, songselect, text_lyrics,
};

pub const POWERPOINT_IMPORT_NOTE: &str =
    "PowerPoint imports text and pictures into a simplified layout. For exact slides, export to PDF and import the PDF.";

#[derive(Debug)]
pub struct ImportedShow {
    pub show: Show,
    pub category: &'static str,
    pub lyrics: bool,
}

impl ImportedShow {
    fn new(show: Show, category: &'static str, lyrics: bool) -> Self {
        Self {
            show,
            category,
            lyrics,
        }
    }
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Check whether a path can be offered for import, without opening the file.
pub fn can_import(path: &Path) -> bool {
    let ext = extension(path);
    matches!(
        ext.as_str(),
        "" | "pro6"
            | "pro"
            | "probundle"
            | "xml"
            | "cho"
            | "chordpro"
            | "chopro"
            | "crd"
            | "rtf"
            | "txt"
            | "usr"
            | "pdf"
            | "pptx"
            | "key"
            | "show"
    ) || images::EXTENSIONS.contains(&ext.as_str())
        || path.is_dir()
}

/// Convert a file or image folder. Media imports reserve a fresh directory at
/// `media_dir` so stored slides survive moving or deleting the source files.
pub fn import_file(path: &Path, media_dir: &Path) -> Result<ImportedShow> {
    let ext = extension(path);
    if ext == "key" {
        bail!("Export the presentation from Keynote as PDF or PowerPoint, then import that file.");
    }
    let folder = path.is_dir();
    if !folder && ext == "probundle" {
        return import_single_song_bundle(path);
    }
    let title = if folder {
        path.file_name()
    } else {
        path.file_stem()
    };
    let title = title
        .map(|name| name.to_string_lossy())
        .unwrap_or_else(|| "Imported".into());

    if folder
        || images::EXTENSIONS.contains(&ext.as_str())
        || matches!(ext.as_str(), "pdf" | "pptx")
    {
        let media_dir = std::path::absolute(media_dir)?;
        if let Some(parent) = media_dir.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::create_dir(&media_dir)
            .with_context(|| format!("Could not create media directory {}", media_dir.display()))?;
        let (result, category) = if folder || images::EXTENSIONS.contains(&ext.as_str()) {
            (images::images_to_show(path, &title, &media_dir), "images")
        } else if ext == "pdf" {
            (pdf::pdf_to_show(path, &title, &media_dir), "pdf")
        } else {
            (
                powerpoint::pptx_to_show(path, &title, &media_dir),
                "powerpoint",
            )
        };
        if result.as_ref().map_or(true, |show| show.media.is_empty()) {
            let _ = std::fs::remove_dir_all(&media_dir);
        }
        return Ok(ImportedShow::new(result?, category, false));
    }

    let read_text = || {
        std::fs::read_to_string(path)
            .with_context(|| format!("Could not read {} as text", path.display()))
    };
    let (mut show, category) = match ext.as_str() {
        "pro6" => (
            propresenter::pro6_to_show(&read_text()?, &title)?,
            "propresenter",
        ),
        "pro" => {
            let bytes = std::fs::read(path)
                .with_context(|| format!("Could not read {}", path.display()))?;
            if propresenter::looks_like_pro7(&bytes) {
                (propresenter::pro_to_show(&bytes, &title)?, "propresenter")
            } else {
                let text = String::from_utf8(bytes).map_err(|_| {
                    anyhow::anyhow!(
                        "This .pro file is not readable ProPresenter 7, ProPresenter 6 XML, or ChordPro text"
                    )
                })?;
                ensure!(
                    !text
                        .chars()
                        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')),
                    "This .pro file is not readable ProPresenter 7, ProPresenter 6 XML, or ChordPro text"
                );
                if text
                    .trim_start_matches('\u{feff}')
                    .trim_start()
                    .starts_with('<')
                    && text.contains("<RVPresentationDocument")
                {
                    (propresenter::pro6_to_show(&text, &title)?, "propresenter")
                } else {
                    (
                        chordpro::chordpro_to_show(&text, &title, DEFAULT_LINES_PER_SLIDE)?,
                        "chordpro",
                    )
                }
            }
        }
        "cho" | "chordpro" | "chopro" | "crd" => (
            chordpro::chordpro_to_show(&read_text()?, &title, DEFAULT_LINES_PER_SLIDE)?,
            "chordpro",
        ),
        "xml" | "" => (opensong::opensong_to_show(&read_text()?)?, "opensong"),
        "usr" => (
            songselect::song_to_show(&songselect::read_song(path)?, DEFAULT_LINES_PER_SLIDE),
            "SongSelect",
        ),
        "txt" if songselect::is_download(path) => (
            songselect::song_to_show(&songselect::read_song(path)?, DEFAULT_LINES_PER_SLIDE),
            "SongSelect",
        ),
        "rtf" => (
            text_lyrics::rtf_to_show(&std::fs::read(path)?, &title)?,
            "lyrics",
        ),
        "txt" => (
            text_lyrics::plain_text_to_show(
                &text_lyrics::decode_text(&std::fs::read(path)?)?,
                &title,
            )?,
            "lyrics",
        ),
        "show" => bail!(
            "Only VerseSync .show exports can be imported as files. Import FreeShow shows with Import Song Library."
        ),
        _ => bail!("This file format cannot be imported"),
    };
    if show.name.trim().is_empty() {
        show.name = title.into_owned();
    }
    Ok(ImportedShow::new(show, category, true))
}

/// The callers of [`import_file`] take one show, so a bundle of several songs has to
/// go through [`probundle::read_probundle`].
fn import_single_song_bundle(path: &Path) -> Result<ImportedShow> {
    let count = probundle::song_count(path)?;
    ensure!(
        count <= 1,
        "This ProPresenter bundle holds {count} songs. Import it from Settings › Import to add them all."
    );
    let mut song = None;
    probundle::read_probundle(path, |result| song = Some(result))?;
    song.context("This ProPresenter bundle has no .pro songs to import")?
}

#[cfg(test)]
pub(crate) struct TestDir(pub std::path::PathBuf);

#[cfg(test)]
impl TestDir {
    pub fn new() -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "canticle-import-{}-{stamp}-{counter}",
            std::process::id()
        ));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

#[cfg(test)]
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_text_pro_preserves_legacy_pro_and_rejects_binary_pro() {
        let dir = TestDir::new();
        let file = dir.0.join("Grace.PRO");
        let media = dir.0.join("media");
        std::fs::write(
            &file,
            b"{t: Amazing Grace}\n[G]Amazing grace, how sweet the sound",
        )
        .unwrap();
        let imported = import_file(&file, &media).unwrap();
        assert!(imported.lyrics);
        assert_eq!(imported.show.name, "Amazing Grace");
        assert_eq!(imported.category, "chordpro");

        std::fs::write(
            &file,
            b"<RVPresentationDocument><array key=\"groups\"></array></RVPresentationDocument>",
        )
        .unwrap();
        assert_eq!(import_file(&file, &media).unwrap().category, "propresenter");

        std::fs::write(&file, crate::pro7::fixtures::sample_song()).unwrap();
        let imported = import_file(&file, &media).unwrap();
        assert_eq!(imported.category, "propresenter");
        assert_eq!(imported.show.name, "Amazing Grace");
        assert_eq!(
            std::fs::read(&file).unwrap(),
            crate::pro7::fixtures::sample_song()
        );

        std::fs::write(&file, b"Hello\0world").unwrap();
        assert!(import_file(&file, &media)
            .unwrap_err()
            .to_string()
            .contains("not readable ProPresenter 7"));
    }

    #[test]
    fn routes_utf16_text_and_rtf_as_lyrics() {
        let dir = TestDir::new();
        let media = dir.0.join("media");
        let text = dir.0.join("Amazing Grace.txt");
        let utf16: Vec<_> = [0xff, 0xfe]
            .into_iter()
            .chain(
                "Amazing grace, how sweet the sound"
                    .encode_utf16()
                    .flat_map(u16::to_le_bytes),
            )
            .collect();
        std::fs::write(&text, utf16).unwrap();

        let rtf = dir.0.join("Amazing Grace.rtf");
        std::fs::write(&rtf, br"{\rtf1 Amazing grace, how sweet the sound}").unwrap();
        for (path, origin) in [(text, "text"), (rtf, "rtf")] {
            let imported = import_file(&path, &media).unwrap();
            assert!(imported.lyrics);
            assert_eq!(imported.show.origin.as_deref(), Some(origin));
            let line = &imported.show.slides["slide-1"].items[0]
                .lines
                .as_ref()
                .unwrap()[0];
            assert_eq!(line.text[0].value, "Amazing grace, how sweet the sound");
        }
    }

    #[test]
    fn keynote_files_and_packages_get_export_instructions() {
        let dir = TestDir::new();
        let file = dir.0.join("Grace.key");
        std::fs::create_dir(&file).unwrap();
        assert!(can_import(&file));
        let error = import_file(&file, &dir.0.join("media")).unwrap_err();
        assert!(error.to_string().contains("Keynote as PDF or PowerPoint"));
    }

    #[test]
    fn failed_image_import_removes_partial_media() {
        let dir = TestDir::new();
        let source = dir.0.join("Slides");
        std::fs::create_dir(&source).unwrap();
        image::RgbImage::new(2, 2)
            .save(source.join("1.png"))
            .unwrap();
        std::fs::write(source.join("2.png"), b"broken image").unwrap();
        let media = dir.0.join("media");
        assert!(import_file(&source, &media).is_err());
        assert!(!media.exists());
    }
}
