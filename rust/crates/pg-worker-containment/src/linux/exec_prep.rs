//! Exec preparation, the child exec path and the fd and C-string helpers.

use super::*;

pub(super) struct PipePair {
    pub(super) read: OwnedFd,
    pub(super) write: OwnedFd,
}

pub(super) struct ExecSpec {
    candidates: Vec<CString>,
    // Backing allocations for the raw pointers in `argv`/`envp`; dropping them would dangle at execve.
    #[allow(dead_code)]
    argv_storage: Vec<CString>,
    argv: Vec<*const c_char>,
    #[allow(dead_code)]
    env_storage: Vec<CString>,
    envp: Vec<*const c_char>,
    cwd: Option<OwnedFd>,
}

pub(super) fn prepare_exec(
    executable: &Path,
    args: &[OsString],
    options: &LaunchOptions,
) -> Result<ExecSpec, ContainmentError> {
    let mut argv_storage = Vec::with_capacity(args.len() + 1);
    argv_storage.push(cstring_os(executable.as_os_str())?);
    for arg in args {
        argv_storage.push(cstring_os(arg.as_os_str())?);
    }
    let argv = argv_storage
        .iter()
        .map(|value| value.as_ptr())
        .chain([std::ptr::null()])
        .collect();
    let environment = prepare_environment(options)?;
    let envp = environment
        .iter()
        .map(|value| value.as_ptr())
        .chain([std::ptr::null()])
        .collect();
    let cwd = options
        .current_dir_path()
        .map(open_current_dir)
        .transpose()?;
    Ok(ExecSpec {
        candidates: vec![cstring_os(executable.as_os_str())?],
        argv_storage,
        argv,
        env_storage: environment,
        envp,
        cwd,
    })
}

