//! Public-domain demo content for the docs screenshots (see `fixtures/demo/README.md`)
//! and for `cargo run -p xtask -- try` (`--sample`).
//!
//! `PROWORSHIP_DEMO_LIB=/tmp/demo cargo test -p canticle-app seed_languages_demo_library -- --ignored`
//! `PROWORSHIP_DEMO_LIB=/tmp/demo cargo test -p canticle-app seed_sermon_demo_library -- --ignored`

use anyhow::Context;
use canticle_ai::sermon::{SermonLayout, SermonSlide};
#[cfg(test)]
use canticle_model::languages::{self, LanguageRole, SongLanguage};
use canticle_model::resplit::LyricSplit;
#[cfg(test)]
use canticle_model::resplit::DEFAULT_LINES_PER_SLIDE;
use canticle_model::Show;
use canticle_store::DataPaths;
use std::path::Path;

use super::library_actions::{
    add_plan_entry, add_show_to_plan_after, create_plan, create_show_with_lyrics, initialize,
    NewPlanEntry,
};
use super::{sermon_builder, sermon_styles};

/// Amazing Grace (John Newton, 1779). Public domain.
const AMAZING_GRACE: &str = "Amazing grace, how sweet the sound\nThat saved a wretch like me\n\nI once was lost, but now am found\nWas blind, but now I see\n\nThe Lord has promised good to me\nHis word my hope secures\n\nWhen we've been there ten thousand years\nBright shining as the sun";
/// Holy, Holy, Holy (Reginald Heber, 1826). Public domain.
const HOLY_HOLY_HOLY: &str = "Holy, holy, holy! Lord God Almighty\nEarly in the morning our song shall rise to Thee\n\nHoly, holy, holy! All the saints adore Thee\nCasting down their golden crowns around the glassy sea\n\nHoly, holy, holy! Though the darkness hide Thee\nThough the eye of sinful man Thy glory may not see";
/// Be Thou My Vision (traditional Irish, tr. Mary Byrne 1905 / Eleanor Hull 1912). Public domain.
const BE_THOU_MY_VISION: &str = "Be Thou my vision, O Lord of my heart\nNaught be all else to me, save that Thou art\n\nBe Thou my wisdom, and Thou my true word\nI ever with Thee and Thou with me, Lord\n\nHigh King of heaven, my victory won\nMay I reach heaven's joys, O bright heaven's sun";
const WELCOME: &str = "Welcome to worship\nWe're glad you're here";
/// Psalm 119:105, King James Version. Public domain.
const PSALM_119: &str =
    "Thy word is a lamp unto my feet, and a light unto my path.\nPsalm 119:105 KJV";

/// Fill `config_dir` with a sample Sunday service of public-domain hymns, a KJV reading
/// and the demo sermon. Leaves an existing library untouched. Writes only through the
/// resolved config and data folders, which `--sample` has already checked.
pub(super) fn seed_sample_service(config_dir: &Path) -> anyhow::Result<()> {
    let paths = canticle_store::resolve(Some(config_dir))?;
    initialize(&paths)?;
    if !canticle_store::list_shows(&paths)?.is_empty() {
        return Ok(());
    }

    let welcome = song(&paths, "01 - Welcome & Worship", WELCOME)?;
    let grace = song(&paths, "Amazing Grace", AMAZING_GRACE)?;
    let holy = song(&paths, "Holy Holy Holy", HOLY_HOLY_HOLY)?;
    let vision = song(&paths, "Be Thou My Vision", BE_THOU_MY_VISION)?;
    // Show files are named `<name>.show`; Windows rejects ':' in filenames.
    let scripture = song(&paths, "Psalm 119", PSALM_119)?;
    let sermon_id = register(&paths, &sermon(), Some(sermon_builder::CATEGORY))?;

    let plan = create_plan(&paths, "Sunday Morning Service")?;
    add_plan_entry(&paths, &plan, NewPlanEntry::Placeholder("Countdown"), None)?;
    add_show_to_plan_after(&paths, &plan, &welcome, None)?;
    add_plan_entry(&paths, &plan, NewPlanEntry::Header("Worship"), None)?;
    add_show_to_plan_after(&paths, &plan, &grace, None)?;
    add_show_to_plan_after(&paths, &plan, &holy, None)?;
    add_show_to_plan_after(&paths, &plan, &vision, None)?;
    add_plan_entry(&paths, &plan, NewPlanEntry::Header("Scripture"), None)?;
    add_show_to_plan_after(&paths, &plan, &scripture, None)?;
    add_plan_entry(&paths, &plan, NewPlanEntry::Header("Message"), None)?;
    add_show_to_plan_after(&paths, &plan, &sermon_id, None)?;
    Ok(())
}

