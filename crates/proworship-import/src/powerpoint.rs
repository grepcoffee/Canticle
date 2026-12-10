//! Extracts paragraph text and the main raster picture from each PPTX slide.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

use anyhow::{bail, ensure, Context, Result};
use proworship_model::Show;
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::ResolveResult;
use quick_xml::{reader::NsReader, XmlVersion};
use zip::{result::ZipError, ZipArchive};

use crate::images::save_image;
use crate::show_builder::{append_slide, new_show, text_item};

const PRESENTATION: &str = "ppt/presentation.xml";
const PRESENTATION_NS: &[&str] = &[
    "http://schemas.openxmlformats.org/presentationml/2006/main",
    "http://purl.oclc.org/ooxml/presentationml/main",
];
const DRAWING_NS: &[&str] = &[
    "http://schemas.openxmlformats.org/drawingml/2006/main",
    "http://purl.oclc.org/ooxml/drawingml/main",
];

pub fn pptx_to_show(path: &Path, title: &str, media_dir: &Path) -> Result<Show> {
    let mut archive =
        ZipArchive::new(File::open(path)?).context("Could not open the PowerPoint archive")?;
    let agenda = required_xml(&mut archive, PRESENTATION)?;
    let order = slide_order(&agenda)?;
    ensure!(!order.is_empty(), "The PowerPoint has no slides");
    let presentation_rels = relationships(&mut archive, PRESENTATION)?;
    let mut show = new_show(title, "powerpoint");
    for (index, id) in order.iter().enumerate() {
        let part = presentation_rels
            .get(id)
            .with_context(|| format!("Missing PowerPoint slide relationship {id}"))?;
        let slide = required_xml(&mut archive, part)?;
        let (lines, picture) = slide_content(&slide)?;
        let image = match picture {
            Some(id) => {
                let rels = relationships(&mut archive, part)?;
                match rels.get(&id) {
                    Some(target) => {
                        let bytes = read_part(&mut archive, target)?
                            .with_context(|| format!("Missing PowerPoint picture {target}"))?;
                        save_image(&bytes, media_dir, index + 1)?
                    }
                    None => None, // Linked pictures can point outside the presentation.
                }
            }
            None => None,
        };
        let items = if lines.iter().all(|line| line.trim().is_empty()) {
            Vec::new()
        } else {
            vec![text_item(
                &lines,
                "font-size:64px;color:#FFFFFF;text-shadow:3px 4px #000000;",
            )]
        };
        let label = format!("Slide {}", index + 1);
        append_slide(
            &mut show,
            None,
            None,
            items,
            image.as_deref().map(|path| (path, label.as_str())),
        );
    }
    Ok(show)
}

fn required_xml<R: Read + Seek>(archive: &mut ZipArchive<R>, part: &str) -> Result<String> {
    let bytes = read_part(archive, part)?
        .with_context(|| format!("Missing {part} in the PowerPoint archive"))?;
    Ok(String::from_utf8(bytes).with_context(|| format!("{part} is not UTF-8 XML"))?)
}

fn read_part<R: Read + Seek>(archive: &mut ZipArchive<R>, part: &str) -> Result<Option<Vec<u8>>> {
    const MAX_PART_BYTES: u64 = 128 * 1024 * 1024;
    let file = match archive.by_name(part) {
        Ok(file) => file,
        Err(ZipError::FileNotFound) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    ensure!(
        file.size() <= MAX_PART_BYTES,
        "{part} is too large to import"
    );
    let mut bytes = Vec::new();
    file.take(MAX_PART_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_PART_BYTES,
        "{part} is too large to import"
    );
    Ok(Some(bytes))
}

fn relationships<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    part: &str,
) -> Result<HashMap<String, String>> {
    let (parent, file) = part
        .rsplit_once('/')
        .context("PowerPoint part has no parent")?;
    let rels_path = format!("{parent}/_rels/{file}.rels");
    let Some(bytes) = read_part(archive, &rels_path)? else {
        return Ok(HashMap::new());
    };
    let xml = String::from_utf8(bytes)?;
    let mut reader = NsReader::from_str(&xml);
    let mut rels = HashMap::new();
    loop {
        match reader.read_event()? {
            Event::Start(tag) | Event::Empty(tag)
                if tag.local_name().as_ref() == "Relationship" =>
            {
                if attribute(&tag, "TargetMode")?.as_deref() == Some("External") {
                    continue;
                }
                let id = attribute(&tag, "Id")?.context("PowerPoint relationship has no ID")?;
                let target =
                    attribute(&tag, "Target")?.context("PowerPoint relationship has no target")?;
                rels.insert(id, resolve_part(parent, &target)?);
            }
            Event::Eof => return Ok(rels),
            _ => {}
        }
    }
}

