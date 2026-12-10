//! Integration test against a real, substantial ProPresenter library found on this
//! machine (`~/Downloads/PPSongs`, 6588 real `.pro6` files) - not synthetic fixtures,
//! same "test against real data at scale" rationale as this session's other real-data
//! tests (the real `shows.json`'s 4779 shows, the real `~/Downloads` media scan).

use std::path::Path;

fn real_library_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var("HOME").expect("HOME not set")).join("Downloads/PPSongs")
}

#[test]
fn imports_every_real_pro6_file_in_the_library_without_panicking() {
    let dir = real_library_dir();
    if !dir.is_dir() {
        eprintln!("skipping: real PPSongs library not present in this environment");
        return;
    }

    let mut files = Vec::new();
    collect_pro6_files(&dir, &mut files);
    assert!(
        files.len() > 1000,
        "expected a real, substantial library, found {}",
        files.len()
    );

    let mut imported = 0;
    let mut with_text = 0;
    let mut failed = 0;

    for path in &files {
        let Ok(xml) = std::fs::read_to_string(path) else {
            continue;
        };
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Untitled")
            .to_string();
        match proworship_import::propresenter::pro6_to_show(&xml, &name) {
            Ok(show) => {
                imported += 1;
                if show.slides.values().any(|s| !s.items.is_empty()) {
                    with_text += 1;
                }
            }
            Err(e) => {
                failed += 1;
                if failed <= 5 {
                    eprintln!("failed to import {}: {e}", path.display());
                }
            }
        }
    }

    println!(
        "imported {imported}/{} real .pro6 files ({with_text} with real text, {failed} failed)",
        files.len()
    );
    assert_eq!(
        failed, 0,
        "every real file in this library should parse without an XML/structural error"
    );
    assert!(
        with_text as f64 / imported as f64 > 0.9,
        "the overwhelming majority of real song files should produce real slide text"
    );
}

#[test]
fn a_specific_real_file_imports_with_the_exact_expected_structure() {
    let path = real_library_dir()
        .join("VV Hindi 2021")
        .join("Aa Yeshu aa.pro6");
    if !path.is_file() {
        eprintln!("skipping: specific real sample file not present in this environment");
        return;
    }

    let xml = std::fs::read_to_string(&path).unwrap();
    let show = proworship_import::propresenter::pro6_to_show(&xml, "Aa Yeshu aa").unwrap();

    assert_eq!(show.name, "Aa Yeshu aa");
    assert_eq!(show.origin.as_deref(), Some("propresenter"));
    assert_eq!(
        show.slides.len(),
        7,
        "this real file has 7 <RVDisplaySlide> elements"
    );

    let layout = show.layouts.get(&show.settings.active_layout).unwrap();
    assert_eq!(layout.slides.len(), 7);

    let non_empty_slides = show.slides.values().filter(|s| !s.items.is_empty()).count();
    assert!(
        non_empty_slides > 0,
        "at least some real slides should have decoded text"
    );
}

fn collect_pro6_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_pro6_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("pro6") {
            out.push(path);
        }
    }
}
