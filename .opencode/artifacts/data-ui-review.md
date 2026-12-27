# Data Analysis / Storage — UI review (app/render area, report only)

Scope: `crates/engine-app/src/data_ui.rs`, `lib.rs` (Data top bar / layout), `docs/editor-guide.md` §Data, Look B rules, current screenshots. No code changed for this report.

## Verdict

**Good foundation, not yet "great".** Honest score: **6.5/10** (Storage 7/10, Analysis 6/10).
The colour restyle fixed the "yellow everywhere" problem in Storage: only **4,729 yellow px = 0.41%** of `restyle-data-storage.png` (down from 8,499 px / 0.74% in `data-storage-final.png`), and **0 in-panel yellow fills** — the 2 yellow-filled controls are both top-bar tabs (`Data Analysis/Storage` 146×25, `Storage` 65×25); the other 12 yellow components are ≤1 px borders and 5–6 px dots. The remaining yellow problem is Analysis: **129,982 yellow px = 11.3%** of `restyle-data-analysis.png` (40 components = 2 top tabs + 38 identical 16×310 yellow bars; chart canvas is ~730 px of 1280 = 57% of the window). Structurally the Data mode still carries duplicated titles, a 12-tile wall, a flat pill-based Facets box that will not scale, and no Simulation/Game type split.

Measured screen inventory (`restyle-data-storage.png`, 1280×900):
- Top bar: 2 yellow-filled tabs (mode + Storage), 2 neutral tabs, 1 neutral button.
- Left panel (260 px): 4 nested containers + **12 stat tiles**, `Sources` 4 buttons, `Smart views` 8 pills, `Facets` (value pills), `Needed` rows, footer row.
- Center: heading `Data Analysis / Storage` (= duplication), search + toolbar (13 controls), 10 visible run rows with checkbox + 9 metadata fields + tag badges, `RUNS · 17` card header.

Data set used for facet assessment (`data/demo`, 17 runs / 7 datasets / 3 experiments / 10 scenario files): sources = **5** distinct, scenario paths = **6**, tags = **22** unique values (grows linearly with experiment vocabulary; tags facet alone already produces 22 pills).

## Strengths

