use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use tempfile::TempPath;

pub const STAGE_CLEANUP_ARG: &str = "--internal-stats-stage-cleanup";
const PREFIX: &str = "pangloss-stats-";

/// A live batch rewrites its staging file continuously, so a file untouched this long is a dead batch's.
pub const STALE_STAGE_AGE: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// What `sweep_stale_stages` removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StageSweep {
    pub files: u64,
    pub bytes: u64,
    pub skipped: u64,
}

/// Deletes `pangloss-stats-*` staging files in `directory` not modified for `max_age`; files it cannot inspect or delete are counted in `skipped`.
pub fn sweep_stale_stages(
    directory: &Path,
    max_age: std::time::Duration,
) -> io::Result<StageSweep> {
    let mut sweep = StageSweep::default();
    let now = std::time::SystemTime::now();
    for entry in std::fs::read_dir(directory)? {
        let Ok(entry) = entry else {
            sweep.skipped += 1;
            continue;
        };
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.starts_with(PREFIX)
            || !name
                .bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == b'-')
        {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            sweep.skipped += 1;
            continue;
        };
        let age = meta
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok());
        if meta.is_file() && age.is_some_and(|age| age >= max_age) {
            match std::fs::remove_file(entry.path()) {
                Ok(()) => {
                    sweep.files += 1;
                    sweep.bytes += meta.len();
                }
                Err(_) => sweep.skipped += 1,
            }
        }
    }
    Ok(sweep)
}

pub(super) enum StageFile {
    Local(TempPath),
    Supervised { path: PathBuf, _keeper: Keeper },
}

fn create_stage(directory: &Path) -> io::Result<TempPath> {
    Ok(tempfile::Builder::new()
        .prefix(PREFIX)
        .tempfile_in(directory)?
        .into_temp_path())
}

impl StageFile {
    pub(super) fn local(directory: &Path) -> io::Result<Self> {
        Ok(Self::Local(create_stage(directory)?))
    }

    pub(super) fn supervised(directory: &Path) -> io::Result<Self> {
        let mut command = Command::new(std::env::current_exe()?);
        command
            .arg(STAGE_CLEANUP_ARG)
            .arg(directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        // The keeper must survive a terminal interrupt of the batch.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        #[cfg(windows)]
        {
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            std::os::windows::process::CommandExt::creation_flags(
                &mut command,
                CREATE_NEW_PROCESS_GROUP,
            );
        }
        let mut keeper = Keeper(command.spawn()?);
        let mut name = String::new();
        BufReader::new(keeper.0.stdout.take().expect("piped stage name")).read_line(&mut name)?;
        let name = name.trim_end_matches(['\r', '\n']);
        if !name.starts_with(PREFIX)
            || !name
                .bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == b'-')
        {
            return Err(io::Error::other(
                "stats staging process did not return a temporary file name",
            ));
        }
        Ok(Self::Supervised {
            path: directory.join(name),
            _keeper: keeper,
        })
    }

    pub(super) fn path(&self) -> &Path {
        match self {
            Self::Local(path) => path,
            Self::Supervised { path, .. } => path,
        }
    }
}

pub(super) struct Keeper(Child);

impl Drop for Keeper {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

/// Owns the staging pathname until the batch closes its pipe or exits.
pub fn clean_up_stage(directory: &Path) -> io::Result<()> {
    let path = create_stage(directory)?;
    let mut stdout = io::stdout().lock();
    writeln!(
        stdout,
        "{}",
        path.file_name().expect("stage file name").to_string_lossy()
    )?;
    stdout.flush()?;
    drop(stdout);
    io::copy(&mut io::stdin().lock(), &mut io::sink())?;
    #[cfg(windows)]
    {
        // An interrupted process can close the pipe before Windows closes its SQLite handles.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            match std::fs::remove_file(&path) {
                Err(error)
                    if error.raw_os_error() == Some(32) && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => return Ok(()),
            }
        }
    }
    #[cfg(not(windows))]
    path.close()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    #[test]
    fn only_old_stage_files_with_the_exact_name_form_are_swept() {
        let dir = tempfile::tempdir().unwrap();
        let age = |name: &str, hours: u64| {
            let path = dir.path().join(name);
            std::fs::write(&path, vec![0u8; 100]).unwrap();
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(hours * 3600))
                .unwrap();
        };
        age("pangloss-stats-AbC123", 48);
        age("pangloss-stats-Live99", 1);
        age("pangloss-stats-old.sqlite", 48);
        age("cache.sqlite", 48);
        let sweep = sweep_stale_stages(dir.path(), STALE_STAGE_AGE).unwrap();
        assert_eq!(
            sweep,
            StageSweep {
                files: 1,
                bytes: 100,
                skipped: 0
            }
        );
        assert!(!dir.path().join("pangloss-stats-AbC123").exists());
        assert!(dir.path().join("pangloss-stats-Live99").exists());
        assert!(dir.path().join("pangloss-stats-old.sqlite").exists());
        assert!(dir.path().join("cache.sqlite").exists());
    }

    #[test]
    fn a_non_file_entry_with_a_stage_name_is_passed_over() {
        let dir = tempfile::tempdir().unwrap();
        let old = SystemTime::now() - Duration::from_secs(48 * 3600);
        let make = |name: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, [0u8; 10]).unwrap();
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(old).unwrap();
        };
        make("pangloss-stats-Good1");
        // A directory with a stage-like name is not a file, so it is passed over, and a later entry still sweeps.
        std::fs::create_dir(dir.path().join("pangloss-stats-Dir1")).unwrap();
        make("pangloss-stats-Good2");
        let sweep = sweep_stale_stages(dir.path(), STALE_STAGE_AGE).unwrap();
        assert_eq!(sweep.files, 2);
        assert_eq!(sweep.skipped, 0);
    }

    #[test]
    #[cfg(unix)]
    fn a_stale_stage_in_a_read_only_directory_is_skipped_not_fatal() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pangloss-stats-Stuck1");
        std::fs::write(&path, [0u8; 10]).unwrap();
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(48 * 3600))
            .unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
        let sweep = sweep_stale_stages(dir.path(), STALE_STAGE_AGE);
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        let sweep = sweep.unwrap();
        // Root ignores directory permissions, so only assert the sweep never errors.
        assert_eq!(sweep.files + sweep.skipped, 1);
    }
}
