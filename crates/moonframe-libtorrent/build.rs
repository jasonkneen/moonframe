//! Builds the bridge when libtorrent-rasterbar 2.x is installed (found with
//! pkg-config: `brew install libtorrent-rasterbar`, `apt install
//! libtorrent-rasterbar-dev`). Without it the crate still builds, and
//! `Engine::new` says what is missing, so a workspace build never needs it.

fn main() {
    println!("cargo::rustc-check-cfg=cfg(libtorrent)");
    println!("cargo::rerun-if-changed=src/lib.rs");
    println!("cargo::rerun-if-changed=src/bridge.rs");
    println!("cargo::rerun-if-changed=src/shim.cpp");
    println!("cargo::rerun-if-changed=include/shim.h");
    println!("cargo::rerun-if-env-changed=RIPTIDE_NO_LIBTORRENT");
    if std::env::var_os("RIPTIDE_NO_LIBTORRENT").is_some() {
        return;
    }
    let Ok(library) = pkg_config::Config::new()
        .atleast_version("2.0")
        .probe("libtorrent-rasterbar")
    else {
        println!(
            "cargo::warning=libtorrent-rasterbar 2.x not found: Riptide's native engine is left out"
        );
        return;
    };
    let mut build = cxx_build::bridge("src/bridge.rs");
    build.file("src/shim.cpp").std("c++17").warnings(false);
    for path in &library.include_paths {
        build.include(path);
    }
    // Boost's headers: libtorrent's .pc does not name them. Look beside the
    // libraries it links (Homebrew: /opt/homebrew/lib and include), or
    // where BOOST_INCLUDEDIR says.
    println!("cargo::rerun-if-env-changed=BOOST_INCLUDEDIR");
    if let Some(boost) = std::env::var_os("BOOST_INCLUDEDIR") {
        build.include(boost);
    }
    for link in &library.link_paths {
        if let Some(include) = link.parent().map(|prefix| prefix.join("include"))
            && include.join("boost/config.hpp").exists()
        {
            build.include(include);
        }
    }
    for (name, value) in &library.defines {
        build.define(name, value.as_deref());
    }
    build.compile("riptide-libtorrent");
    println!("cargo::rustc-cfg=libtorrent");
}
