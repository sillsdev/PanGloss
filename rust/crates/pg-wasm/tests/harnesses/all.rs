// One test binary for the crate: each file below is a module.
#[path = "../mpr_allocation.rs"]
mod mpr_allocation;
#[path = "../query_words.rs"]
mod query_words;
#[path = "../service_transcripts.rs"]
mod service_transcripts;
#[path = "../session_cancel.rs"]
mod session_cancel;
#[path = "../session_limits.rs"]
mod session_limits;
#[path = "../session_packs.rs"]
mod session_packs;
#[path = "../session_transcripts.rs"]
mod session_transcripts;
#[path = "../translation.rs"]
mod translation;
#[path = "../wasm_excludes_compiler.rs"]
mod wasm_excludes_compiler;
