//! Capture and transmission of presentation frames.

pub mod ndi;
pub mod syphon;

/// The `Contents` of the app that embeds the helper app whose `Contents` is
/// given: `Outer.app/Contents/Helpers/Inner.app/Contents`. A helper has no
/// frameworks of its own, so libraries are looked for in the outer app's.
fn outer_app_contents(contents: &std::path::Path) -> Option<&std::path::Path> {
    let app = contents.parent()?;
    let helpers = app.parent()?;
    (app.extension()? == "app" && helpers.file_name()? == "Helpers")
        .then(|| helpers.parent())
        .flatten()
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn a_helper_app_also_searches_the_outer_apps_frameworks() {
        let exe = Path::new(
            "/Applications/Canticle.app/Contents/Helpers/Canticle Output.app/Contents/MacOS/canticle",
        );
        let outer = Path::new("/Applications/Canticle.app/Contents/Frameworks");
        assert!(ndi::runtime_paths(None, None, Some(exe))
            .iter()
            .any(|path| path.parent() == Some(outer)));
        assert!(
            syphon::framework_paths(None, Some(exe), Some(Path::new("/src")), None)
                .iter()
                .any(|path| path.starts_with(outer))
        );
        assert_eq!(
            outer_app_contents(Path::new("/Applications/Canticle.app/Contents")),
            None
        );
    }
}
