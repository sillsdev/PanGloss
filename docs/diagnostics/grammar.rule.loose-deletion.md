# grammar.rule.loose-deletion

Deletion rule too general

Level: **warning**

## Explanation

This phonological rule deletes a segment of a class next to a segment of the same class (or a wider one), and nothing requires the two to be the same segment. It therefore deletes any member of the class after (or before) any member, not only an identical one such as a geminate. When PanGloss analyses a word it must undo the deletion, so it restores a member of the class at every such position, which multiplies the analyses and the work for long words and compounds. Rules with a variable that ties the input to its neighbour, a single-segment input, or a narrower input class are not reported.

## What to do

In Grammar > Phonological Rules, open the named rule. If it should delete only the second half of a geminate, write one right-hand side per segment (for example k → ∅ / k __), or give the segments phonological features and bind the input and its neighbour with the same variable. If the wide deletion is intended, narrow the input class or the environment.

## FieldWorks places

| Tool | Field |
|---|---|
| `PhonologicalRuleEdit` | Environment |

## Background

# How the parser uses a FieldWorks project

The importer reads FieldWorks project data and builds a grammar the parser can run. A diagnostic identifies a source condition or a construction the parser could not represent. Read its description for the named object, field, and observed cause.

Some findings describe source data that is missing or inconsistent. Others describe a valid construction that the current parser skips, approximates, or handles with a reduced set of constraints. The next step depends on the outcome: repair a demonstrated source defect, and preserve valid linguistic data when the finding describes a parser limitation.

A FieldWorks destination is included only when the relevant tool path is known. A missing destination means the finding is grammar-wide, its source owner varies, or no verified editable field is established. Use the diagnostic description to locate the source data, then report a valid case the parser cannot preserve.

[All diagnostic codes](../grammar-diagnostics-reference.md) · [Report format](../grammar-diagnostics.md)
