# Game sub-mode testing evidence

Evidence for **Game sub-mode** (`game_demo`, `.game.toml` sidecars, play window):
rooms/walls/doors, picking, Shift-run, carry/throw, Debug window, `--auto-inputs`/`--input-fifo`
captures and play-window screenshots.

- `screenshots/` — curated current shots: room wrong/correct reference pair, world/room views,
  Debug window, door closed / open-away. Known open issue: door open visual still renders
  closed (metadata 90°, collision opens/passes) — do not claim fixed. Naming `<feature>-<state>.png`; keep intentional
  `wrong` vs `correct` pairs labelled as such.
- `reports/` — Game-specific reports (`YYYY-MM-DD-<area>.md`): command, state/hash, counts,
  PASS/FAIL, screenshot links.
- Shared baseline: latest [`../reports/2026-12-27-verify-all.md`](../reports/2026-12-27-verify-all.md) (historical snapshot [`../reports/verify-all-baseline.md`](../reports/verify-all-baseline.md)).
  Rules, matrix and full index: [`../README.md`](../README.md).

Run: `cargo test -p engine-game`, `headless check scenarios/game_demo.toml`, `headless run
scenarios/game_demo.toml --steps 120`, `headless play scenarios/game_demo.toml ...`; visual
checks only in a private `sway-test` session (never the desktop), using the play window with
`--auto-inputs`/`--input-fifo` when key injection is unavailable.
