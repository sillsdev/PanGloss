---
semantics: true
---
- Parsing no longer overflows the stack on a realizational rule that adds nothing, shortens or reorders its input: analysis undoes a realizational rule at most once, as often as synthesis applies it (#1704)
