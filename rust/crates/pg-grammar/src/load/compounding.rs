use super::{parse_strict_bool, GrammarError, Node};

pub(super) struct BeforeCompoundingOptions {
    pub(super) max_apps: u16,
    pub(super) inflect: bool,
    pub(super) derive: bool,
    pub(super) require_affixed: bool,
}

pub(super) fn before_compounding_options(
    comp: &Node,
) -> Result<BeforeCompoundingOptions, GrammarError> {
    let max_apps = match comp.attr_ne("multipleApplication") {
        Some(s) => s
            .parse()
            .map_err(|_| GrammarError::Semantic(format!("bad multipleApplication '{s}'")))?,
        None => 1,
    };
    let inflect = parse_strict_bool(comp, "inflectBeforeCompounding")?;
    let derive = parse_strict_bool(comp, "deriveBeforeCompounding")?;
    let require_affixed = parse_strict_bool(comp, "requireAffixedNonHead")?;
    if require_affixed && !inflect && !derive {
        let id = comp.attr("id").unwrap_or("");
        return Err(GrammarError::Semantic(format!(
            "compounding rule '{id}' sets requireAffixedNonHead=\"true\" without inflectBeforeCompounding or deriveBeforeCompounding"
        )));
    }
    Ok(BeforeCompoundingOptions {
        max_apps,
        inflect,
        derive,
        require_affixed,
    })
}
