//! A stop request from the operating system: SIGTERM and SIGINT on Linux, Ctrl-C, Ctrl-Break and a console close on
//! Windows. The handler only sets a flag, so a long run polls [`requested`] between its steps and ends cleanly.

use std::sync::atomic::{AtomicBool, Ordering};

static REQUESTED: AtomicBool = AtomicBool::new(false);

/// True once a stop signal arrived after [`install`].
pub fn requested() -> bool {
    REQUESTED.load(Ordering::Relaxed)
}

/// Routes the stop signals to [`requested`] for the rest of the process. Returns false where the target has no signal support.
pub fn install() -> bool {
    imp::install()
}

#[cfg(target_os = "linux")]
mod imp {
    use super::REQUESTED;
    use std::sync::atomic::Ordering;

    extern "C" fn on_signal(_signal: libc::c_int) {
        REQUESTED.store(true, Ordering::Relaxed);
    }

    pub(super) fn install() -> bool {
        let handler = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
        // SAFETY: the handler only stores to an atomic, which is async-signal-safe.
        unsafe {
            libc::signal(libc::SIGTERM, handler) != libc::SIG_ERR
                && libc::signal(libc::SIGINT, handler) != libc::SIG_ERR
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::REQUESTED;
    use std::sync::atomic::Ordering;
    use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;

    unsafe extern "system" fn on_event(_event: u32) -> i32 {
        REQUESTED.store(true, Ordering::Relaxed);
        1
    }

    pub(super) fn install() -> bool {
        // SAFETY: the handler only stores to an atomic.
        unsafe { SetConsoleCtrlHandler(Some(on_event), 1) != 0 }
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod imp {
    pub(super) fn install() -> bool {
        false
    }
}
