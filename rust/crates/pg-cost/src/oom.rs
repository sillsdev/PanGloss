//! Allocation failure: a distinct exit status and one preformatted `pangloss.error` record.
//!
//! Rust's allocation-failure hook is unstable, so [`OomExit`] wraps the global allocator: a null return writes the record with a raw write and ends the process, with nothing allocated on the way.
//! The cost on every successful call is the null check the standard library would make anyway.

use std::alloc::{GlobalAlloc, Layout};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};

/// The process exit status after an allocation failure; `docs/formats/error.md` documents it.
pub const OUT_OF_MEMORY_EXIT: u8 = 75;

const COMMAND_CAPACITY: usize = 48;
static COMMAND: [AtomicU8; COMMAND_CAPACITY] = [const { AtomicU8::new(0) }; COMMAND_CAPACITY];
static COMMAND_LEN: AtomicUsize = AtomicUsize::new(0);
/// The first thread to fail owns the record; later ones wait for it to end the process.
static REPORTING: AtomicBool = AtomicBool::new(false);

thread_local! {
    static RECOVERABLE: Cell<u32> = const { Cell::new(0) };
}

/// Names the subcommand the record reports; call once at startup. Characters outside `[A-Za-z0-9_-]` are dropped so the record stays valid JSON.
pub fn set_command(name: &str) {
    let mut len = 0;
    for byte in name.bytes() {
        if len == COMMAND_CAPACITY {
            break;
        }
        if byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_' {
            COMMAND[len].store(byte, Ordering::Relaxed);
            len += 1;
        }
    }
    COMMAND_LEN.store(len, Ordering::Relaxed);
}

/// Runs `f` with allocation failure returned to the caller as null instead of ending the process, for code that asks with `try_reserve` and handles the refusal.
/// Keep `f` to that one fallible call: an ordinary allocation inside it gets null from a failed allocator and aborts through the standard handler, with the old text and no exit 75.
pub fn recoverable<R>(f: impl FnOnce() -> R) -> R {
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = RECOVERABLE.try_with(|depth| depth.set(depth.get() - 1));
        }
    }
    let _ = RECOVERABLE.try_with(|depth| depth.set(depth.get() + 1));
    let _restore = Restore;
    f()
}

/// A global allocator that forwards to `A` and, when `A` returns null, reports out-of-memory and exits with [`OUT_OF_MEMORY_EXIT`].
pub struct OomExit<A>(pub A);

// SAFETY: every method forwards to `A`, which upholds `GlobalAlloc`'s contract; a null return either reaches the caller unchanged (inside `recoverable`) or ends the process.
#[allow(unsafe_code)]
unsafe impl<A: GlobalAlloc> GlobalAlloc for OomExit<A> {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { self.0.alloc(layout) };
        if ptr.is_null() {
            return failed(layout.size());
        }
        ptr
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { self.0.dealloc(ptr, layout) }
    }

    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new = unsafe { self.0.realloc(ptr, layout, new_size) };
        if new.is_null() {
            return failed(new_size);
        }
        new
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { self.0.alloc_zeroed(layout) };
        if ptr.is_null() {
            return failed(layout.size());
        }
        ptr
    }
}

#[cold]
#[inline(never)]
fn failed(size: usize) -> *mut u8 {
    if RECOVERABLE.try_with(Cell::get).unwrap_or(0) > 0 {
        return std::ptr::null_mut();
    }
    if REPORTING.swap(true, Ordering::AcqRel) {
        // Another thread is writing the one record and will end the process; yielding allocates nothing.
        loop {
            std::thread::yield_now();
        }
    }
    let mut buffer = [0u8; 384];
    let len = record(size, &mut buffer);
    write_stderr(&buffer[..len]);
    exit_now()
}

struct Cursor<'a> {
    buffer: &'a mut [u8],
    len: usize,
}

impl Cursor<'_> {
    fn bytes(&mut self, text: &[u8]) {
        let end = self.len + text.len();
        self.buffer[self.len..end].copy_from_slice(text);
        self.len = end;
    }

    fn number(&mut self, mut value: usize) {
        let mut digits = [0u8; 20];
        let mut start = digits.len();
        loop {
            start -= 1;
            digits[start] = b'0' + (value % 10) as u8;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        self.bytes(&digits[start..]);
    }
}

