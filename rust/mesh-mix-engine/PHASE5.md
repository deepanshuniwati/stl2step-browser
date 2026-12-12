# Phase 5 — general recognition and kernel performance

Status: in progress — baseline measured, research complete, first blend-first
gate shipped.
Scope: **STL2STEP Browser** (the browser-only build; formerly Mesh Mix-S2C).
Baseline date: 2026-12-10, release profile, Chrome through the Playwright CLI.

Phase 0–4 and the size/speed optimization pass are complete. Phase 5 is about
the remaining recognition and kernel limits, not the UI, packaging or browser
plumbing.

## Progress (2026-12-10)

- Added [`web/tests/browser-bench.js`](../../web/tests/browser-bench.js) and
  measured the first baseline in [`PHASE5_BASELINE.md`](PHASE5_BASELINE.md).
- Surveyed comparable mesh-to-STEP projects and performance ideas in
  [`PHASE5_RESEARCH.md`](PHASE5_RESEARCH.md).
- Shipped the first M4 gate: `shapes/blend.rs::first_gate` runs the verified
  blend candidate before general recognition for a measured bracket-like
  mesh. Bracket: **55.4 s → 14.4–14.8 s**, 44 faces, judge passing.
- Shipped the dense-mesh fallback: a closed genus ≥2 mesh at 500,000+
  triangles is decimated to 12,000 triangles, built as a faceted solid, and
  judged against the original. A 1.05M-triangle bracket converts to an
  11,689-face STEP in about 75 s in the browser with a passing judge.
- Current tests: **97 Rust tests**, **19/19 browser**, **9/9 complex CAD**.
- Still missing: the owner's full 382k-triangle scan and internal
  `ogeom-recon` stage counters.

## Why this phase exists

The browser build is feature-complete for the documented fast paths, but three
cases still decide whether it is practical for real work:

| Case | Baseline | Limit |
|---|---|---:|
| Full 382k-triangle scan | exceeds the 30-minute test timeout | recognition, not the judge, is the bottleneck |
| Wavy freeform | about 115 s total; about 100 s in recognition | 4 CAD faces, judge passes |
| Bracket fillet network | 55.4 s before the gate (40.4 s general + 12.8 s blend); **14.4–14.8 s after the first blend-first gate** | 44 faces, judge passes |

The other complex cases are already within a useful range:

| Case | Browser time | Faces |
|---|---:|---:|
| Plate / boss / bore tube | 2.2 s | 13 |
| Cam with rounded rim | 8.8–9.4 s | 4 |
| Bevel gear with bore | 13 s | 12 |
| Ruled tapered boss | 1.3 s | 11 |
| 1M-triangle dense box | 2.38 s | 6 |

The current test run is 97 Rust tests and the 19-test browser suite. Every
Phase 5 change must keep those passing and keep the judge and STEP read-back
results at least as good as the baseline.

## Success criteria

Phase 5 succeeds when:

1. A full 382k-triangle scan converts inside the normal browser deadline, with the
   judge passing and the STEP readable.
2. Wavy freeform is at least twice as fast as the baseline (target under 60 s;
   stretch target under 30 s) while keeping 4 CAD faces and the current judge
   quality.
3. The bracket takes measurably less time with the blend-first path, while
   keeping 44 faces and the same volume and judge quality.
4. No previously passing case regresses in face count, volume, validity,
   judge score or STEP read-back.
5. The full browser suite and Rust suite pass after every milestone.

These are targets, not promises. M1 must confirm where the time actually goes
before any target is treated as committed.

## Workstreams

### M1 — Benchmark and profile baseline

Goal: make recognition cost visible and repeatable before changing the engine.

- Add a small, documented benchmark harness that runs the scan, wavy, bracket,
  dense box, tube and cam cases through the browser worker and records:
  `read_ms`, `repair_ms`, `recognize_ms`, `faces_ms`, `judge_ms`,
  `readback_ms`, `total_ms`, `elapsed`, face count, volume and judge result.
- Add the missing stage detail inside `ogeom-recon`: region finding, surface
  fitting, merging, loop/trim work and sweep handling.
- Run each case at least three times and record p50/p95. Keep the fixtures and
  commands in `web/tests/` so another session can repeat them.
- Sanity-check the measurements against an independent method where possible
  (exact or brute-force face/volume checks, saved STEP read back, another
  library for a small case).
