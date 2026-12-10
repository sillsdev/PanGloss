# screen-ball

Ledger entry (format: `.claude/skills/optimization-research/references/ledger-format.md`). Back to the [ledger](README.md).

Tags: VERIFIED (code read), MEASURED (real runs).

- **Status:** landed (PanGloss #1094, slice 1 of #919; the seam exists, `suggest` switches to it in a later PR).
- **Blowup it targets:** `suggest` screens edit-k candidates one at a time: 100,000 to 420,000 candidates per word at two edits on one Northern Sami lane grammar, about 100 s to 450 s per word.
- **Mechanism (VERIFIED):** the edit ball of the word is one automaton on the surface tape. A backward pass pulls it up through the layers with the screen's own pre-image and keeps each layer's language; a forward pass intersects each layer's image with the kept language above it. The result is exactly `ball ∩ Range(L0 .. Ln)`: the candidates the per-candidate screen answers `yes` for. Tests: `screen::ball_tests` in pg-cascade (random stacks against per-candidate screening, the ball against a hand-built edit closure) and `screen::ball_tests` in pg-service.
- **Caps:** the screen's state, byte and step caps are spent once on the whole ball. A cap gives undecided for the whole ball, never `no`, and the caller keeps the candidate-at-a-time path. The request's cancel and wall clock stop the run between pre-images and every 256 product nodes; its memory bound lowers the byte cap. Nothing is kept after the call: no memo.
- **Where in PanGloss:** `rust/crates/pg-cascade/src/screen/ball.rs`, `ball_run.rs`; seam `ScreenSession::survivors` in `rust/crates/pg-service/src/screen/ball.rs`. Not a parser change: no C# counterpart, no Machine issue.
- **Determinised languages (MEASURED):** a ball's kept layer languages and forward languages are determinised and minimised when that costs at most twice their states plus a fixed allowance, else kept as they are. On one Tamil lane grammar at two edits, 9 of 10 balls hit the state cap before and 0 of 10 after, at a mean of 0.3 s a ball; two edits on the Northern Sami grammar went from 0.19 to 0.14 s with 0 of 10 capped both ways. Exactness: the determinised language is the same language; survivor sets matched the per-candidate path where compared.
- **Parity risk:** none for parses; the screen answers are relation-exact. Open: a ball whose determinised languages still pass the caps stays on the per-candidate path.