pub(super) fn open_current_dir(path: &Path) -> Result<OwnedFd, ContainmentError> {
    let path = cstring_os(path.as_os_str())?;
    // SAFETY: path is live NUL-terminated storage; caller paths intentionally follow symlinks.
    let fd = unsafe {
        libc::open(
            path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(unavailable(format!(
            "opening worker current directory: {}",
            std::io::Error::last_os_error()
        )));
    }
    // SAFETY: open returned a fresh descriptor with no Rust owner.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

pub(super) fn prepare_environment(
    options: &LaunchOptions,
) -> Result<Vec<CString>, ContainmentError> {
    let mut values = if options.clear_environment() {
        Vec::new()
    } else {
        std::env::vars_os().collect::<Vec<_>>()
    };
    for (key, value) in options.environment() {
        values.retain(|(old_key, _)| old_key.as_bytes() != key.as_bytes());
        if let Some(value) = value {
            values.push((key.clone(), value.clone()));
        }
    }
    values
        .into_iter()
        .map(|(key, value)| {
            let mut bytes = key.as_bytes().to_vec();
            bytes.push(b'=');
            bytes.extend_from_slice(value.as_bytes());
            CString::new(bytes).map_err(|_| failed("environment contains an interior NUL"))
        })
        .collect()
}

// SAFETY: The clone3 child supplies prebuilt strings and valid inherited fds; the body uses only
// async-signal-safe operations until execve or _exit.
#[allow(unsafe_op_in_unsafe_fn)]
pub(super) unsafe fn child_exec(
    spec: &mut ExecSpec,
    stdin: RawFd,
    stdout: RawFd,
    stderr: RawFd,
    parent_fds: [RawFd; 4],
    parent_pid: libc::pid_t,
    launch_error: RawFd,
) -> ! {
    if libc::prctl(PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
        report_child_error(launch_error, *libc::__errno_location());
    }
    if libc::getppid() != parent_pid {
        report_child_error(launch_error, libc::ESRCH);
    }
    for fd in parent_fds {
        libc::close(fd);
    }
    if libc::dup2(stdin, libc::STDIN_FILENO) < 0
        || libc::dup2(stdout, libc::STDOUT_FILENO) < 0
        || libc::dup2(stderr, libc::STDERR_FILENO) < 0
    {
        report_child_error(launch_error, libc::EIO);
    }
    for fd in [libc::STDIN_FILENO, libc::STDOUT_FILENO, libc::STDERR_FILENO] {
        let flags = libc::fcntl(fd, libc::F_GETFD);
        if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
            report_child_error(launch_error, *libc::__errno_location());
        }
    }
    for fd in [stdin, stdout, stderr] {
        if fd > libc::STDERR_FILENO {
            libc::close(fd);
        }
    }
    if let Some(cwd) = &spec.cwd {
        if libc::fchdir(cwd.as_raw_fd()) != 0 {
            report_child_error(launch_error, *libc::__errno_location());
        }
    }
    let envp = spec.envp.as_ptr();
    for candidate in &spec.candidates {
        libc::execve(candidate.as_ptr(), spec.argv.as_ptr(), envp);
    }
    report_child_error(launch_error, *libc::__errno_location());
}

// SAFETY: `launch_error` is the live child-only writable end of the CLOEXEC status pipe; the body
// uses only async-signal-safe operations until _exit.
#[allow(unsafe_op_in_unsafe_fn)]
pub(super) unsafe fn report_child_error(launch_error: RawFd, errno: c_int) -> ! {
    let bytes = errno.to_ne_bytes();
    let mut offset = 0;
    while offset < bytes.len() {
        let result = libc::write(
            launch_error,
            bytes[offset..].as_ptr().cast::<c_void>(),
            bytes.len() - offset,
        );
        if result > 0 {
            offset += result as usize;
            continue;
        }
        if result < 0 && *libc::__errno_location() == libc::EINTR {
            continue;
        }
        break;
    }
    libc::_exit(127);
}

pub(super) fn pipe() -> Result<PipePair, ContainmentError> {
    let mut fds = [0; 2];
    // SAFETY: fds points to two writable c_int slots and pipe2 initializes them atomically.
    let result = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
    if result != 0 {
        return Err(unavailable(format!(
            "creating worker stdio pipe: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(PipePair {
        // SAFETY: pipe2 returned fresh descriptors with no existing Rust owners.
        read: unsafe { OwnedFd::from_raw_fd(fds[0]) },
        // SAFETY: pipe2 returned fresh descriptors with no existing Rust owners.
        write: unsafe { OwnedFd::from_raw_fd(fds[1]) },
    })
}

pub(super) fn open_at(
    dir: RawFd,
    path: &CString,
    flags: c_int,
) -> Result<OwnedFd, ContainmentError> {
    // SAFETY: dir is an owned directory fd and path is live NUL-terminated storage.
    let fd = unsafe { libc::openat(dir, path.as_ptr(), flags | O_NOFOLLOW | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(unavailable(format!(
            "opening cgroup surface: {}",
            std::io::Error::last_os_error()
        )));
    }
    // SAFETY: openat returned a fresh descriptor transferred to this OwnedFd.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

pub(super) fn open_optional_at(
    dir: RawFd,
    path: &CString,
    flags: c_int,
) -> Result<Option<OwnedFd>, ContainmentError> {
    // SAFETY: dir is an owned directory fd and path is live NUL-terminated storage.
    let fd = unsafe { libc::openat(dir, path.as_ptr(), flags | O_NOFOLLOW | libc::O_CLOEXEC) };
    if fd >= 0 {
        // SAFETY: openat returned a fresh descriptor transferred to this OwnedFd.
        return Ok(Some(unsafe { OwnedFd::from_raw_fd(fd) }));
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ENOENT) {
        Ok(None)
    } else {
        Err(unavailable(format!("opening cgroup surface: {error}")))
    }
}

pub(super) fn read_text_at(dir: RawFd, name: &str) -> Result<String, ContainmentError> {
    let fd = open_at(dir, &cstring(name)?, libc::O_RDONLY)?;
    // SAFETY: into_raw_fd transfers sole ownership of the opened cgroup surface to File.
    let mut file = unsafe { std::fs::File::from_raw_fd(fd.into_raw_fd()) };
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|error| failed(format!("reading cgroup surface {name}: {error}")))?;
    String::from_utf8(bytes).map_err(|_| failed(format!("cgroup surface {name} is not UTF-8")))
}

pub(super) fn read_u64_at(dir: RawFd, name: &str) -> Result<u64, ContainmentError> {
    let value = read_text_at(dir, name)?;
    value
        .trim()
        .parse()
        .map_err(|_| failed(format!("cgroup surface {name} is not numeric")))
}

pub(super) fn write_at(dir: RawFd, name: &str, value: &[u8]) -> Result<(), ContainmentError> {
    let fd = open_at(dir, &cstring(name)?, libc::O_WRONLY)?;
    // SAFETY: into_raw_fd transfers sole ownership of the opened cgroup surface to File.
    let mut file = unsafe { std::fs::File::from_raw_fd(fd.into_raw_fd()) };
    file.write_all(value)
        .map_err(|error| unavailable(format!("writing cgroup surface {name}: {error}")))
}

pub(super) fn cstring(value: &str) -> Result<CString, ContainmentError> {
    CString::new(value.as_bytes()).map_err(|_| failed("cgroup surface name contains NUL"))
}

pub(super) fn cstring_os(value: &OsStr) -> Result<CString, ContainmentError> {
    CString::new(value.as_bytes()).map_err(|_| failed("path, argument, or key contains NUL"))
}

pub(super) fn unavailable(detail: impl Into<String>) -> ContainmentError {
    ContainmentError::Unavailable {
        detail: detail.into(),
    }
}

pub(super) fn failed(detail: impl Into<String>) -> ContainmentError {
    ContainmentError::Failed {
        detail: detail.into(),
    }
}
