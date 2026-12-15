//! Build provenance embedded in the executable.

pub(crate) fn embedded_build_info() -> &'static str {
    pg_service::ENGINE_BUILD
}

/// `--version`: the release on the first line, which release smoke tests compare, then the build id.
pub(crate) fn print_version() {
    println!("pangloss {}", env!("CARGO_PKG_VERSION"));
    println!("build {}", embedded_build_info());
}
