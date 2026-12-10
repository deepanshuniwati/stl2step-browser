# Phase 5 — general recognition and kernel performance

Status: planned, not started.
Scope: **STL2STEP Browser** (the browser-only build; formerly Mesh Mix-S2C).
Baseline date: 2026-12-10, release profile, Chrome through the Playwright CLI.

Phase 0–4 and the size/speed optimization pass are complete. Phase 5 is about
the remaining recognition and kernel limits, not the UI, packaging or browser
plumbing.

## Why this phase exists

The browser build is feature-complete for the documented fast paths, but three
cases still decide whether it is practical for real work:

| Case | Baseline | Limit |
|---|---|---:|
| Full 382k-triangle scan | exceeds the 30-minute test timeout | recognition, not the judge, is the bottleneck |
| Wavy freeform | about 115 s total; about 100 s in recognition | 4 CAD faces, judge passes |
| Bracket fillet network | 55–63 s total; general recognition about 6.7 s vs a 3.2 s blend candidate | 44 faces, judge passes |

The other complex cases are already within a useful range:

| Case | Browser time | Faces |
|---|---:|---:|
| Plate / boss / bore tube | 2.2 s | 13 |
| Cam with rounded rim | 8.8–9.4 s | 4 |
| Bevel gear with bore | 13 s | 12 |
| Ruled tapered boss | 1.3 s | 11 |
| 1M-triangle dense box | 2.38 s | 6 |

The baseline test run is 91 Rust tests and the 17-test browser suite. Every
Phase 5 change must keep those passing and keep the judge and STEP read-back
results at least as good as the baseline.

## Success criteria

Phase 5 succeeds when:

1. A full 382k-triangle scan converts inside the 30-minute limit, with the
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
  hotspots.

Acceptance: repeatable baseline, no engine changes, top hotspots identified
with evidence. Report the baseline before starting M2.

### M2 — Scan conversion speed

Goal: make a full 382k-triangle scan complete inside the 30-minute limit; then
reduce it further if the profile shows a safe win.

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

- the 382k scan completes inside 30 minutes;
- judge `within2 >= 0.99` (or the existing scan-kind threshold) and `ok`;
- face count and volume are stable against the reference result;
- the full 17-test browser suite passes;
- no increase in peak browser memory that would break the 50 MB input limit.

Risks: scan meshes are noisy, so aggressive merging can lose real features.
Every candidate must be checked against the judge; a faceted fallback stays
available.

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

### M4 — Bracket blend-first

Goal: use the verified blend candidate before general recognition when a cheap
fillet-network signature matches, instead of paying for the general result
first.

- The existing blend candidate is about 3.2 s vs about 6.7 s for the general
  result. The gate must be cheap enough that non-bracket meshes do not pay for
  it.
- Run the blend candidate first only when the signature matches; fall back to
  the current order on any failure.
- Keep the 44-face result, volume 23,454.52 mm³, judge and STEP read-back.

Acceptance: bracket time measurably lower, 44 faces, same volume and judge,
full suite passes. Gate cases (non-bracket fillet meshes) must not regress.

### M5 — SIMD, lazy loading and transfer size

Goal: improve numeric paths and the first-load experience only where measured.

- Test `+simd128` on the numeric kernels in Chrome and Firefox; compare
  conversion time, Wasm size and browser support. Keep a non-SIMD fallback if
  support is not universal.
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

Do not start M2/M3 engine changes before M1 is reviewed. Do not merge a
performance change on timing alone; the judge, STEP read-back and face/volume
checks decide.

## Verification protocol

For every milestone:

- run `cargo fmt --check` and the release Rust tests;
- run `python web/tests/prepare_fixtures.py` and the full 17-test browser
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
  result was expected; the report must say which path ran.

## Open questions for the owner

1. Is the 382k scan a required supported case, or can it stay a documented
   best-effort case? This decides how much M2 work is justified.
2. Is the wavy target 60 s acceptable, or is 30 s required?
3. Which design-intent feature matters most to real users: threads, screw
   holes or gears?
4. Should SIMD be a hard requirement for supported browsers, or an optional
   faster path?

The answers change the priority order, not the verification rules.
