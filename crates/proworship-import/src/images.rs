//! Single images and folders of images as background-only shows.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use proworship_model::Show;

use crate::show_builder::{append_slide, new_show};

pub(crate) const EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "jfif", "gif", "bmp", "webp"];

pub fn images_to_show(source: &Path, title: &str, media_dir: &Path) -> Result<Show> {
    let mut images = if source.is_dir() {
        let mut images = Vec::new();
        for entry in source.read_dir()? {
            let path = entry?.path();
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if !name.starts_with('.') && is_image(&path) && path.is_file() {
                images.push(path);
            }
        }
        images
    } else {
        vec![source.to_owned()]
    };
    ensure!(
        !images.is_empty(),
        "No supported images found in the folder"
    );
    images.sort_by(|a, b| {
        let a = a.file_name().unwrap_or_default().to_string_lossy();
        let b = b.file_name().unwrap_or_default().to_string_lossy();
        natural_cmp(&a.to_lowercase(), &b.to_lowercase()).then_with(|| a.cmp(&b))
    });

    let mut show = new_show(title, "images");
    for (index, source) in images.iter().enumerate() {
        let name = source.file_name().unwrap_or_default().to_string_lossy();
        let bytes = std::fs::read(source).with_context(|| format!("Could not read {name}"))?;
        let path = save_image(&bytes, media_dir, index + 1)
            .with_context(|| format!("Could not import {name}"))?
            .with_context(|| format!("{name} is not a supported raster image"))?;
        append_slide(&mut show, None, None, Vec::new(), Some((&path, &name)));
    }
    Ok(show)
}

fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

/// Store an owned copy using an extension the background renderer can decode.
pub(crate) fn save_image(bytes: &[u8], dir: &Path, number: usize) -> Result<Option<PathBuf>> {
    use image::ImageFormat;
    let Ok(format) = image::guess_format(bytes) else {
        return Ok(None);
    };
    let extension = match format {
        ImageFormat::Png => "png",
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Gif => "gif",
        ImageFormat::Bmp => "bmp",
        ImageFormat::WebP => "webp",
        _ => return Ok(None),
    };
    // Validate now so a corrupt image doesn't become a blank slide at presentation time.
    image::load_from_memory_with_format(bytes, format)?;
    let path = dir.join(format!("image-{number}.{extension}"));
    std::fs::write(&path, bytes)?;
    Ok(Some(path))
}

fn natural_cmp(mut a: &str, mut b: &str) -> Ordering {
    while !a.is_empty() && !b.is_empty() {
        let (ac, bc) = (a.as_bytes()[0], b.as_bytes()[0]);
        if ac.is_ascii_digit() && bc.is_ascii_digit() {
            let a_end = a.find(|c: char| !c.is_ascii_digit()).unwrap_or(a.len());
            let b_end = b.find(|c: char| !c.is_ascii_digit()).unwrap_or(b.len());
            let a_digits = a[..a_end].trim_start_matches('0');
            let b_digits = b[..b_end].trim_start_matches('0');
            let order = a_digits
                .len()
                .cmp(&b_digits.len())
                .then_with(|| a_digits.cmp(b_digits));
            if order != Ordering::Equal {
                return order;
            }
            a = &a[a_end..];
            b = &b[b_end..];
        } else {
            let (ac, bc) = (a.chars().next().unwrap(), b.chars().next().unwrap());
            if ac != bc {
                return ac.cmp(&bc);
            }
            a = &a[ac.len_utf8()..];
            b = &b[bc.len_utf8()..];
        }
    }
    a.len().cmp(&b.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{file::TestDir, import_file};
    use proworship_model::LayoutCursor;

    #[test]
    fn folders_sort_naturally_and_copy_images_into_the_media_directory() {
        let root = TestDir::new();
        let source = root.0.join("Hymns");
        std::fs::create_dir(&source).unwrap();
        for name in ["Slide10.png", "slide2.png", "slide1.png", ".hidden.png"] {
            image::RgbImage::new(2, 2).save(source.join(name)).unwrap();
        }
        std::fs::write(source.join("lyrics.txt"), "Amazing Grace").unwrap();

        let imported = import_file(&source, &root.0.join("media")).unwrap();
        assert!(!imported.lyrics);
        let show = imported.show;
        let slides = LayoutCursor::new(&show).unwrap().resolve_all(&show);
        let names: Vec<_> = slides
            .iter()
            .map(|slide| &show.media[slide.background.unwrap()])
            .map(|media| media.name.as_deref().unwrap())
            .collect();
        assert_eq!(names, ["slide1.png", "slide2.png", "Slide10.png"]);
        assert!(slides.iter().all(|slide| slide.slide.items.is_empty()));
        for media in show.media.values() {
            let path = Path::new(media.path.as_deref().unwrap());
            assert!(path.starts_with(root.0.join("media")));
            assert!(path.is_file());
        }
        let single = import_file(&source.join("slide2.png"), &root.0.join("single")).unwrap();
        assert_eq!(single.show.name, "slide2");
        assert_eq!(single.show.slides.len(), 1);
    }
}
