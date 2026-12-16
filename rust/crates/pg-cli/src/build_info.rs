//! Build provenance embedded in the executable.

pub(crate) fn embedded_build_info() -> &'static str {
    pg_service::ENGINE_BUILD
}

/// `--version`: the release on the first line, which release smoke tests compare, then the build id.
pub(crate) fn print_version() {
    // One write: a reader that stops after the first line (`| head -n 1`) must never see the second line fail separately.
    println!(
        "pangloss {}\nbuild {}",
        env!("CARGO_PKG_VERSION"),
        embedded_build_info()
    );
}
