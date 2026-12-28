- A grammar with a simultaneous rule that merges two or more sounds into one, over an input that can
  overlap itself (such as `aa > d`), now gets the warning `grammar.rule.unsupported-merge-overlap`.
  Write one iterative rule per environment instead, and one per value of the feature if the input uses an
  alpha variable; some words change (`aaa` becomes `da` left to right, or `ad` right to left). Readings
  and exit codes are unchanged.
