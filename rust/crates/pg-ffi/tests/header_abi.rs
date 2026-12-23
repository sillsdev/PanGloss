//! Test-only compilation, linkage, and execution of the installed C ABI header.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static SCRATCH_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// `<target>/<profile>`: the parent of this test executable's nearest `deps` (older cargo) or `build` (cargo 1.100+) ancestor.
fn target_profile() -> PathBuf {
    let exe = std::env::current_exe().expect("locate the running test executable");
    exe.ancestors()
        .skip(1)
        .find(|dir| {
            matches!(
                dir.file_name().and_then(|n| n.to_str()),
                Some("deps" | "build")
            )
        })
        .and_then(Path::parent)
        .expect("test executable lives under <target>/<profile>/deps or <target>/<profile>/build")
        .to_path_buf()
}

/// What a library of this test build carries: a release's build id follows its sources; a dev build's does not, so there it is the header.
fn this_builds_stamp() -> &'static [u8] {
    if cfg!(debug_assertions) {
        include_bytes!("../include/pangloss.h")
    } else {
        pg_service::ENGINE_BUILD.as_bytes()
    }
}

fn built_from_these_sources(library: &[u8]) -> bool {
    let stamp = this_builds_stamp();
    library.windows(stamp.len()).any(|window| window == stamp)
}

fn library_file_name() -> String {
    format!(
        "{}pangloss_ffi{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    )
}

/// The directory under `profile` holding the pg-ffi library of this test run; a missing or older one fails.
fn library_dir_under(profile: &Path) -> PathBuf {
    let file = library_file_name();
    let dir = [profile.join("deps"), profile.to_path_buf()]
        .into_iter()
        .find(|dir| dir.join(&file).is_file())
        .unwrap_or_else(|| panic!("the test build left no {file} next to this test executable"));
    if !cfg!(debug_assertions) {
        assert_ne!(
            pg_service::BUILD_REVISION,
            "unknown",
            "this release build has no source digest, so an old {file} cannot be told apart"
        );
    }
    let library = std::fs::read(dir.join(&file)).expect("read the pg-ffi library");
    assert!(
        built_from_these_sources(&library),
        "{} is not from this build ({}); rebuild it with `pg.ps1 -Mode test -Package pg-ffi`",
        dir.join(&file).display(),
        pg_service::ENGINE_BUILD
    );
    dir
}

struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(target: &Path) -> Self {
        let sequence = SCRATCH_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = target.join(format!(
            "header-abi-smoke-{}-{sequence}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create unique header smoke scratch directory");
        Self(path)
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).expect("remove header smoke scratch directory");
    }
}

fn compile_and_run(source: &str, cpp: bool, scratch: &Path) {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let target = library_dir_under(&target_profile());
    let stem = if cpp {
        "pangloss_header_cpp"
    } else {
        "pangloss_header_c"
    };
    let exe = scratch.join(format!("{stem}{}", std::env::consts::EXE_SUFFIX));
    let rustc = Command::new("rustc").arg("-vV").output().unwrap();
    let version = String::from_utf8(rustc.stdout).unwrap();
    let host = version
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .unwrap();
    let compiler = cc::Build::new()
        .cpp(cpp)
        .host(host)
        .target(host)
        .opt_level(0)
        .debug(false)
        .cargo_metadata(false)
        .get_compiler();
    let mut command = compiler.to_command();
    if compiler.is_like_msvc() {
        command
            .arg("/nologo")
            .arg("/WX")
            .arg("/W4")
            .arg(format!("/I{}", manifest.join("include").display()))
            .arg(manifest.join("tests").join(source))
            .arg(target.join("pangloss_ffi.dll.lib"))
            .arg(format!(
                "/Fo:{}",
                scratch.join(format!("{stem}.obj")).display()
            ))
            .arg(format!("/Fe:{}", exe.display()));
    } else {
        command
            .arg("-Werror")
            .arg("-Wall")
            .arg("-Wextra")
            .arg("-I")
            .arg(manifest.join("include"))
            .arg(manifest.join("tests").join(source))
            .arg("-L")
            .arg(&target)
            .arg("-lpangloss_ffi")
            .arg("-o")
            .arg(&exe);
    }
    let status = command.status().expect("run native compiler");
    assert!(
        status.success(),
        "header smoke compiler failed: {command:?}"
    );

    #[cfg(target_os = "windows")]
    std::fs::copy(
        target.join("pangloss_ffi.dll"),
        scratch.join("pangloss_ffi.dll"),
    )
    .unwrap();
    let status = Command::new(&exe)
        .env("LD_LIBRARY_PATH", &target)
        .env("DYLD_LIBRARY_PATH", &target)
        .status()
        .expect("run linked header smoke");
    assert!(status.success(), "linked header smoke failed: {exe:?}");
}

#[test]
fn installed_header_compiles_links_and_runs_as_c_and_cpp() {
    let scratch = ScratchDir::new(&std::env::temp_dir());
    compile_and_run("header_smoke.c", false, &scratch.0);
    compile_and_run("header_smoke.cpp", true, &scratch.0);
}

#[test]
fn a_library_without_this_builds_stamp_is_refused() {
    assert!(!built_from_these_sources(
        b"pangloss/0.0.0+an-earlier-build"
    ));
    let carried = [b"\0before".as_slice(), this_builds_stamp()].concat();
    assert!(built_from_these_sources(&carried));
}

#[test]
#[should_panic(expected = "is not from this build")]
fn a_stale_library_in_the_target_directory_is_refused() {
    let scratch = ScratchDir::new(&std::env::temp_dir());
    let stale = scratch.0.join(library_file_name());
    std::fs::write(stale, b"pangloss/0.0.0+an-earlier-build").unwrap();
    library_dir_under(&scratch.0);
}

#[test]
fn scratch_directories_are_unique_and_removed_on_drop() {
    let first = ScratchDir::new(&std::env::temp_dir());
    let first_path = first.0.clone();
    let second = ScratchDir::new(&std::env::temp_dir());
    let second_path = second.0.clone();
    assert_ne!(first_path, second_path);
    assert!(first_path.is_dir());
    assert!(second_path.is_dir());
    drop(first);
    drop(second);
    assert!(!first_path.exists());
    assert!(!second_path.exists());
}
