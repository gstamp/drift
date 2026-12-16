#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "a build script fails the build on error"
)]

fn main() {
    write_icon_coverage();
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    }

    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/drift.rc");
        println!("cargo:rerun-if-changed=assets/drift.ico");
        embed_resource::compile("assets/drift.rc", embed_resource::NONE)
            .manifest_required()
            .expect("failed to compile Windows app resources");
    }
}

// Generate real enum references so a new IconName use joins the bundle test
// automatically, without a second hand-maintained list.
fn write_icon_coverage() {
    use std::{collections::BTreeSet, fs, path::Path};
    fn visit(path: &Path, icons: &mut BTreeSet<String>) {
        println!("cargo:rerun-if-changed={}", path.display());
        for entry in fs::read_dir(path).expect("read source directory") {
            let path = entry.expect("source entry").path();
            if path.is_dir() {
                visit(&path, icons);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                println!("cargo:rerun-if-changed={}", path.display());
                let source = fs::read_to_string(path).expect("read Rust source");
                for suffix in source.split("IconName::").skip(1) {
                    let name: String = suffix
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .collect();
                    if !name.is_empty() {
                        icons.insert(name);
                    }
                }
            }
        }
    }
    let mut icons = BTreeSet::new();
    visit(Path::new("src"), &mut icons);
    let entries = icons
        .iter()
        .map(|name| format!("(\"{name}\", assets::IconName::{name}),"))
        .collect::<Vec<_>>()
        .join("\n");
    let out = std::env::var_os("OUT_DIR").expect("Cargo output directory");
    fs::write(
        Path::new(&out).join("used_icons.rs"),
        format!("&[{entries}]"),
    )
    .expect("write icon coverage");
}
