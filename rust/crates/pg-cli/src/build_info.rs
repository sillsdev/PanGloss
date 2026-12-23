//! Build provenance embedded in the executable.

pub(crate) fn embedded_build_info() -> &'static str {
    pg_service::ENGINE_BUILD
}

/// The build as batch stats and facts record it, to be compared: two builds that share an `+unknown` id differ here by their program hash.
pub(crate) fn comparable_build() -> &'static str {
    pg_service::engine_identity().unwrap_or(pg_service::ENGINE_BUILD)
}

/// `--version`: the release on the first line, which release smoke tests compare, then the build id.
pub(crate) fn print_version() -> std::process::ExitCode {
    match write_version(&mut std::io::stdout().lock()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        // Unix ends the process by SIGPIPE before this is reached; Windows reports the closed pipe as an error. Either way the reader chose to stop, so end quietly.
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => {
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            let error = crate::cli_error::CliError::new(
                crate::cli_error::INTERNAL,
                format!("could not write the version to stdout: {error}"),
            );
            crate::cli_error::report("--version", false, &error)
        }
    }
}

/// Writes both lines with one `write` call. `println!` with format arguments hands the pieces to stdout's line buffer separately, which flushes the first line and then, later, the second; a reader that stops after the first line (`| head -n 1`) can close the pipe between the two, and the second write kills the CLI with SIGPIPE (exit 141, which `set -o pipefail` reports).
fn write_version(out: &mut impl std::io::Write) -> std::io::Result<()> {
    let text = format!(
        "pangloss {}\nbuild {}\n",
        env!("CARGO_PKG_VERSION"),
        embedded_build_info()
    );
    out.write_all(text.as_bytes())?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use std::io::{LineWriter, Write};

    /// Counts the `write` calls that reach the underlying stream.
    struct CountingWriter {
        writes: usize,
        bytes: Vec<u8>,
    }

    impl Write for CountingWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.writes += 1;
            self.bytes.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn version_reaches_a_line_buffered_stdout_in_one_write() {
        let mut out = LineWriter::new(CountingWriter {
            writes: 0,
            bytes: Vec::new(),
        });
        super::write_version(&mut out).unwrap();
        let inner = out.get_ref();
        assert_eq!(
            inner.writes, 1,
            "two writes let a closed pipe split the output"
        );
        let text = String::from_utf8(inner.bytes.clone()).unwrap();
        assert!(text.starts_with("pangloss "), "{text}");
        assert_eq!(text.lines().count(), 2, "{text}");
    }
}