fn resolve_part(parent: &str, target: &str) -> Result<String> {
    let (mut parts, target) = if let Some(absolute) = target.strip_prefix('/') {
        (Vec::new(), absolute)
    } else {
        (parent.split('/').collect(), target)
    };
    for component in target.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                parts
                    .pop()
                    .context("PowerPoint target points outside the archive")?;
            }
            component => parts.push(component),
        }
    }
    Ok(parts.join("/"))
}

fn attribute(tag: &BytesStart<'_>, name: &str) -> Result<Option<String>> {
    Ok(tag
        .try_get_attribute(name)?
        .map(|attribute| {
            attribute
                .normalized_value(XmlVersion::Implicit1_0)
                .map(|value| value.into_owned())
        })
        .transpose()?)
}

fn relationship_id(
    reader: &NsReader<&[u8]>,
    tag: &BytesStart<'_>,
    name: &str,
) -> Result<Option<String>> {
    for attribute in tag.attributes() {
        let attribute = attribute?;
        let (namespace, local) = reader.resolver().resolve_attribute(attribute.key);
        if local.as_ref() == name
            && matches!(namespace, ResolveResult::Bound(ns) if matches!(
                ns.as_ref(),
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
                    | "http://purl.oclc.org/ooxml/officeDocument/relationships"
            ))
        {
            return Ok(Some(
                attribute
                    .normalized_value(XmlVersion::Implicit1_0)?
                    .into_owned(),
            ));
        }
    }
    Ok(None)
}

fn in_namespace(
    reader: &NsReader<&[u8]>,
    name: quick_xml::name::QName<'_>,
    namespaces: &[&str],
) -> bool {
    let (resolved, _) = reader.resolver().resolve_element(name);
    matches!(resolved, ResolveResult::Bound(ns) if namespaces.contains(&ns.as_ref()))
}

fn slide_order(xml: &str) -> Result<Vec<String>> {
    let mut reader = NsReader::from_str(xml);
    let mut in_slide_list = false;
    let mut order = Vec::new();
    loop {
        match reader.read_event()? {
            Event::Start(tag) | Event::Empty(tag)
                if in_namespace(&reader, tag.name(), PRESENTATION_NS) =>
            {
                match tag.local_name().as_ref() {
                    "sldIdLst" => in_slide_list = true,
                    "sldId" if in_slide_list => order.push(
                        relationship_id(&reader, &tag, "id")?
                            .context("PowerPoint slide has no relationship ID")?,
                    ),
                    _ => {}
                }
            }
            Event::End(tag)
                if tag.local_name().as_ref() == "sldIdLst"
                    && in_namespace(&reader, tag.name(), PRESENTATION_NS) =>
            {
                return Ok(order);
            }
            Event::Eof => return Ok(order),
            _ => {}
        }
    }
}

#[derive(Default)]
struct Picture {
    id: Option<String>,
    area: u128,
}

