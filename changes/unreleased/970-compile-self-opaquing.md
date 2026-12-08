---
semantics: true
---
- A grammar built from a FieldWorks project now computes each simultaneous phonological subrule's self-opaquing flag as `load` and HermitCrab do; before, a feature-changing simultaneous rule whose environment contradicts its output was treated as not self-opaquing, so its analysis stopped after one un-application pass and could miss a root behind a chain of changed segments (#970)