- Deliver `PHASE5_BASELINE.md` with the table and the two or three dominant
  hotspots. The first version is in [`PHASE5_BASELINE.md`](PHASE5_BASELINE.md).

Acceptance: repeatable baseline, no engine changes, top hotspots identified
with evidence. Report the baseline before starting M2. The browser baseline is
done; the native `regions_find`/`regions_build` split and the 382k scan
counters remain.

### M2 — Scan conversion speed

Goal: make the full 382k-triangle scan complete inside the normal browser
conversion deadline (about 7m 44s for that binary STL). The earlier 30-minute
timeout remains a historical benchmark.

For an owned local scan, place it at `output/playwright/scan-382k.stl`, open
`http://127.0.0.1:8765/web/?scan` in Playwright CLI, and run
`web/tests/browser-bench.js` in that session. The harness uses the app's worker
deadline and reports elapsed time, fidelity, stage timings and Wasm linear
memory capacity for a completed run. To use a different fixture in that output
directory, pass its filename as the `scan` query value.

Likely areas, to be confirmed by M1:

- region growing / candidate merging on a very dense triangle set;
- repeated fitting of the same surface patches;
- spatial queries that scan all regions instead of a local neighbourhood;
- repair/judge work that runs before the recognizer has reduced the mesh.

Experiments, in order:

1. Spatial hashing or a bounding-volume index for region adjacency.
2. Early rejection of coplanar or near-coplanar candidates before fitting.
3. Cache normals/plane fits per region and reuse them during merging.
4. Batch or defer repair until after the fast recognition path has failed.

Acceptance:

- the 382k scan completes within the normal browser deadline;
- judge `within2 >= 0.99` (or the existing scan-kind threshold) and `ok`;
- face count and volume are stable against the reference result;
- the full 18-test browser suite passes;
- no increase in peak browser memory that would break the 60 MB input limit.

Risks: scan meshes are noisy, so aggressive merging can lose real features.
Every candidate must be checked against the judge; a faceted fallback stays
available.

The first 500k+ closed-mesh route used a fixed triangle target. The current
route uses an error budget and checks topology after simplification. The
382k reference scan falls below that cutoff and still needs a browser run.

### M3 — Wavy freeform recognition

Goal: cut the wavy conversion from about 115 s to under 60 s (stretch: under
30 s) without losing the 4-face result.

Known facts:

- most of the time is inside `ogeom-recon`;
- `sweeps = false` is much faster but produces 12,288 faceted faces, which is
  not an acceptable result for this case.

Candidate work:

1. Profile the freeform fitting and region-finding stages separately.
2. Try a dedicated freeform-prism fast path with a cheap gate, keeping the
   existing general path as fallback.
3. Reduce repeated fitting or region splitting inside `ogeom-recon` if the
   profile shows it dominates.
4. Only then consider a kernel-side change; do not switch off sweeps.

Acceptance:

- wavy completes under 60 s, with 4 CAD faces, judge `ok`, `within2 >= 0.99`
  and the STEP read-back passing;
- the result keeps the same volume/face structure as the baseline or better;
- full suite passes.

Risks: freeform fitting is the least predictable part of the kernel. If the
fast path cannot hold the 4-face result, keep the general path and report the
measured ceiling rather than shipping a degraded result.

### M4 — Bracket blend-first (first gate shipped)

Goal: use the verified blend candidate before general recognition when a cheap
fillet-network signature matches, instead of paying for the general result
first.

- The baseline bracket was 55.4 s: 40.4 s general recognition followed by
  12.8 s for the blend candidate. The general result has 487 faces; the blend
  candidate has the correct 44.
- The first gate is in `shapes/blend.rs::first_gate`: 8k–20k triangles, a
  closed mesh, and a bounding-box fill below 0.45. On the tracked fixtures it
  selects the bracket and rejects the tube, cam, bevel, plate, mixed, wavy and
  scan cases.
- `lib.rs` now runs the blend candidate first when the gate matches, judges it
  with the same rules and accepts it only at or below 100 faces. Any failure
  falls through to the ordinary path.
- Measured: **14.4–14.8 s**, `recognize_ms = 0`, `method = blend`, 44 faces,
  volume 23,454.52 mm³, judge and STEP read-back pass.

Acceptance met for the first gate. Next: replace the triangle/fill proxy with
a dihedral/small-strip signature, and verify against non-bracket fillet
meshes. The gate must not make other models pay for a failed blend attempt.

