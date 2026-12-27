# engine-core benchmarks

Measured baseline for the headless simulation core (`crates/engine-core`) and headless data pipeline. Real numbers from one machine/run; never estimated. Run: `cargo run --release -p engine-core --example bench` (`crates/engine-core/examples/bench.rs`: `std::time::Instant`, warm-up, `RUNS = 7`, median/mean/min..max, fixed seed 42 and iteration counts; `physics_determinism` rebuilds and steps 120 steps checking hashes).

## Latest measurement — 2026-12-24

Machine: AMD Ryzen 5 2600X (12 threads, shared desktop, 78% CPU scaling — treat <5% as noise); kernel 7.3.6-arch1-1; rustc 1.100.1, release `opt-level = 3`. Code state: after physics iteration 3 + data I/O optimizations; predates 10-shape rendering/floor grid, box/cube AABBs, snapshot/restore, visual rotation, UI panel cleanup (sphere-load and data I/O numbers still apply; `physics_demo` redesigned to 21 entities + new `physics_collisions`/`game_demo`). Sources: `/tmp/opencode/bench-now.log`, `perf-now.json`, `demo-dbg-perf.log`, `opt-before.json` / `opt-after.json`.

### Core bench (release)

Particle/bounce load (median, `[min..max]`):

| metric | 100 | 1,000 | 10,000 |
|---|---:|---:|---:|
| step | 647.1 ns (642.9..678.3) | 5,539.6 ns (5,518.3..5,566.1) | 54,171.1 ns (53,900.1..59,187.5) |
| snapshot | 547.4 ns (544.9..556.1) | 4,096.1 ns (4,068.9..5,233.7) | 40,079.4 ns (39,972.6..42,195.9) |
| state_hash | 3,791.4 ns (3,774.2..4,206.2) | 36,411.7 ns (36,253.2..36,608.8) | 364,019.2 ns (360,699.0..394,488.0) |

Throughput: 154.5 / 180.5 / 184.6 M entities/s; 10k particle step ~54 µs (~0.33% of a 60 Hz frame).

Physics load (`behavior = "physics"`, collision pass included):

| count | median | mean | min..max | ns/entity | entities/s |
|---:|---:|---:|---:|---:|---:|
| 100 | 22,022.6 ns | 22,093.3 ns | 21,452.2..22,810.1 ns | 220.23 | 4,540,796 |
| 1,000 | 699,329.5 ns | 704,385.9 ns | 687,081.1..736,859.0 ns | 699.33 | 1,429,941 |
| 5,000 | 5,051,778.6 ns | 5,214,002.9 ns | 4,665,100.7..6,400,160.7 ns | 1,010.36 | 989,750 |

`physics_determinism` (120 steps, initial -> final, match=true): 100 `e9dd89a037272f0a`->`a18b067278a9617c`; 1,000 `58f097446bd18c80`->`180b70137631583a`; 5,000 `88231f3176cf662a`->`82da40b52d516af6`.

### Headless end-to-end medians (release)

| command | median | min..max | notes |
|---|---:|---:|---|
| check demo | 1.13 ms | 0.96..2.11 ms | |
| run demo (120) | 1.47 ms | 1.32..2.17 ms | |
| run physics.toml (120) | 23.14 ms | 19.51..28.84 ms | |
| run physics_demo.toml (120) | 21.32 ms | 13.40..22.98 ms | older 40-entity scene |
| record demo (120) | 30.60 ms | 23.08..32.88 ms | `data.jsonl` 4,531,275 bytes (~4.53 MB) |
| record physics_demo (120) | 20.33 ms | 17.48..26.52 ms | |
| stats (run) | 32.07 ms | 29.50..44.07 ms | |
| dataset create | 8.50 ms | | |
| dataset export JSONL | 45.02 ms | 44.02..51.66 ms | 6,698,519 bytes (~6.70 MB) |
| sweep (4 variants) | 89.71 ms | 81.04..94.93 ms | |

Scaling (balls, 60 steps): 500/2,000/5,000 = 16.58/69.46/139.40 ms = **0.28/1.16/2.32 ms per step** (super-linear from collision pair pass).

Debug vs release: run demo 3.7× (5.51 vs 1.47 ms), run physics 8.2× (190.64 vs 23.14), run physics_demo 6.3× (134.61 vs 21.32), record demo 5.1× (154.90 vs 30.60), stats 4.6× (148.91 vs 32.07). `scripts/build.sh` builds release by default; `./run.sh` launches the built release binary (`ENGINE_DEBUG=1` selects debug; never compiles).

I/O before -> after optimizations: record demo 32.35 -> 30.72 ms (**−5%**); dataset create 45.95 -> 8.76 ms (**−81.5%**); JSONL export ~79.9 -> 45.02 ms (**−43.7%**).

GUI idle perf (debug app, `--perf`, older 40-entity physics_demo, 120-frame window): **60.2 fps avg**, frame ms avg **16.60** (min 16.45, max 16.80, p95 16.72), idle `sim ms 0.00`, 40 entities (9 explicit); first window 59.2 fps avg, 18.40 ms p95 16.89 (cold). Release app is faster still. `--perf` logs `perf: frames=...` to stderr every ~2 s (default silent); `Performance` tab shows rolling stats + sparklines.

### Bottlenecks and recommendations

- **Physics collision pair pass** dominates physics stepping, super-linear at 5k bodies (5.05 ms/step); broad-phase grid/pair work is the main dense-scene target. Collision-free bounce loads are ~54 µs for 10k.
- **JSON (de)serialization** dominates data commands (record ~4.5 MB 30.6 ms, export ~6.7 MB 45.0 ms, stats reads records 32.1 ms); I/O optimizations gave big wins.
- **Use release builds** for real runs and the windowed app (debug 3.7–8.2× slower).
- Re-run the core bench after any hot-path change; keep harness fixed (seed, iteration counts); treat <5% differences on this shared machine as noise.

## Historical runs (superseded)

- 2026-12-24 earlier clean run: particle step 1,219.7/7,958.3/75,326.0 ns; physics_step 91.55 µs/2.126 ms/15.404 ms (5k); headless run physics 53.3 ms, physics_demo 39.1 ms, record demo 23.8 ms, export 81.5 ms. Superseded by latest (particle ~2× faster, physics 5k ~3× faster).
- 2026-12-23 bounce-only baseline: step 0.43 µs at 100 / 33.7 µs at 10k (pre-physics/pre-substeps; not comparable).
