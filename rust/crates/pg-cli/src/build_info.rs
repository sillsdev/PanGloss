//! Build provenance embedded in the executable.

pub(crate) fn embedded_build_info() -> &'static str {
    pg_service::ENGINE_BUILD
}
