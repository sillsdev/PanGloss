---
semantics: true
---
- Parsing no longer overflows the stack on a realizational rule that adds nothing, shortens or reorders its input: analysis undoes a realizational rule at most once, as often as synthesis applies it (#1704)
- An affix rule that changes nothing is no longer undone more than ten times, so a very large `multipleApplication` count cannot exhaust the stack (#1704)
