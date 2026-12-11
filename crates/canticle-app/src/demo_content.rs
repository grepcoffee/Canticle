//! Public-domain demo content for the docs screenshots (see `fixtures/demo/README.md`).
//!
//! `PROWORSHIP_DEMO_LIB=/tmp/demo cargo test -p canticle-app seed_languages_demo_library -- --ignored`
//! `PROWORSHIP_DEMO_LIB=/tmp/demo cargo test -p canticle-app seed_sermon_demo_library -- --ignored`

use canticle_ai::sermon::{SermonLayout, SermonSlide};
use canticle_model::languages::{self, LanguageRole, SongLanguage};
use canticle_model::resplit::{LyricSplit, DEFAULT_LINES_PER_SLIDE};
use canticle_model::Show;
use canticle_store::DataPaths;

use super::library_actions::{
    add_plan_entry, add_show_to_plan, create_plan, create_show_with_lyrics, initialize,
    NewPlanEntry,
};
use super::{sermon_builder, sermon_styles};

/// "Holy, Holy, Holy" (Reginald Heber, 1826), stanzas 1 and 3 in half-lines, in each demo language.
/// Keyed by the song-language code; a `-Latn` suffix marks a transliteration.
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

fn holy(code: &str) -> &'static str {
    HOLY.iter()
        .find_map(|&(c, text)| (c == code).then_some(text))
        .expect("demo language exists")
}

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

fn register(paths: &DataPaths, show: &Show, category: Option<&str>) -> String {
    let id = show.id.clone().unwrap_or_else(super::uid);
    canticle_store::register_new_show(paths, &id, show, category).unwrap();
    id
}

/// An empty library at `PROWORSHIP_DEMO_LIB`.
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
        let id = register(&paths, &show, Some("Songs"));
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
    let sermon = register(&paths, &sermon(), Some(sermon_builder::CATEGORY));
    let plan = create_plan(&paths, "Sunday Morning Service").unwrap();
    add_plan_entry(&paths, &plan, NewPlanEntry::Header("Worship"), None).unwrap();
    add_show_to_plan(&paths, &plan, &grace).unwrap();
    add_show_to_plan(&paths, &plan, &vision).unwrap();
    add_plan_entry(&paths, &plan, NewPlanEntry::Header("Message"), None).unwrap();
    add_show_to_plan(&paths, &plan, &sermon).unwrap();
    println!("seeded {}", paths.config_dir.display());
}
