//! Generates `ICONS` from `src/node/icons.txt` so the full Lucide + Moonframe
//! icon table stays in a sorted data file instead of inflating `icon.rs`.

use std::{env, fs, path::PathBuf};

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let list_path = manifest.join("src/node/icons.txt");
    println!("cargo:rerun-if-changed={}", list_path.display());

    let contents = fs::read_to_string(&list_path).expect("read src/node/icons.txt");
    let mut out = String::from(
        "/// The icons the app bundles, sorted: the full Lucide set from\n\
         /// gpui-kit-assets, plus Moonframe's own in `assets/icons` (`agent-*`,\n\
         /// `brand-*`, and deprecated Lucide aliases).\n\
         pub const ICONS: &[&str] = &[\n",
    );
    for line in contents.lines() {
        let name = line.trim();
        if name.is_empty() || name.starts_with('#') {
            continue;
        }
        out.push_str("    \"");
        out.push_str(name);
        out.push_str("\",\n");
    }
    out.push_str("];\n");

    let dest = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR")).join("icons.rs");
    fs::write(dest, out).expect("write generated icons.rs");
}