fn song(paths: &DataPaths, name: &str, lyrics: &str) -> anyhow::Result<String> {
    Ok(create_show_with_lyrics(paths, name, lyrics, LyricSplit::WholeSection)?.0)
}

/// "Holy, Holy, Holy" (Reginald Heber, 1826), stanzas 1 and 3 in half-lines, in each demo language.
/// Keyed by the song-language code; a `-Latn` suffix marks a transliteration.
#[cfg(test)]
const HOLY: &[(&str, &str)] = &[
    (
        "en",
        include_str!("../fixtures/demo/holy-holy-holy/en/Holy Holy Holy.txt"),
    ),
    (
        "es",
        include_str!("../fixtures/demo/holy-holy-holy/es/Holy Holy Holy.txt"),
    ),
    (
        "hi",
        include_str!("../fixtures/demo/holy-holy-holy/hi/Holy Holy Holy.txt"),
    ),
    (
        "hi-Latn",
        include_str!("../fixtures/demo/holy-holy-holy/hi-Latn/Holy Holy Holy.txt"),
    ),
    (
        "ml",
        include_str!("../fixtures/demo/holy-holy-holy/ml/Holy Holy Holy.txt"),
    ),
    (
        "ml-Latn",
        include_str!("../fixtures/demo/holy-holy-holy/ml-Latn/Holy Holy Holy.txt"),
    ),
];

#[cfg(test)]
fn holy(code: &str) -> &'static str {
    HOLY.iter()
        .find_map(|&(c, text)| (c == code).then_some(text))
        .expect("demo language exists")
}

#[cfg(test)]
fn language(code: &str, role: LanguageRole) -> SongLanguage {
    let base = code.strip_suffix("-Latn").unwrap_or(code);
    let name = languages::language_name(base);
    SongLanguage {
        code: code.to_owned(),
        name: if role == LanguageRole::Transliteration {
            format!("{name} (transliteration)")
        } else {
            name.to_owned()
        },
        role,
        draft: false,
        reviewed: Vec::new(),
    }
}

/// A multi-language "Holy, Holy, Holy" with these languages, built the way
/// New Multi-language Song builds one.
#[cfg(test)]
fn holy_song(name: &str, languages_: &[(&str, LanguageRole)]) -> Show {
    let songs: Vec<_> = languages_
        .iter()
        .map(|(code, _)| languages::parse_sections(holy(code)))
        .collect();
    let languages_: Vec<_> = languages_
        .iter()
        .map(|&(code, role)| language(code, role))
        .collect();
    let rows = languages::align(&songs);
    languages::build_song(
        name,
        &languages_,
        &rows,
        LyricSplit::Fixed(DEFAULT_LINES_PER_SLIDE),
    )
}

#[cfg(test)]
fn hindi() -> Show {
    holy_song(
        "Holy Holy Holy (Hindi)",
        &[
            ("hi", LanguageRole::Primary),
            ("hi-Latn", LanguageRole::Transliteration),
            ("en", LanguageRole::Translation),
        ],
    )
}

#[cfg(test)]
fn malayalam() -> Show {
    holy_song(
        "Holy Holy Holy (Malayalam)",
        &[
            ("ml", LanguageRole::Primary),
            ("ml-Latn", LanguageRole::Transliteration),
            ("en", LanguageRole::Translation),
        ],
    )
}

