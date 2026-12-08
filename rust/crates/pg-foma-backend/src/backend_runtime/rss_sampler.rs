//! Resident-set sampling used to bound oracle memory.

/// Samples this process's RSS; `None` means "could not look", never "fine" — two cfg'd shapes share one signature so the preparation loop has no cfg in it.
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct RssSampler;

#[cfg(not(target_arch = "wasm32"))]
impl RssSampler {
    pub(super) fn new() -> Self {
        Self
    }

    pub(super) fn sample(&mut self) -> Option<u64> {
        pg_worker_containment::current_process_rss_bytes()
    }
}

#[cfg(target_arch = "wasm32")]
pub(super) struct RssSampler;

#[cfg(target_arch = "wasm32")]
impl RssSampler {
    pub(super) fn new() -> Self {
        Self
    }

    pub(super) fn sample(&mut self) -> Option<u64> {
        None
    }
}