1. **Storage is now visually calm**: neutral surfaces, thin 2 px accent bars on tiles, selected pills = neutral fill + yellow border/left bar — matches Look B and is readable at 1280×900.
2. **Collected/Smart views/Facets/Needed** is a coherent mental model (Store → views → filters → gaps) and the gap rows actually link to the right view/tab (e.g. "no Game runs" → Game data).
3. **Active filter chips + search** in the toolbar work and carry selected facets out of the left panel.
4. **Detail-on-open** (list replaced by detail with `← Back`) keeps context shallow; `RUN · id`, export path, coverage, preview grid and `CHARTS` are practical.
5. **Analysis export flow** (`Export for Analysis` → `analysis/<name>/vN/`) with versioned cards and per-plot accent dots is a good base; plots are derived from real records.
6. **Typed colour tokens** (`style.rs`: `ERROR_PURE_RED` #FF0000 errors only, `WARM_RED` #EF5B5B / `ORANGE` #FF8A3D normal accents, `YELLOW` + INK top-level only, purple titles, neutral buttons) are tested; contrast ≥4.5:1 where it matters.

## Top problems (ranked)

1. **Analysis is still a yellow wall of 38 identical bars + heading duplication** (`Data Analysis / Storage` appears as top tab, center H1 and left-card title `Data Storage for Analysis`).
2. **Title/navigation duplication**: top tab `Data Analysis/Storage` → center H1 `Data Analysis / Storage` → left `DATA LIBRARY`; `Sources` sits under `Collected` in the left panel although it is the primary view switcher. Three names for one job.
3. **Left panel overload**: `DATA LIBRARY` + 12 stat tiles (runs/records/game/simulation/won/lost/running/unassigned/untagged/datasets/sources/scenarios — several duplicate `Sources`/`Smart views` counts) + Sources + Smart views + Facets + Needed in 800 px → everything is small (9–11 px) and the useful filters (Facets) are below the fold at 1280×900.
4. **Facets do not scale**: every facet value becomes a pill; single-select is actually toggle-multi with no search/top-N/collapse; 22 tag pills in `data/demo` already wrap; hundreds of tags/hundreds of scenario paths would be unusable.
5. **No Simulation | Game type dimension**: Game vs Simulation only exists as two smart-view pills (`Game data`, `Simulation data`), while Game runs are not populated — so the left panel advertises empty pills and red/orange `Needed` rows ("no Game runs") on a Simulation-only store instead of a deliberate type switch with a graceful empty state.
6. **Run rows are dense one-liners**: checkbox + id + type + source + long scenario + seed + steps + entity count + outcome + tag badges wrapping to a second line; repeated monospace 11.5 px text with no hierarchy; scenario names are full paths in some stores (`/home/.../scenarios/...`).
7. **Nested card soup**: panel card → section underline → inner stat tiles / facet cards → pill buttons = up to 3 border levels; `Collected` and `Smart views` have section headers while `DATA LIBRARY` already frames them.
8. **Analysis `CONFIGS` is a boxed card floating inside the center column** instead of a real right panel like Scene Editor's `CONFIGS`; export/plot empty states are bare one-liners (`no analysis exports`, `select a plot`).
9. **Needed rows look like errors** (warm-red/orange bars, `!`) for what are normal data-coverage hints; warm red/orange are allowed accents, but the `!` + tinted badge still reads "error" next to real errors that should be the only pure-red items.

## User-idea verdicts

| Idea | Verdict | Concrete design |
|---|---|---|
| 1. `Data Analysis / Storage` redundant; Sources at top of Storage where title is | **Agree.** The top tab already names the mode; the H1 repeats it verbatim. | Delete the center H1. Put a horizontal **source tab row** at the top of the center view: `Runs 17 │ Datasets 7 │ Experiments 3 │ Scenarios 10` (active = yellow+INK or neutral+yellow underline per top-level-tab rule — here it is in-panel navigation, so use neutral raised + yellow indicator; keep yellow fill only for the real top bar). Keep the root path as a muted subtitle in the left footer or next to search, not as a heading. |
| 2. Smart views stay in left panel | **Agree**, with trimming. | Keep `Smart views` in the left panel, but drop `Game data` / `Simulation data` (replaced by the top-bar type switch; if kept, make them reflect the switch). Keep `Won`, `Lost`, `Needs review`, `Unassigned`, `In datasets`; add counts; selected = neutral surface + yellow left bar (already). |
| 3. Facets UI is not great | **Agree — redesign.** | Replace the pill wall with **collapsible facet rows**: header `SOURCE 5 ▾` + selected-count badge; collapsed by default except the first; inside: search box when >8 values, top 6 values sorted by count as **checkbox rows** (neutral rows, yellow check/left bar, count right-aligned, muted), `+N more` / `Show all`; single-open accordion; header shows active selections as small removable chips; zero-result facets hidden or greyed. `Tags` gets its own search-first expander (top 8 + "Search 22 tags…"). Selected facets continue to appear as chips in the toolbar. |
| 4. `Simulation \| Game` in the engine top bar near `Reset layout`; type changes view and info; Game empty handled | **Agree — best structural idea of the list.** | Top bar in Data mode becomes: `Scene Editor │ Data Analysis/Storage │ Simulation │ Game │ Storage │ Analysis │ Reset layout` (type switch grouped with mode tabs, or segmented right before Storage/Analysis). It filters runs by `run_type` for **all** sources/views/needs/counts. Per-type info: **Simulation**: steps, samples, scenario, seed, entity count, fixed_dt, field coverage, field ranges; smart views `Unassigned`, `Needs review`, `In datasets`; Needed: scenario coverage, splits, untagged. **Game**: outcomes (won/lost/running/win rate), objectives/goal metadata, game meta (policy/experiment/tags), outcome distribution; smart views `Won`, `Lost`; Needed: `no Game runs`, `no won/lost runs`, missing splits. Empty Game: neutral card in center "No Game runs yet — record Game runs from a scenario with `[objective]`: `headless record … --game`"; hide/replace outcome-gap alarms, don't show red rows for an unpopulated type. |
| 5. Yellow overload; distribute accents | **Agree.** Storage is fixed (0.41%); Analysis needs the same discipline. | See colour rules below. |
| 6. Section containers around each title — help or hurt? | **Mixed: hurt in Storage.** One outer surface is enough; four boxed sections + nested tiles add borders and shrink content. | Left panel: **no per-section cards** — flat column with one card per major group only (`Collected` stats becomes a compact 2×2/3×2 grid without its own header, then flat section headers `SMART VIEWS`, `FACETS`, `NEEDED` with the 1 px purple-soft underline). In Analysis: left = one card containing `EXPORTS` and `PLOTS` sections with internal 1 px separators, buttons inline in the section header (Refresh/Remove as small neutral buttons). Keep containers for *items* (export rows, facet groups, gap rows) only at one level. |

## Proposed layout

### Storage
- **TOP bar**: `Scene Editor │ Data Analysis/Storage │ Simulation │ Game │ Storage │ Analysis │ Reset layout`. Active mode/section tabs = yellow fill + INK; `Simulation/Game` and `Storage/Analysis` both top-level tabs (yellow when active). At most **2 yellow fills visible in Data mode** (one mode tab + one active sub-tab) — currently true.
- **LEFT (240–260 px, resizable)**: muted root path; `STATS` compact grid (4–6 type-aware tiles: Simulation → runs/records/datasets/untagged; Game → runs/won/lost/win %); `SMART VIEWS` rows (5 max, with counts); `FACETS` accordion rows (redesigned); `NEEDED` list (type-aware, neutral cards with 2 px accent bar, no `!` alarms for empty type); footer `Open data folder / Verify / Refresh` as small neutral buttons.
- **CENTER**: top **source tab row** `Runs 17 │ Datasets 7 │ Experiments 3 │ Scenarios 10` (replaces H1); second row: search + active-filter chips + `Clear` + primary contextual CTA (`+ New dataset` on Datasets only; one yellow CTA max, or neutral); status line inline muted (errors pure red on dark strip); list card with compact rows: primary line `id · name/outcome`, secondary muted chips `source · scenario-stem · steps · seed · tags (+N)`, checkbox on hover/selected; detail-on-open keeps `← Back` + one header only (`RUN · id`), removes the second `COLLECTED DATA · id`.
- **RIGHT**: none for Storage lists (full width for list/detail) — or a slim `SELECTION` panel only when runs are checked (batch actions/dataset creation). Do not duplicate detail in a right panel.

### Analysis
- **TOP bar**: same as Storage.
- **LEFT**: `EXPORTS` section (`Refresh` / `Remove` inline; neutral rows = `name vN` + muted badges kind/records/bytes; selected = neutral ACTIVE_FILL + yellow left bar/border); `PLOTS` section (6 fixed plot types, active = neutral + yellow bar + accent dot; subtitle muted).
- **CENTER**: plot header row `Entities over time` (TEXT strong) + muted meta (`export v2 · 26 records · 26 samples`); single canvas card; y-axis grid/units; legend with 2–4 series chips; hover readout. Empty states: centered neutral hint card with the exact `Export for Analysis` action and a one-line "what this does".
- **RIGHT (resizable, mirrors Scene Editor `CONFIGS`)**: `CONFIGS` with sections `EXPORT` (name/version/kind/runs/records/bytes), `PLOT` (title, axes, series), `SERIES` (colour legend); neutral labels/values, purple section headers; replaces the boxed card currently sitting inside the center column.

## Yellow / colour rules for Data UI

| Role | Token | Use in Data UI |
|---|---|---|
| Yellow `#FFC233` + INK fill | `YELLOW` | **Only** active top-level tab (mode, `Simulation\|Game`, `Storage\|Analysis`) and a single primary CTA per area (e.g. `+ New dataset`, `Export for Analysis`), and the toolbar selection count/highlight if emphasised. Never an in-row fill, never default pills/buttons. |
| Yellow indicator | `YELLOW` 1–2 px / dot | Selected in-panel rows, pills, source tabs, export/plot rows, checkbox ticks: neutral surface (`ACTIVE_FILL #3D362D`) + yellow left bar/border/dot. Max 1–2 yellow indicators per cluster. |
| Orange `#FF8A3D` | `ORANGE` — normal accent | Secondary data series (e.g. max-speed line, Source-breakdown bars), run-type/source badges, smart-view dots, "running" tile bars, facet active-count badge, chart legend chip 2. Not warning semantics. |
| Warm red `#EF5B5B` | `WARM_RED` — normal accent | Alternate data series (Outcome-distribution bars, series 3), `Lost` value/dot/tile bar, badging for critical gaps, hover highlight accents. Not error-exclusive. |
| Purple `#9270D0` / `#C7A8FA` | `PURPLE`, `PURPLE_SOFT` | Section/container titles + 1 px underline, series 4, links/inline metadata emphasis, smart-view `Game/Simulation/In datasets` dots. |
| Neutrals | `BG/PANEL/RAISED/BORDER/TEXT/MUTED/ACTIVE_FILL` | Everything else: buttons, rows, cards, inputs, badges, axis text, grid. |
| Deep red `#FF0000` | `ERROR_PURE_RED` on `ERROR_BG #100D0B` | **Errors/failures only**: status_error, verify failures, export/read errors. Never used for `Lost`, gaps, outcomes or chart bars. |

Colour distribution recommendation: **neutral ~85–90% / purple ~5% / one primary yellow fill per area / yellow indicators only on selection / orange + warm red as series or category accents**. Concretely: `Entities over time` = neutral-warm bars (`MUTED`/muted neutral fill, 2 px orange cap or last-sample yellow highlight) instead of 38 yellow bars; `Speed over time` = orange mean line + warm-red max line on neutral bars; `Outcome distribution` = Won yellow, Lost warm red, Running orange; `Source breakdown` = cycle orange / warm red / purple-soft / yellow by category; `Field ranges` = purple-soft bars; `Split counts` = orange bars; hover bar = yellow outline only. This removes the 11.3% yellow wash while keeping warm accents visible.

## Prioritized changes

| Pri | Change | Effort |
|---|---|---|
| P0 | Remove center `Data Analysis / Storage` H1; move `Sources` to a top `Runs │ Datasets │ Experiments │ Scenarios` tab row (counts, yellow indicator) at top of Storage; reserve yellow fill for top bar tabs. | S (2–3 h) |
| P0 | Add `Simulation │ Game` top-bar switch (runs filter) + type-specific stat grid/views/needed; graceful empty-Game card with record hint; drop Game/Simulation dupe smart views. | M (½–1 day) |
| P0 | Analysis chart palette: stop all-yellow bars; per-plot series colours (yellow/orange/warm-red/purple/neutral) per rules; legend chips. | S (2–4 h) |
| P0 | Facets redesign: collapsible rows, search, top-N + `+N more`, count-sorted checkbox rows, active chips; flat section headers instead of pill walls. | M (½ day) |
| P1 | De-duplicate left panel: collapse 12 stat tiles → type-aware 4–6 minimal grid; remove nested section cards (one card per group); move Refresh/Remove inline. | S (2–3 h) |
| P1 | Move Analysis `CONFIGS` to a real right panel (like Scene Editor), export/plot headers + empty states; single header in run detail (drop `COLLECTED DATA · id` duplication). | M (½ day) |
| P1 | Compact run rows: primary + muted metadata chips, scenario stem (not full path), checkbox on hover/selection, tag truncation `+N`; keep scroll position on Back. | S–M (3–5 h) |
| P2 | Needed/gap wording and states: neutral cards, type-aware gaps, no `!` for empty type, one-click action rows; pure red reserved for verify/export failures. | S (2 h) |
| P2 | Keyboard/responsive polish: `/` focus search, `Esc` back from detail, Ctrl-click multi-select, min widths at 1024 px, accent-tinted badges consistently (`style::tint_badge`) instead of mixed fills. | S–M |

## Screenshots reviewed (all in `.opencode/artifacts/`)

- `restyle-data-storage.png`, `restyle-data-analysis.png` — current post-restyle UI (pixel measurements above).
- `data-storage-final.png`, `data-analysis-final.png` — pre-restyle (8,499 / 142,468 yellow px) for before/after comparison.
- `data-detail.png` (run detail + charts, older styling), `check-data.png` (compact 800 px Data check, older styling), `restyle-scene.png` (Scene Editor reference for top bar / CONFIGS consistency).
- Caveat: no fresh screenshots captured for this report; Data-mode UI code is unchanged since the restyle captures above.
