//! `use_resource_profile` sets the `QuerySet` batch budget a `--query` run hands the engine, and nothing else.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use super::ScreenSession;
use crate::resource_profile::ResourceProfile;

const GRAMMAR: &str = include_str!("../../tests/data/screen-guess-roots-grammar.xml");

#[test]
fn a_profile_sets_the_query_table_budget_and_balanced_is_the_default() {
    let session = ScreenSession::build(Arc::new(pg_grammar::load(GRAMMAR).expect("fixture loads")));
    let budget = || session.query_table_bytes.load(Ordering::Relaxed);
    assert_eq!(
        budget(),
        ResourceProfile::Balanced.screen_query_table_bytes()
    );
    for profile in [
        ResourceProfile::LowMemory,
        ResourceProfile::Throughput,
        ResourceProfile::Balanced,
    ] {
        session.use_resource_profile(profile);
        assert_eq!(budget(), profile.screen_query_table_bytes());
    }
}
