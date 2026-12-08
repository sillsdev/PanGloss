//! Cgroup mount and hierarchy selection and the delegated-root checks.

use super::exec_prep::cstring_os;
use super::*;

pub(super) struct DelegatedRoot {
    pub(super) directory: OwnedFd,
}

#[derive(Clone)]
pub(super) struct CgroupMount {
    pub(super) root: String,
    pub(super) mountpoint: PathBuf,
}

impl DelegatedRoot {
    pub(super) fn resolve() -> Result<Self, ContainmentError> {
        let configured = std::env::var_os("PANGLOSS_CGROUP_DELEGATED_ROOT")
            .ok_or_else(|| unavailable("PANGLOSS_CGROUP_DELEGATED_ROOT is required"))?;
        let hierarchy_path = parse_canonical_hierarchy_path(&configured)?;
        let current = read_unified_membership()?;
        require_strict_descendant(&current, &hierarchy_path)?;
        let mount = most_specific_covering_mount(&hierarchy_path)?;
        let directory = open_mapped_root(&mount, &hierarchy_path)?;
        require_empty_root_and_memory_delegation(directory.as_raw_fd())?;
        Ok(Self { directory })
    }
}

pub(super) fn parse_canonical_hierarchy_path(value: &OsStr) -> Result<PathBuf, ContainmentError> {
    let bytes = value.as_bytes();
    if bytes.is_empty() || bytes[0] != b'/' || (bytes.len() > 1 && bytes.ends_with(b"/")) {
        return Err(unavailable(
            "PANGLOSS_CGROUP_DELEGATED_ROOT must be an absolute canonical hierarchy path",
        ));
    }
    if bytes.windows(2).any(|pair| pair == b"//") {
        return Err(unavailable(
            "PANGLOSS_CGROUP_DELEGATED_ROOT contains duplicate separators",
        ));
    }
    for component in bytes
        .split(|byte| *byte == b'/')
        .filter(|part| !part.is_empty())
    {
        if component == b"." || component == b".." || component.contains(&0) {
            return Err(unavailable(
                "PANGLOSS_CGROUP_DELEGATED_ROOT contains an invalid component",
            ));
        }
    }
    Ok(PathBuf::from(value))
}

pub(super) fn read_unified_membership() -> Result<PathBuf, ContainmentError> {
    fs::read_to_string("/proc/self/cgroup")
        .map_err(|error| unavailable(format!("reading /proc/self/cgroup: {error}")))?
        .lines()
        .find_map(|line| {
            let mut fields = line.splitn(3, ':');
            (fields.next() == Some("0") && fields.next() == Some(""))
                .then(|| fields.next().map(PathBuf::from))
                .flatten()
        })
        .ok_or_else(|| unavailable("the process is not in a unified cgroup"))
}

pub(super) fn require_strict_descendant(
    current: &Path,
    root: &Path,
) -> Result<(), ContainmentError> {
    let current = current.to_string_lossy();
    let root = root.to_string_lossy();
    let prefix = if root == "/" {
        "/".to_owned()
    } else {
        format!("{root}/")
    };
    if current == root || !current.starts_with(&prefix) {
        return Err(unavailable(
            "supervisor membership is not a strict descendant of the delegated root",
        ));
    }
    Ok(())
}

pub(super) fn most_specific_covering_mount(path: &Path) -> Result<CgroupMount, ContainmentError> {
    let text = fs::read_to_string("/proc/self/mountinfo")
        .map_err(|error| unavailable(format!("reading /proc/self/mountinfo: {error}")))?;
    select_cgroup2_mount(&text, path)
}

pub(super) fn select_cgroup2_mount(
    text: &str,
    path: &Path,
) -> Result<CgroupMount, ContainmentError> {
    let mounts = text
        .lines()
        .filter_map(parse_cgroup2_mount)
        .collect::<Vec<_>>();
    Ok(select_most_specific_covering_mount(&mounts, path)?.clone())
}

pub(super) fn select_most_specific_covering_mount<'a>(
    mounts: &'a [CgroupMount],
    path: &Path,
) -> Result<&'a CgroupMount, ContainmentError> {
    let matches = mounts
        .iter()
        .filter(|mount| hierarchy_is_under(path, Path::new(&mount.root)))
        .collect::<Vec<_>>();
    let Some(longest) = matches
        .iter()
        .map(|mount| component_count(Path::new(&mount.root)))
        .max()
    else {
        return Err(unavailable(
            "no visible cgroup-v2 mount covers the delegated root",
        ));
    };
    let mut selected = matches
        .into_iter()
        .filter(|mount| component_count(Path::new(&mount.root)) == longest);
    let Some(first) = selected.next() else {
        return Err(unavailable("cgroup-v2 mount mapping is ambiguous"));
    };
    if selected.next().is_some() {
        return Err(unavailable("cgroup-v2 mount mapping is ambiguous"));
    }
    Ok(first)
}

