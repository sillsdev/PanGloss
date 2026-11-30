# Singleton compound root boundary

A lexical entry spells a boundary inside its own root (`t+a`) while the compound rules also write that boundary at the junction. C# accepts the typed boundary inside the root. The singleton FST route drops boundaries from root spellings, so it must refuse rather than compile and miss.

The verdict originates in PanGloss FST spelling admission. Signatures and rule traces come from C# HermitCrab at Machine `1ddef2bd2f1503717de95556116df8e4a63846d6` with suite `a0094a3f97ddaa4a4dc4c4718ba6ea44869e254d`. The fixture uses FieldWorks phoneme and boundary codes and compound rules. The word list holds the words C# accepts over the grammar's symbols.

upstream: not-producible: row 29 a root spells + between two of its own segments

## Why FieldWorks cannot produce this

row 29 of fieldworks-cannot-say.md: a root spells + between two of its own segments, which HCLoader
does not write

Oracle: founding-oracle
