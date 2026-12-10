//! A stop request from the operating system: SIGTERM and SIGINT on unix, Ctrl-C and Ctrl-Break on Windows. The handler
//! only sets a flag, so a long run polls [`requested`] between its steps and ends cleanly. A second signal while the flag
//! is already set takes the default action, so a stop request that nothing polls (a grammar load) can still be killed.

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

#[cfg(unix)]
mod imp {
    use super::REQUESTED;
    use std::sync::atomic::Ordering;

    extern "C" fn on_signal(signal: libc::c_int) {
        if REQUESTED.swap(true, Ordering::Relaxed) {
            // SAFETY: signal and raise are async-signal-safe.
            unsafe {
                libc::signal(signal, libc::SIG_DFL);
                libc::raise(signal);
            }
        }
    }

    pub(super) fn install() -> bool {
        let handler = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
        // SAFETY: the handler only touches an atomic and re-raises, both async-signal-safe.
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
    use windows_sys::Win32::System::Console::{
        SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_C_EVENT,
    };

    unsafe extern "system" fn on_event(event: u32) -> i32 {
        if event != CTRL_C_EVENT && event != CTRL_BREAK_EVENT {
            return 0;
        }
        // handled the first time; a second event takes the default action
        i32::from(!REQUESTED.swap(true, Ordering::Relaxed))
    }

    pub(super) fn install() -> bool {
        // SAFETY: the handler only touches an atomic.
        unsafe { SetConsoleCtrlHandler(Some(on_event), 1) != 0 }
    }
}

#[cfg(not(any(unix, windows)))]
mod imp {
    pub(super) fn install() -> bool {
        false
    }
}
