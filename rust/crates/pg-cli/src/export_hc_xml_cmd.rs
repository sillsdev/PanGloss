//! `pangloss export-hc-xml <snapshot.json> [--out <file.xml>] [--json]`: the HC XML the C# loader reads for a snapshot.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;

use sha2::{Digest, Sha256};

const SCHEMA: &str = "pangloss.export-hc-xml";
const MAX_REFUSALS: usize = 50;
const SCHEMA_VERSION: u32 = 1;

struct Args {
    snapshot: PathBuf,
    out: Option<PathBuf>,
    json: bool,
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let parsed = crate::cli_args::parse("export-hc-xml", args)?;
    let out = parsed.value("--out").map(PathBuf::from);
    let json = parsed.has("--json");
    if json && out.is_none() {
        return Err(crate::cli_args::usage(
            "export-hc-xml",
            "--json needs --out, because the XML itself is the stdout data without it",
        ));
    }
    Ok(Args {
        snapshot: PathBuf::from(&parsed.positionals()[0]),
        out,
        json,
    })
}

fn fail(code: &str, message: &str) -> ExitCode {
    eprintln!("pangloss export-hc-xml: {code}: {message}");
    ExitCode::FAILURE
}

fn print_json(doc: &serde_json::Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(doc).expect("a JSON value serializes")
    );
}

pub(crate) fn run_export_hc_xml(args: &[String]) -> ExitCode {
    let parsed = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(message) => return crate::cli_args::exit_usage(&message),
    };
    let text = match std::fs::read_to_string(&parsed.snapshot) {
        Ok(text) => text,
        Err(e) => {
            return fail(
                "snapshot_unreadable",
                &format!("{}: {e}", parsed.snapshot.display()),
            )
        }
    };
    let snapshot = match pg_snapshot::Snapshot::from_json(&text) {
        Ok(snapshot) => snapshot,
        Err(e) => return fail("snapshot_invalid", &e.to_string()),
    };
    let xml = match pg_grammar::export_hc_xml(&snapshot) {
        Ok(xml) => xml,
        Err(e) => {
            if parsed.json {
                print_json(&serde_json::json!({
                    "schema": SCHEMA,
                    "schemaVersion": SCHEMA_VERSION,
                    "status": "refused",
                    "refusals": &e.refusals[..e.refusals.len().min(MAX_REFUSALS)],
                    "refusalCount": e.refusals.len(),
                }));
            }
            for r in &e.refusals {
                eprintln!("pangloss export-hc-xml: refused: {}: {}", r.code, r.message);
            }
            return ExitCode::FAILURE;
        }
    };
    let Some(out) = parsed.out else {
        print!("{xml}");
        return ExitCode::SUCCESS;
    };
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&out)
        .and_then(|mut f| f.write_all(xml.as_bytes()));
    if let Err(e) = written {
        return fail("output_unwritable", &format!("{}: {e}", out.display()));
    }
    if parsed.json {
        let sha: String = Sha256::digest(xml.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        print_json(&serde_json::json!({
            "schema": SCHEMA,
            "schemaVersion": SCHEMA_VERSION,
            "status": "ok",
            "out": out.display().to_string(),
            "bytes": xml.len(),
            "sha256": sha,
            "refusals": [],
        }));
    } else {
        println!("wrote {} ({} bytes)", out.display(), xml.len());
    }
    ExitCode::SUCCESS
}
