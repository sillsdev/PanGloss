// Included test files share support modules (`mod cascade_fuzz;`), so each is loaded once per includer.
#![allow(clippy::duplicate_mod)]

#[path = "../before_compounding_refusal.rs"]
mod before_compounding_refusal;
#[path = "../cascade_admission_census.rs"]
mod cascade_admission_census;
#[path = "../cascade_class_membership_gate.rs"]
mod cascade_class_membership_gate;
#[path = "../cascade_env_witness_gate.rs"]
mod cascade_env_witness_gate;
#[path = "../cascade_fuzz_gate.rs"]
mod cascade_fuzz_gate;
#[path = "../cascade_joint_close.rs"]
mod cascade_joint_close;
#[path = "../cascade_phon_edit_differential.rs"]
mod cascade_phon_edit_differential;
#[path = "../cascade_query_gate.rs"]
mod cascade_query_gate;
#[path = "../cascade_query_head_conformance_sweep.rs"]
mod cascade_query_head_conformance_sweep;
#[path = "../cascade_screen_agreement.rs"]
mod cascade_screen_agreement;
#[path = "../cascade_screen_conformance_gate.rs"]
mod cascade_screen_conformance_gate;
#[path = "../cascade_sena_recall.rs"]
mod cascade_sena_recall;
#[path = "../cascade_template_stage.rs"]
mod cascade_template_stage;
#[path = "../cascade_w11_templates.rs"]
mod cascade_w11_templates;
#[path = "../cascade_w5_fuzz.rs"]
mod cascade_w5_fuzz;
#[path = "../cascade_w6_fuzz.rs"]
mod cascade_w6_fuzz;
#[path = "../cascade_w9_fuzz.rs"]
mod cascade_w9_fuzz;