#[cfg(test)]
fn spanish() -> Show {
    holy_song(
        "Holy Holy Holy (Spanish)",
        &[
            ("en", LanguageRole::Primary),
            ("es", LanguageRole::Translation),
        ],
    )
}

/// The demo sermon: KJV scripture (public domain) and our own short points.
fn sermon_slides() -> Vec<SermonSlide> {
    let slide = |layout, blocks: &[&str]| SermonSlide {
        layout,
        blocks: blocks.iter().map(|&b| b.to_owned()).collect(),
        notes: String::new(),
    };
    vec![
        slide(SermonLayout::Title, &["A Lamp unto My Feet", "Psalm 119"]),
        slide(
            SermonLayout::Scripture,
            &[
                "Psalm 119:105 KJV",
                "Thy word is a lamp unto my feet, and a light unto my path.",
            ],
        ),
        slide(
            SermonLayout::MainPoint,
            &["God gives enough light for the next step."],
        ),
        slide(
            SermonLayout::HeadingBullets,
            &[
                "Walking by His Light",
                "Read it daily",
                "Trust it fully",
                "Live it out",
            ],
        ),
        slide(
            SermonLayout::Quote,
            &[
                "The entrance of thy words giveth light; it giveth understanding unto the simple.",
                "Psalm 119:130 KJV",
            ],
        ),
        slide(SermonLayout::Closing, &["Go in peace."]),
    ]
}

fn sermon() -> Show {
    let style = sermon_styles::style_by_id("vintage-harvest").expect("style exists");
    sermon_builder::build_show(
        "A Lamp unto My Feet",
        style,
        &sermon_slides(),
        &Default::default(),
    )
    .expect("sermon builds")
}

fn register(paths: &DataPaths, show: &Show, category: Option<&str>) -> anyhow::Result<String> {
    let id = show.id.clone().unwrap_or_else(super::uid);
    canticle_store::register_new_show(paths, &id, show, category)
        .with_context(|| format!("registering {}", show.name))?;
    Ok(id)
}

/// An empty library at `PROWORSHIP_DEMO_LIB`.
#[cfg(test)]
fn demo_library() -> DataPaths {
    let root = std::path::PathBuf::from(
        std::env::var("PROWORSHIP_DEMO_LIB").expect("set PROWORSHIP_DEMO_LIB"),
    );
    let _ = std::fs::remove_dir_all(&root);
    let paths = DataPaths {
        config_dir: root.clone(),
        data_dir: root,
    };
    initialize(&paths).unwrap();
    paths
}

#[cfg(test)]
use super::library_actions::add_show_to_plan;

