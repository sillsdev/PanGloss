// Included test files share support modules (`mod common;`), so each is loaded once per includer.
#![allow(clippy::duplicate_mod)]

#[path = "../adhoc_facts.rs"]
mod adhoc_facts;
#[path = "../authored_facts.rs"]
mod authored_facts;
#[path = "../complex_form_facts.rs"]
mod complex_form_facts;
#[path = "../compound_facts.rs"]
mod compound_facts;
#[path = "../environment_facts.rs"]
mod environment_facts;
#[path = "../environment_side_facts.rs"]
mod environment_side_facts;
#[path = "../format_doc_parity.rs"]
mod format_doc_parity;
#[path = "../gate_facts.rs"]
mod gate_facts;
#[path = "../object_state_facts.rs"]
mod object_state_facts;
#[path = "../process_allomorph_facts.rs"]
mod process_allomorph_facts;
#[path = "../publication_facts.rs"]
mod publication_facts;
#[path = "../rule_facts.rs"]
mod rule_facts;
#[path = "../schema_facts.rs"]
mod schema_facts;
#[path = "../statement_reference_facts.rs"]
mod statement_reference_facts;
#[path = "../stats_facts.rs"]
mod stats_facts;
#[path = "../stem_name_facts.rs"]
mod stem_name_facts;
#[path = "../template_facts.rs"]
mod template_facts;
#[path = "../uppercase_guid_facts.rs"]
mod uppercase_guid_facts;