### M5 — SIMD, lazy loading and transfer size

Goal: improve numeric paths and the first-load experience only where measured.

- SIMD128 shipped (2026-12-11): `web/build_rust.py` adds
  `-C target-feature=+simd128` to every Wasm build and `wasm-opt --enable-simd`.
  Back-to-back in Chrome: cam −12.4%, bevel −14.1%, bracket −8.3%, wavy −10.6%;
  engine Wasm 10,088,944 → 9,736,720 B raw, gzip 3,763,466 → 3,647,815 B.
  The STL-units change adds 1,483 raw / 476 gzip bytes. Same faces/methods;
  full suite 18/18. Relaxed-SIMD is not enabled yet: it
  narrows browser support, so it needs a measured win plus a non-relaxed
  fallback bundle before shipping.
- Measure whether splitting general recognition into a lazily loaded module
  improves first load or initial conversion. Do not split if the extra request
  makes normal conversions slower.
- Re-measure the engine Wasm raw/gzip sizes and update `README.md`,
  `web/README.md` and `PERF.md` if they change.

Acceptance: a measured win on the target metric, no conversion regression,
and the lazy path tested with the full browser suite and a cold cache.

### M6 — Design intent coverage

Goal: extend recognition to the features the original engine handles but the
browser fast paths do not yet cover.

Start with the highest-value, best-understood features:

1. threads and threaded bosses;
2. screw holes and counterbores;
3. gears and gear-like tooth patterns;
4. other repeated features with a cheap signature.

Each detector needs a cheap gate, exact analytic surfaces where possible, a
general-path fallback, judge/read-back verification and a regression case.

Acceptance per feature: correct face structure, volume and judge, STEP
read-back, full suite. Do not merge a detector that only works on one fixture.

## Order and checkpoints

1. M1 baseline and profile — report; owner reviews the hotspots.
2. M2 scan conversion — report; owner reviews the result and any quality
   trade-offs.
3. M3 wavy freeform — report; owner reviews the face-count/quality result.
4. M4 bracket blend-first — report.
5. M5 SIMD/lazy loading — report only if the measurements justify it.
6. M6 design intent — one feature at a time, with a checkpoint after each.

The first measurements and the GitHub survey revised the order:

1. Finish M1: add internal counters and measure the real 382k scan.
2. Refine the M4 gate with a dihedral/small-strip signature.
3. Prototype the ogeom browser thread pool behind a flag, with a single-thread
   fallback and COOP/COEP handling.
4. Implement the freeform revolution fast path for wavy.
5. Fix scan merge/split scaling and add face-count control.
6. Then M5 SIMD/lazy loading and M6 design intent.

Do not start M2/M3 engine changes before M1 is reviewed. Do not merge a
performance change on timing alone; the judge, STEP read-back and face/volume
checks decide.

## Verification protocol

For every milestone:

- run `cargo fmt --check` and the release Rust tests;
- run `python web/tests/prepare_fixtures.py` and the full 18-test browser
  suite, not just the changed case;
- record face count, volume, validity, judge (`ok`, `within2`, certainty) and
  time;
- save and read back the STEP file for the changed cases;
- compare against the previous build on the whole suite;
- include the owner's problem files when they are available, but do not add
  owner models to the repository;
- update `PERF.md` and the README timing/size tables when a measurement
  changes;
- report at each checkpoint and stop for owner decisions on quality or scope.

## Non-goals

- no native Python/OCP engine, desktop app or server-side conversion;
- no one-size-fits-all tolerance rule; clean CAD, coarse exports, scans and
  organic meshes keep their own rules;
- no speed win that weakens the judge, the STEP read-back or the documented
  face structure;
- no broad crate or repository rename as part of Phase 5;
- no hidden fallback that silently returns a faceted result when an analytic
  result was expected; the report must say which path ran. The dense-mesh
  fallback reports `method: "faceted"`, `simplified: true`, the reduced
  triangle count and the measured decimation error.

## Open questions for the owner

1. Is the 382k scan a required supported case, or can it stay a documented
   best-effort case? This decides how much M2 work is justified.
2. Is the wavy target 60 s acceptable, or is 30 s required?
3. Which design-intent feature matters most to real users: threads, screw
   holes or gears?
4. Should SIMD be a hard requirement for supported browsers, or an optional
   faster path?

The answers change the priority order, not the verification rules.
