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
    let mut snapshot = None;
    let mut out = None;
    let mut json = false;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        if arg == "--json" {
            json = true;
        } else if arg == "--out" {
            let value = it.next().ok_or("usage_error: --out needs a path")?;
            out = Some(PathBuf::from(value));
        } else if let Some(value) = arg.strip_prefix("--out=") {
            out = Some(PathBuf::from(value));
        } else if arg.starts_with("--") {
            return Err(format!("usage_error: unknown option {arg}"));
        } else if snapshot.replace(PathBuf::from(arg)).is_some() {
            return Err("usage_error: export-hc-xml takes one snapshot".to_string());
        }
    }
    let snapshot = snapshot.ok_or(
        "usage_error: usage: pangloss export-hc-xml <snapshot.json> [--out <file.xml>] [--json]",
    )?;
    if json && out.is_none() {
        return Err(
            "usage_error: --json needs --out, because the XML itself is the stdout data without it"
                .to_string(),
        );
    }
    Ok(Args {
        snapshot,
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
        Err(message) => {
            let (code, rest) = message
                .split_once(": ")
                .unwrap_or(("usage_error", &message));
            return fail(code, rest);
        }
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
