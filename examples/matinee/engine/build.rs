//! Finds libass (`brew install libass`), which draws the subtitles.

fn main() {
    if let Err(error) = pkg_config::Config::new()
        .atleast_version("0.15")
        .probe("libass")
    {
        panic!("libass is needed to draw subtitles (brew install libass): {error}");
    }
}
