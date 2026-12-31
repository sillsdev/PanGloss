//! Metathesis rules, with `HCLoader`'s switch naming (`LoadMetathesisRule`).

use pg_snapshot::*;

use super::text::*;
use super::Exporter;

impl<'a> Exporter<'a> {
    /// The rule's id and element, or `None` for a rule `HCLoader` does not load or that cannot be written.
    pub(super) fn metathesis_rule(&mut self, r: &MetathesisRule) -> Option<(String, String)> {
        if r.left_switch_index < 0 || r.right_switch_index < 0 {
            return None;
        }
        let what = format!("phonological rule {:?}", r.name);
        let id = xml_id("pr", &r.guid);
        let contexts = &r.structural_description;
        let mut nodes = String::new();
        let mut node_ids = Vec::with_capacity(contexts.len());
        for (i, c) in contexts.iter().enumerate() {
            let mut built = Vec::new();
            self.context_node(c, &mut built, &what);
            if built.len() > 1 {
                self.refuse(
                    "metathesis_unsupported",
                    format!("{what}: one context builds several pattern nodes"),
                );
            }
            let node_id = format!("{id}_n{i}");
            node_ids.push(built.pop().map(|node| {
                let tag_end = node.find(' ').unwrap_or(node.len());
                nodes.push_str(&node[..tag_end]);
                nodes.push_str(&format!(" id=\"{node_id}\""));
                nodes.push_str(&node[tag_end..]);
                node_id
            }));
        }
        let at = |index: i32| {
            usize::try_from(index)
                .ok()
                .and_then(|i| node_ids.get(i).cloned().flatten())
        };
        // HCLoader names the group at the right switch index the left switch.
        let (Some(left), Some(right)) = (at(r.right_switch_index), at(r.left_switch_index)) else {
            self.refuse(
                "metathesis_unsupported",
                format!("{what}: a switch index names no pattern element"),
            );
            return None;
        };
        let mut flags = String::new();
        if contexts.first().is_some_and(|c| edge_is_boundary(c, true)) {
            flags.push_str(" initialBoundaryCondition=\"true\"");
        }
        if contexts.last().is_some_and(|c| edge_is_boundary(c, false)) {
            flags.push_str(" finalBoundaryCondition=\"true\"");
        }
        let order = match r.direction {
            RuleDirection::RightToLeft => "rightToLeftIterative",
            _ => "leftToRightIterative",
        };
        let xml = format!(
            "<MetathesisRule id=\"{id}\" leftSwitch=\"{left}\" rightSwitch=\"{right}\" multipleApplicationOrder=\"{order}\">\n<Name>{}</Name>\n<StructuralDescription><PhoneticTemplate{flags}><PhoneticSequence>{nodes}</PhoneticSequence></PhoneticTemplate></StructuralDescription>\n</MetathesisRule>\n",
            esc(&r.name)
        );
        Some((id, xml))
    }
}
