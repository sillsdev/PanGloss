// One test binary for the crate: each file below is a module.
#[cfg(target_os = "linux")]
#[path = "../linux_containment.rs"]
mod linux_containment;
#[cfg(windows)]
#[path = "../windows_containment.rs"]
mod windows_containment;