#[test]
fn sample_service_seeds_public_domain_shows_and_a_plan() {
    let dir = std::env::temp_dir().join(format!("canticle-sample-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    if let Ok(real) = canticle_store::paths::default_config_dir() {
        assert!(
            !dir.starts_with(&real),
            "sample seed must not write the real library"
        );
    }
    seed_sample_service(&dir).unwrap();
    let paths = DataPaths {
        config_dir: dir.clone(),
        data_dir: dir.clone(),
    };
    let shows = canticle_store::list_shows(&paths).unwrap();
    let names: Vec<_> = shows.values().map(|show| show.name.as_str()).collect();
    for expected in [
        "01 - Welcome & Worship",
        "Amazing Grace",
        "Holy Holy Holy",
        "Be Thou My Vision",
        "Psalm 119",
        "A Lamp unto My Feet",
    ] {
        assert!(names.contains(&expected), "missing {expected} in {names:?}");
    }
    for name in &names {
        assert!(
            !name.contains([':', '<', '>', '"', '|', '?', '*', '/', '\\']),
            "sample show name {name:?} is not a portable filename"
        );
    }
    let projects = canticle_store::load_projects(&paths).unwrap();
    let plan = projects
        .projects
        .values()
        .find(|plan| plan.name == "Sunday Morning Service")
        .expect("sample plan");
    assert!(plan.shows.len() >= 8, "plan has the service items");
    // A second seed must not duplicate the library.
    seed_sample_service(&dir).unwrap();
    assert_eq!(
        canticle_store::list_shows(&paths).unwrap().len(),
        shows.len()
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn every_demo_language_lines_up_with_the_english() {
    let english = languages::parse_sections(holy("en"));
    assert_eq!(english.len(), 2);
    for &(code, text) in HOLY {
        let sections = languages::parse_sections(text);
        assert_eq!(sections.len(), english.len(), "{code}");
        for (section, en) in sections.iter().zip(&english) {
            assert_eq!(section.label, en.label, "{code}");
            assert_eq!(
                section.lines.len(),
                en.lines.len(),
                "{code} {}",
                section.label
            );
        }
    }
}

#[test]
fn demo_songs_tag_every_language_on_every_slide() {
    for (show, codes) in [
        (hindi(), &["hi", "hi-Latn", "en"][..]),
        (malayalam(), &["ml", "ml-Latn", "en"][..]),
        (spanish(), &["en", "es"][..]),
    ] {
        let found: Vec<_> = languages::song_languages(&show)
            .into_iter()
            .map(|l| l.code)
            .collect();
        assert_eq!(found, codes);
        // Two stanzas of eight half-lines, two lines per slide.
        assert_eq!(show.slides.len(), 8, "{}", show.name);
        for slide in show.slides.values() {
            let tagged: Vec<_> = slide
                .items
                .iter()
                .filter_map(languages::item_language)
                .collect();
            assert_eq!(tagged.len(), codes.len(), "{}", show.name);
        }
    }
}

#[test]
fn demo_sermon_uses_every_slide() {
    let show = sermon();
    assert_eq!(show.slides.len(), sermon_slides().len());
    assert_eq!(show.category.as_deref(), Some(sermon_builder::CATEGORY));
}

/// The library for song-languages-output.png: the three versions in one plan.
#[test]
#[ignore = "writes a demo library for screenshots"]
fn seed_languages_demo_library() {
    let paths = demo_library();
    let plan = create_plan(&paths, "Sunday Evening Service").unwrap();
    add_plan_entry(&paths, &plan, NewPlanEntry::Header("Worship"), None).unwrap();
    // Hindi sorts first in the Library, so --output presents it.
    for show in [hindi(), malayalam(), spanish()] {
        let id = register(&paths, &show, Some("Songs")).unwrap();
        add_show_to_plan(&paths, &plan, &id).unwrap();
    }
    println!("seeded {}", paths.config_dir.display());
}

/// The library for sermon-live.png: a few hymns and a sermon, selected first.
#[test]
#[ignore = "writes a demo library for screenshots"]
fn seed_sermon_demo_library() {
    let paths = demo_library();
    let grace = "Amazing grace, how sweet the sound\nThat saved a wretch like me\n\nI once was lost, but now am found\nWas blind, but now I see";
    let vision = "Be Thou my vision, O Lord of my heart\nNaught be all else to me, save that Thou art\n\nBe Thou my wisdom, and Thou my true word\nI ever with Thee and Thou with me, Lord";
    let grace = create_show_with_lyrics(&paths, "Amazing Grace", grace, LyricSplit::WholeSection)
        .unwrap()
        .0;
    let vision = create_show_with_lyrics(
        &paths,
        "Be Thou My Vision",
        vision,
        LyricSplit::WholeSection,
    )
    .unwrap()
    .0;
    let sermon = register(&paths, &sermon(), Some(sermon_builder::CATEGORY)).unwrap();
    let plan = create_plan(&paths, "Sunday Morning Service").unwrap();
    add_plan_entry(&paths, &plan, NewPlanEntry::Header("Worship"), None).unwrap();
    add_show_to_plan(&paths, &plan, &grace).unwrap();
    add_show_to_plan(&paths, &plan, &vision).unwrap();
    add_plan_entry(&paths, &plan, NewPlanEntry::Header("Message"), None).unwrap();
    add_show_to_plan(&paths, &plan, &sermon).unwrap();
    println!("seeded {}", paths.config_dir.display());
}
