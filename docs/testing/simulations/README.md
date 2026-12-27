# Simulation sub-mode testing evidence

Evidence for **Simulation sub-mode** (`assets_playground`, `physics`, `physics_demo`,
`physics_collisions`, `mechanics_demo`, `demo`, `stairs_test`): physics/mechanics conformance
probes, asset-playground screenshots, and Simulation Scene Editor/Data-mode captures.

- `screenshots/` — curated current shots (e.g. `default-simulation-assets-playground.png`);
  naming `<feature>-<state>.png`, only current/correct states unless labelled `wrong-example`.
- `reports/` — Simulation-specific reports (`YYYY-MM-DD-<area>.md`): command, hashes/counts,
  PASS/FAIL, screenshot links.
- Shared baseline: latest [`../reports/2026-12-27-verify-all.md`](../reports/2026-12-27-verify-all.md) (historical snapshot [`../reports/verify-all-baseline.md`](../reports/verify-all-baseline.md)).
  Rules, matrix and full index: [`../README.md`](../README.md).

Run: `cargo test --workspace`, `headless check`/`run` on Simulation scenarios, `./scripts/verify-all.sh`;
visual checks only in a private `sway-test` session (`scripts/shot.sh <state>`) — never the desktop.
Simulation test-bench tools (impulse/teleport/spawn/reset) are planned, not built yet.
