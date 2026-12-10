//! Shared font discovery for slide rendering and the slide editor.

use std::sync::{Arc, OnceLock};

use glyphon::cosmic_text::fontdb::{FaceInfo, Family, Query, Source, Style, Weight};
use glyphon::{cosmic_text::fontdb, FontSystem};

pub const DEFAULT_FONT: &str = "Bebas Neue";
const BEBAS_NEUE: &[u8] = include_bytes!("../../proworship-app/assets/fonts/BebasNeue-Regular.ttf");

pub struct Recommendation {
    pub name: &'static str,
    pub css_family: &'static str,
}

pub const RECOMMENDED: [Recommendation; 5] = [
    Recommendation {
        name: DEFAULT_FONT,
        css_family: DEFAULT_FONT,
    },
    Recommendation {
        name: "Helvetica",
        css_family: "Helvetica Neue, Helvetica, Bebas Neue",
    },
    Recommendation {
        name: "Tahoma",
        css_family: "Tahoma, Bebas Neue",
    },
    Recommendation {
        name: "Coolvetica",
        css_family: "Coolvetica, Bebas Neue",
    },
    Recommendation {
        name: "Dharma Gothic",
        css_family: "Dharma Gothic, Bebas Neue",
    },
];

struct Catalog {
    database: fontdb::Database,
    locale: String,
    options: [Option<fontdb::ID>; RECOMMENDED.len()],
}

fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut fonts = FontSystem::new();
        // Use the bundled version consistently even if another Bebas Neue is installed.
        let duplicates: Vec<_> = fonts
            .db()
            .faces()
            .filter(|face| face.families.iter().any(|(name, _)| name == DEFAULT_FONT))
            .map(|face| face.id)
            .collect();
        let db = fonts.db_mut();
        for id in duplicates {
            db.remove_face(id);
        }
        db.load_font_source(Source::Binary(Arc::new(BEBAS_NEUE)));
        let options = [
            query(db, DEFAULT_FONT, Weight::NORMAL).map(|face| face.id),
            bold_face(db, "Helvetica Neue").or_else(|| bold_face(db, "Helvetica")),
            bold_face(db, "Tahoma"),
            display_face(db, "Coolvetica"),
            display_face(db, "Dharma Gothic"),
        ];
        let options = options.map(|id| {
            let id = id?;
            let weight = fonts.db().face(id)?.weight;
            fonts.get_font(id, weight).map(|_| id)
        });
        let (locale, database) = fonts.into_locale_and_db();
        Catalog {
            database,
            locale,
            options,
        }
    })
}

fn query<'a>(db: &'a fontdb::Database, family: &str, weight: Weight) -> Option<&'a FaceInfo> {
    db.face(db.query(&Query {
        families: &[Family::Name(family)],
        weight,
        ..Default::default()
    })?)
}

fn bold_face(db: &fontdb::Database, family: &str) -> Option<fontdb::ID> {
    let face = query(db, family, Weight::BOLD)?;
    (face.style == Style::Normal && face.weight.0 >= 600).then_some(face.id)
}

fn display_face(db: &fontdb::Database, family: &str) -> Option<fontdb::ID> {
    db.faces()
        .filter(|face| {
            face.style == Style::Normal
                && face.weight.0 >= 400
                && face.families.iter().any(|(name, _)| {
                    name.eq_ignore_ascii_case(family)
                        || (family == "Dharma Gothic" && name.starts_with("Dharma Gothic "))
                })
        })
        .min_by_key(|face| {
            (
                face.weight.0.abs_diff(700),
                face.stretch != fontdb::Stretch::Normal,
            )
        })
        .map(|face| face.id)
}

pub(crate) fn font_system() -> FontSystem {
    let catalog = catalog();
    FontSystem::new_with_locale_and_db(catalog.locale.clone(), catalog.database.clone())
}

pub fn recommendation(families: &str) -> Option<&'static Recommendation> {
    RECOMMENDED.iter().find(|font| {
        font.css_family.eq_ignore_ascii_case(families) || font.name.eq_ignore_ascii_case(families)
    })
}

fn face(font: &Recommendation) -> Option<&'static FaceInfo> {
    let catalog = catalog();
    let index = RECOMMENDED
        .iter()
        .position(|entry| entry.name == font.name)?;
    catalog.database.face(catalog.options[index]?)
}

pub fn installed(font: &Recommendation) -> bool {
    face(font).is_some()
}

pub fn system_families() -> &'static [String] {
    static FAMILIES: OnceLock<Vec<String>> = OnceLock::new();
    FAMILIES.get_or_init(|| {
        let mut names: Vec<_> = catalog()
            .database
            .faces()
            .filter_map(|face| face.families.first().map(|(name, _)| name.clone()))
            .filter(|name| !name.starts_with('.') && recommendation(name).is_none())
            .collect();
        names.sort_unstable_by_key(|name| name.to_lowercase());
        names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        names
    })
}

/// Returns the font bytes and collection index for the slide editor.
pub fn font_data(families: &str, bold: bool) -> Option<(Vec<u8>, u32)> {
    let catalog = catalog();
    let weight = if bold { Weight::BOLD } else { Weight::NORMAL };
    let face = if let Some((family, weight)) = resolve_font(families) {
        query(&catalog.database, family, weight)
    } else {
        let family = proworship_styles::first_font_family(families);
        query(&catalog.database, family, weight)
    }?;
    catalog
        .database
        .with_face_data(face.id, |data, index| (data.to_vec(), index))
}

pub(crate) fn resolve_font(families: &str) -> Option<(&'static str, Weight)> {
    let font = recommendation(families)?;
    // Existing CSS that explicitly names Helvetica keeps asking for that family.
    // The preset uses the full family list to express its preference for Neue.
    if families.eq_ignore_ascii_case("Helvetica") && installed(font) {
        return None;
    }
    let face = face(font).or_else(|| face(&RECOMMENDED[0]))?;
    Some((face.families.first()?.0.as_str(), face.weight))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_bebas_neue_is_available_as_a_real_face() {
        assert_eq!(
            resolve_font(DEFAULT_FONT),
            Some((DEFAULT_FONT, Weight::NORMAL))
        );
        assert!(font_data(DEFAULT_FONT, false).is_some());
    }
}