pub(super) fn hierarchy_is_under(path: &Path, root: &Path) -> bool {
    if root == Path::new("/") {
        return path.is_absolute();
    }
    path == root || path.strip_prefix(root).is_ok()
}

pub(super) fn component_count(path: &Path) -> usize {
    path.components()
        .filter(|component| matches!(component, std::path::Component::Normal(_)))
        .count()
}

pub(super) fn open_mapped_root(
    mount: &CgroupMount,
    hierarchy: &Path,
) -> Result<OwnedFd, ContainmentError> {
    let mut current = open_absolute_directory(&mount.mountpoint)?;
    let root = Path::new(&mount.root);
    let suffix = if root == Path::new("/") {
        hierarchy.strip_prefix("/").unwrap_or(hierarchy)
    } else {
        hierarchy
            .strip_prefix(root)
            .map_err(|_| unavailable("mount root mapping escaped"))?
    };
    for component in suffix.components() {
        let std::path::Component::Normal(component) = component else {
            return Err(unavailable("delegated root mapping contains traversal"));
        };
        let name = cstring_os(component)?;
        // SAFETY: current is an owned directory fd and name remains live for this openat call.
        let fd = unsafe {
            libc::openat(
                current.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(unavailable(format!(
                "opening mapped delegated root: {}",
                std::io::Error::last_os_error()
            )));
        }
        // SAFETY: openat returned a fresh descriptor and current is replaced only after ownership transfer.
        current = unsafe { OwnedFd::from_raw_fd(fd) };
    }
    Ok(current)
}

pub(super) fn open_absolute_directory(path: &Path) -> Result<OwnedFd, ContainmentError> {
    if !path.is_absolute() {
        return Err(unavailable("cgroup-v2 mountpoint is not absolute"));
    }
    let root = cstring("/")?;
    // SAFETY: root is live NUL-terminated storage; the returned descriptor is newly owned.
    let root_fd = unsafe {
        libc::open(
            root.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if root_fd < 0 {
        return Err(unavailable(format!(
            "opening root for cgroup-v2 mount: {}",
            std::io::Error::last_os_error()
        )));
    }
    // SAFETY: open returned a fresh descriptor with no Rust owner; this transfer gives it one
    // OwnedFd owner.
    let mut current = unsafe { OwnedFd::from_raw_fd(root_fd) };
    for component in path.components() {
        let component = match component {
            std::path::Component::RootDir => continue,
            std::path::Component::Normal(component) => component,
            _ => {
                return Err(unavailable(
                    "cgroup-v2 mountpoint contains unsupported traversal",
                ));
            }
        };
        let name = cstring_os(component)?;
        // SAFETY: current is an owned directory fd and name remains live for this openat call.
        let fd = unsafe {
            libc::openat(
                current.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(unavailable(format!(
                "opening cgroup-v2 mount component: {}",
                std::io::Error::last_os_error()
            )));
        }
        // SAFETY: openat returned a fresh descriptor and current is replaced only after ownership transfer.
        current = unsafe { OwnedFd::from_raw_fd(fd) };
    }
    Ok(current)
}

pub(super) fn require_empty_root_and_memory_delegation(
    root: RawFd,
) -> Result<(), ContainmentError> {
    if read_text_at(root, "cgroup.type")?.trim() != "domain" {
        return Err(unavailable(
            "configured delegated root is not a normal domain cgroup",
        ));
    }
    if !read_text_at(root, "cgroup.procs")?.trim().is_empty() {
        return Err(unavailable(
            "configured delegated root cgroup.procs is not empty",
        ));
    }
    if !read_text_at(root, "cgroup.subtree_control")?
        .split_whitespace()
        .any(|value| value == "memory")
    {
        return Err(unavailable(
            "configured delegated root does not delegate memory",
        ));
    }
    Ok(())
}

pub(super) fn parse_cgroup2_mount(line: &str) -> Option<CgroupMount> {
    let (left, right) = line.split_once(" - ")?;
    let left = left.split_whitespace().collect::<Vec<_>>();
    let right = right.split_whitespace().collect::<Vec<_>>();
    if right.first().copied() != Some("cgroup2") || left.len() < 5 {
        return None;
    }
    Some(CgroupMount {
        root: decode_mountinfo_field(left[3]),
        mountpoint: PathBuf::from(decode_mountinfo_field(left[4])),
    })
}

pub(super) fn decode_mountinfo_field(value: &str) -> String {
    let mut decoded = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            let code = chars.by_ref().take(3).collect::<String>();
            match code.as_str() {
                "040" => decoded.push(' '),
                "011" => decoded.push('\t'),
                "012" => decoded.push('\n'),
                "134" => decoded.push('\\'),
                _ => {
                    decoded.push('\\');
                    decoded.push_str(&code);
                }
            }
        } else {
            decoded.push(ch);
        }
    }
    decoded
}
