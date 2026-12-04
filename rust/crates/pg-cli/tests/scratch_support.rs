//! Scratch directories owned by the creating test's thread, removed when it ends on pass or failure (#793).
#![allow(dead_code)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

static COUNTER: AtomicU32 = AtomicU32::new(0);

thread_local! {
    static ROOT: RefCell<Option<tempfile::TempDir>> = const { RefCell::new(None) };
}

/// This thread's root directory, created on first use and deleted when the thread exits; a drop-in for `std::env::temp_dir()`.
pub fn root() -> PathBuf {
    ROOT.with(|root| {
        root.borrow_mut()
            .get_or_insert_with(|| {
                tempfile::Builder::new()
                    .prefix("pangloss-test-scratch-")
                    .tempdir()
                    .expect("create the per-test scratch root")
            })
            .path()
            .to_path_buf()
    })
}

/// A fresh, empty directory named `<prefix>-<n>` under this thread's root.
pub fn dir(prefix: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = root().join(format!("{prefix}-{n}"));
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

/// A path for one file named `<name>` inside a fresh directory; the file is not created.
pub fn file(prefix: &str, name: &str) -> PathBuf {
    dir(prefix).join(name)
}