fn slide_content(xml: &str) -> Result<(Vec<String>, Option<String>)> {
    let mut reader = NsReader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;
    let mut lines = Vec::new();
    let mut paragraph = None;
    let mut in_text = false;
    let mut picture: Option<Picture> = None;
    let mut main_picture = Picture::default();
    let mut in_background = false;
    let mut background = None;
    loop {
        match reader.read_event()? {
            Event::Start(tag) => {
                let local = tag.local_name();
                let name = local.as_ref();
                if in_namespace(&reader, tag.name(), PRESENTATION_NS) {
                    match name {
                        "pic" => picture = Some(Picture::default()),
                        "bg" => in_background = true,
                        _ => {}
                    }
                } else if in_namespace(&reader, tag.name(), DRAWING_NS) {
                    match name {
                        "p" => paragraph = Some(String::new()),
                        "t" => in_text = true,
                        "br" => {
                            if let Some(text) = &mut paragraph {
                                lines.push(std::mem::take(text));
                            }
                        }
                        "blip" => {
                            let id = relationship_id(&reader, &tag, "embed")?;
                            if let Some(pic) = &mut picture {
                                pic.id = id;
                            } else if in_background {
                                background = id;
                            }
                        }
                        "ext" => {
                            if let Some(pic) = &mut picture {
                                let extent = |key| -> Result<u128> {
                                    Ok(attribute(&tag, key)?
                                        .and_then(|n| n.parse::<u64>().ok())
                                        .map_or(0, u128::from))
                                };
                                pic.area = pic.area.max(extent("cx")? * extent("cy")?);
                            }
                        }
                        _ => {}
                    }
                }
            }
            Event::End(tag) if in_namespace(&reader, tag.name(), DRAWING_NS) => {
                match tag.local_name().as_ref() {
                    "p" => {
                        if let Some(text) = paragraph.take() {
                            lines.push(text);
                        }
                        in_text = false;
                    }
                    "t" => in_text = false,
                    _ => {}
                }
            }
            Event::End(tag) if in_namespace(&reader, tag.name(), PRESENTATION_NS) => {
                match tag.local_name().as_ref() {
                    "pic" => {
                        if let Some(pic) = picture.take() {
                            if pic.id.is_some()
                                && (main_picture.id.is_none() || pic.area > main_picture.area)
                            {
                                main_picture = pic;
                            }
                        }
                    }
                    "bg" => in_background = false,
                    _ => {}
                }
            }
            Event::Text(text) if in_text => {
                if let Some(paragraph) = &mut paragraph {
                    paragraph.push_str(text.as_ref());
                }
            }
            Event::CData(text) if in_text => {
                if let Some(paragraph) = &mut paragraph {
                    paragraph.push_str(text.as_ref());
                }
            }
            Event::GeneralRef(reference) if in_text => {
                if let Some(paragraph) = &mut paragraph {
                    if let Some(character) = reference.resolve_char_ref()? {
                        paragraph.push(character);
                    } else if let Some(value) =
                        quick_xml::escape::resolve_predefined_entity(reference.as_ref())
                    {
                        paragraph.push_str(value);
                    } else {
                        bail!("Unknown PowerPoint XML entity &{};", reference.as_ref());
                    }
                }
            }
            Event::Eof => return Ok((lines, main_picture.id.or(background))),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{file::TestDir, import_file};
    use image::ImageEncoder;
    use proworship_model::LayoutCursor;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    #[test]
    fn reads_presentation_order_paragraphs_runs_entities_and_the_largest_picture() {
        let root = TestDir::new();
        let file = root.0.join("Amazing Grace.pptx");
        let mut zip = zip::ZipWriter::new(File::create(&file).unwrap());
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&[255, 0, 0], 1, 1, image::ExtendedColorType::Rgb8)
            .unwrap();
        let ns = r#"xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:rel="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;
        let presentation = format!(
            r#"<p:presentation {ns}><p:sldIdLst><p:sldId id="99" rel:id="two"/><p:sldId id="42" rel:id="one"/></p:sldIdLst></p:presentation>"#
        );
        let first = format!(
            r#"<p:sld {ns}><a:p><a:r><a:t>Was blind, but now I see</a:t></a:r></a:p></p:sld>"#
        );
        let second = format!(
            r#"<p:sld {ns}><a:p><a:r><a:t>Amazing grace, </a:t></a:r><a:r><a:t>how sweet the sound&#33;</a:t></a:r></a:p><a:p><a:r><a:t>That saved a wretch like me</a:t></a:r><a:br/><a:r><a:t>I once was lost &amp; now am found</a:t></a:r></a:p><p:pic><a:blip rel:embed="tiny"/><a:xfrm><a:ext cx="5" cy="5"/></a:xfrm></p:pic><p:pic><a:blip rel:embed="picture"/><a:xfrm><a:ext cx="10" cy="20"/></a:xfrm></p:pic></p:sld>"#
        );
        for (name, content) in [
            (PRESENTATION, presentation.as_bytes()),
            ("ppt/_rels/presentation.xml.rels", br#"<Relationships><Relationship Id="one" Target="slides/slide1.xml"/><Relationship Id="two" Target="/ppt/slides/slide2.xml"/></Relationships>"#),
            ("ppt/slides/slide1.xml", first.as_bytes()),
            ("ppt/slides/slide2.xml", second.as_bytes()),
            ("ppt/slides/_rels/slide2.xml.rels", br#"<Relationships><Relationship Id="picture" Target="../media/image.png"/></Relationships>"#),
            ("ppt/media/image.png", &png),
        ] {
            zip.start_file(name, SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)).unwrap();
            zip.write_all(content).unwrap();
        }
        zip.finish().unwrap();

        let imported = import_file(&file, &root.0.join("media")).unwrap();
        assert!(!imported.lyrics);
        let show = imported.show;
        let slides = LayoutCursor::new(&show).unwrap().resolve_all(&show);
        let lines: Vec<_> = slides[0].slide.items[0]
            .lines
            .as_ref()
            .unwrap()
            .iter()
            .map(|line| line.text[0].value.as_str())
            .collect();
        assert_eq!(
            lines,
            [
                "Amazing grace, how sweet the sound!",
                "That saved a wretch like me",
                "I once was lost & now am found"
            ]
        );
        let background = &show.media[slides[0].background.unwrap()];
        assert!(Path::new(background.path.as_ref().unwrap()).is_file());
        assert!(slides[1].background.is_none());
        assert_eq!(
            slides[1].slide.items[0].lines.as_ref().unwrap()[0].text[0].value,
            "Was blind, but now I see"
        );
    }
}
