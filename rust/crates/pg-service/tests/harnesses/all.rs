// One test binary for the crate: each file below is a module.
#[path = "../check.rs"]
mod check;
#[path = "../dependency_graph.rs"]
mod dependency_graph;
#[path = "../dictionaries.rs"]
mod dictionaries;
#[path = "../handle.rs"]
mod handle;
#[path = "../lexicon.rs"]
mod lexicon;
#[path = "../phonetic_contract.rs"]
mod phonetic_contract;
#[path = "../schema_drift.rs"]
mod schema_drift;
#[cfg(feature = "screen")]
#[path = "../screen_stop.rs"]
mod screen_stop;
#[path = "../segment.rs"]
mod segment;
#[path = "../stems.rs"]
mod stems;
#[path = "../suggest.rs"]
mod suggest;
#[path = "../transcripts.rs"]
mod transcripts;
#[path = "../verdict.rs"]
mod verdict;