/// Formats the `pangloss.error` line into `buffer` without allocating; returns its length. The buffer must hold 384 bytes.
fn record(size: usize, buffer: &mut [u8]) -> usize {
    let mut out = Cursor { buffer, len: 0 };
    out.bytes(br#"{"type":"error","schema":"pangloss.error","schemaVersion":1,"command":""#);
    for slot in &COMMAND[..COMMAND_LEN.load(Ordering::Relaxed).min(COMMAND_CAPACITY)] {
        out.bytes(&[slot.load(Ordering::Relaxed)]);
    }
    out.bytes(br#"","code":"run.out-of-memory","message":"memory allocation of "#);
    out.number(size);
    out.bytes(br#" bytes failed","hint":"lower --threads or --word-mem-cap-mib, or give the process more memory","detail":{"requestedBytes":"#);
    out.number(size);
    out.bytes(b"}}\n");
    out.len
}

/// Restores SIGPIPE's default disposition (Rust's runtime ignores it), so a closed stdout pipe ends the process quietly, as it does for other Unix tools, instead of panicking inside `println!`. A no-op off Unix.
#[cfg(unix)]
pub fn die_quietly_on_broken_pipe() {
    // SAFETY: `signal(2)` with `SIG_DFL` installs no handler code and is called before any other thread starts.
    #[allow(unsafe_code)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

/// See the Unix version; Windows has no SIGPIPE.
#[cfg(not(unix))]
pub fn die_quietly_on_broken_pipe() {}

#[cfg(unix)]
fn write_stderr(mut bytes: &[u8]) {
    // A signal can interrupt the write; retry a bounded number of times so the loop ends.
    let mut interrupted = 0;
    while !bytes.is_empty() {
        // SAFETY: `bytes` is a live slice; `write(2)` reads at most its length and allocates nothing.
        #[allow(unsafe_code)]
        let written = unsafe { libc::write(2, bytes.as_ptr().cast(), bytes.len()) };
        if written < 0
            && interrupted < 16
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR)
        {
            interrupted += 1;
            continue;
        }
        if written <= 0 {
            return;
        }
        bytes = &bytes[written as usize..];
    }
}

#[cfg(unix)]
fn exit_now() -> ! {
    // SAFETY: `_exit` is async-signal-safe and runs no handlers, which could allocate.
    #[allow(unsafe_code)]
    unsafe {
        libc::_exit(i32::from(OUT_OF_MEMORY_EXIT))
    }
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    extern "system" {
        pub fn GetStdHandle(handle: u32) -> *mut c_void;
        pub fn WriteFile(
            file: *mut c_void,
            buffer: *const u8,
            len: u32,
            written: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        pub fn GetCurrentProcess() -> *mut c_void;
        pub fn TerminateProcess(process: *mut c_void, status: u32) -> i32;
    }
    /// `STD_ERROR_HANDLE` is `(DWORD)-12`.
    pub const STD_ERROR_HANDLE: u32 = 0xFFFF_FFF4;
}

#[cfg(windows)]
fn write_stderr(mut bytes: &[u8]) {
    // SAFETY: the stderr handle is process-owned; `WriteFile` reads `len` bytes of a live slice and allocates nothing from Rust.
    #[allow(unsafe_code)]
    unsafe {
        let handle = win::GetStdHandle(win::STD_ERROR_HANDLE);
        while !bytes.is_empty() {
            let mut written = 0u32;
            let ok = win::WriteFile(
                handle,
                bytes.as_ptr(),
                bytes.len() as u32,
                &mut written,
                std::ptr::null_mut(),
            );
            if ok == 0 || written == 0 {
                return;
            }
            bytes = &bytes[written as usize..];
        }
    }
}

#[cfg(windows)]
fn exit_now() -> ! {
    // SAFETY: terminates this process at once; `ExitProcess` would run DLL detach code that may allocate or wait on other threads.
    #[allow(unsafe_code)]
    unsafe {
        win::TerminateProcess(win::GetCurrentProcess(), u32::from(OUT_OF_MEMORY_EXIT));
    }
    loop {
        std::hint::spin_loop();
    }
}

/// No raw stderr write exists here (wasm32), and abort is the only exit that allocates nothing.
#[cfg(not(any(unix, windows)))]
fn write_stderr(_bytes: &[u8]) {}

#[cfg(not(any(unix, windows)))]
fn exit_now() -> ! {
    std::process::abort()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_is_the_documented_error_document() {
        set_command("batch");
        let mut buffer = [0u8; 384];
        let len = record(4_611_686_018_427_387_903, &mut buffer);
        let value: serde_json::Value = serde_json::from_slice(&buffer[..len]).unwrap();
        assert_eq!(value["schema"], "pangloss.error");
        assert_eq!(value["command"], "batch");
        assert_eq!(value["code"], "run.out-of-memory");
        assert_eq!(
            value["detail"]["requestedBytes"],
            4_611_686_018_427_387_903u64
        );
        assert!(buffer[..len].ends_with(b"\n"));
    }

    #[test]
    fn longest_record_fits() {
        set_command(&"a".repeat(100));
        let mut buffer = [0u8; 384];
        assert!(record(usize::MAX, &mut buffer) < 384);
    }
}
