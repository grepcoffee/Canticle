//! Embeds the YouVersion App Key for release builds.
//!
//! Prefer `PROWORSHIP_YOUVERSION_APP_KEY` in the environment. Otherwise, if
//! `youversion.appkey` exists at the workspace root (gitignored), its trimmed
//! contents are compiled in. The value is treated as a public client id.

fn main() {
    println!("cargo:rerun-if-env-changed=PROWORSHIP_YOUVERSION_APP_KEY");
    let manifest_dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let workspace_root = manifest_dir.join("../..");
    let key_file = workspace_root.join("youversion.appkey");
    println!("cargo:rerun-if-changed={}", key_file.display());

    if let Ok(key) = std::env::var("PROWORSHIP_YOUVERSION_APP_KEY") {
        let key = key.trim();
        if !key.is_empty() {
            println!("cargo:rustc-env=PROWORSHIP_YOUVERSION_APP_KEY={key}");
            return;
        }
    }
    if let Ok(raw) = std::fs::read_to_string(&key_file) {
        let key = raw.trim();
        if !key.is_empty() {
            println!("cargo:rustc-env=PROWORSHIP_YOUVERSION_APP_KEY={key}");
        }
    }
}
