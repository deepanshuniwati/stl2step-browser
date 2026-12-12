# Phase 4 verification harness

> **Historical record.** The native parity harness (`parity_cad.py`, the
> `.venv`/desktop toolchain and its cached STEPs) was removed when this
> repository became browser-only. The numbers below are the Phase 4
> measurements; current browser tests are in `web/tests/` and
> `web/README.md`.

This is the test/report side of Phase 4. It does not change the conversion,
the detectors or any library API. Its job is to make the native/Rust gap
visible on the complex CAD suite and to fail when a change makes a part
worse.

The harness is `web/tests/parity_cad.py`; the browser acceptance test is
`web/tests/browser-cad-complex.js`. Generated STEP and JSON files live under
`output/playwright` (ignored) and the native STEP cache lives under
`tests/out` (also ignored).

## What it measures

For every `tests/models/cad_*.stl`:

- native faces, surface types, OCP validity and volume, read from the native
  STEP in `tests/out/<name>.cad.step`;
- Rust faces, surface types, OCP validity and volume, read from the STEP that
  `mm-convert` wrote;
- the Rust judge from the conversion report (`fit_ok`, `ok`, `within2`,
  `p99`, `max`, `face_poor`);
- the native judge on the *Rust* STEP (`web/tests/native_judge.py` with
  `DESIGN_VERDICT_FACE=1`, so its per-face rule is comparable);
- wall-clock time for the native conversion (when it actually runs) and for
  the Rust conversion.

The native STEP is reused when it is newer than the STL. A rerun therefore
only pays the native cost for changed models and for the models that have no
cache. `--force-native` ignores the cache; `--only-cached` never converts
natively.

`p99` in both reports is in millimetres; `fit_ok`/`ok` divide it by the
model's tolerance internally. The table prints the raw millimetre value.

## Gate

The harness exits non-zero when any of these is true:

- the Rust STEP has no solid or fails `BRepCheck_Analyzer`;
- the Rust judge says `fit_ok` is false, `ok` is false, or `face_poor` is
  true;
- the native judge on the Rust STEP says `ok` false or `face_poor` true (an
  error or timeout in the native judge is also a failure). Multi-solid STEPs
  are reported as `MULTI` and skipped unless `--native-judge-multibody` is
  given, because the reference judge reads the first mesh body only;
- Rust faces exceed native faces times `--max-face-factor` (default 4);
- the OCP volume differs from the native volume by more than
  `--max-volume-delta` (default 1%).

A native conversion timeout is reported as a known limit and does not fail
the gate by itself; `--fail-on-native-timeout` makes it fail. A Rust timeout
always fails. When the native STEP is missing, the volume reference is the
STL's own signed volume.

`--no-gate` still reports every problem but exits 0. The default JSON path is
`output/playwright/phase4-baseline.json`.

## Commands

Build the release binaries and run the Rust tests (from the worktree root):

```powershell
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
cargo build --release --bins --manifest-path rust/mesh-mix-engine/Cargo.toml
cargo test --release --manifest-path rust/mesh-mix-engine/Cargo.toml
```

Generate the CAD models if `tests/models` is empty (needs OCP):

```powershell
python tests/make_models.py cad
```

Run the parity harness. On this machine the native runtime is
`web/runtime/native`; elsewhere use the project `.venv`:

```powershell
.\web\runtime\native\Scripts\python.exe web/tests/parity_cad.py `
    --native-timeout 300
```

`--bevel-timeout` (default 180 s) bounds `cad_bevel_gear` separately; it is
run last so a known timeout does not delay the rest.

Useful variants:

```powershell
# Fast rerun on cached native STEPs only, one or two models:
.\web\runtime\native\Scripts\python.exe web/tests/parity_cad.py `
    --only-cached --no-native-judge --models cad_gear,cad_plate_holes

# Force fresh native conversions and a tighter gate:
.\web\runtime\native\Scripts\python.exe web/tests/parity_cad.py `
    --force-native --max-face-factor 1.5 --max-volume-delta 0.005

# The make_models "sweeps" set (cam and tube fillets), or every CAD/sweep STL:
.\web\runtime\native\Scripts\python.exe web/tests/parity_cad.py --suite sweeps
.\web\runtime\native\Scripts\python.exe web/tests/parity_cad.py --suite all
```

Check an arbitrary STEP with the same OCP reader (handy for browser
downloads):

```powershell
.\web\runtime\native\Scripts\python.exe web/tests/parity_cad.py --check-step `
    output/playwright/browser-cad-cad_gear.step
```

Compile-check the Python harness:

```powershell
python -m py_compile web/tests/parity_cad.py
```

## Browser acceptance test

Build the WASM engine, serve the page, and run the test in a browser:

```powershell
python web/build_rust.py
# web/serve.py at this commit omits gpu-preview.js and gpu-engine from its
# allowlist, so the page's module graph fails before the convert button is
# enabled.  A plain static server is enough for the browser-engine test:
.\web\runtime\native\Scripts\python.exe -m http.server 8765 --bind 127.0.0.1
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli `
    -s=phase4-cad open http://127.0.0.1:8765/web/ --browser=chrome
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli `
    -s=phase4-cad run-code --filename web/tests/browser-cad-complex.js --raw
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli `
    -s=phase4-cad close
```

The script takes its origin from the page the CLI opened, so when port 8765
is already in use start the server on 8767 and open
`http://127.0.0.1:8767/web/` instead; the fallback is 8765. With a static
server `/api/engine` is 404, the Desktop option stays hidden, and the app
uses the Rust/WASM engine by default.

The test converts `cad_gear`, `cad_plate_holes`, `cad_mixed_boolean` and
`cad_cross_holes_chamfer`. Each case must take the CAD path (not exact
facets), pass the Rust judge (`fit_ok` and `ok`), be one closed solid, stay at
or below the native face count, and download a STEP to
`output/playwright/browser-cad-<name>.step`. The test writes
`output/playwright/phase4-browser-cases.json` with `fast_path`, `method`,
face counts, judge fields and timings.

The tapered boss is attempted optionally. Until the loft fast path lands it
is recorded as `skipped` with its face count instead of failing the test.
Once the loft path produces the native-sized solid, the optional case becomes
a required one (set `optionalMaxFaces` low, or remove the optional flag).

Check the downloaded files independently with OCP:

```powershell
.\web\runtime\native\Scripts\python.exe web/tests/native_judge.py `
    tests/models/cad_gear.stl output/playwright/browser-cad-cad_gear.step
```

## Baseline

Measured in the `phase4-verify` worktree on 2026-12-08 with the release
`mm-convert`, native STEPs cached in `tests/out` (fresh relative to their
STLs), `--native-timeout 300` (default 600 s Rust timeout, 180 s for the
bevel gear). This is the current pre-loft baseline, so the gate fails on the
known face-count blowups. The saved run is
`output/playwright/phase4-baseline.json`; `Rust judge` and `Native judge`
print `within2/p99`, with p99 in millimetres.

| Model | Nat faces | Rust faces | x | Nat volume | Rust volume | dV | OCP | Rust judge | Native judge | Rust s | Native s |
|---|---:|---:|---:|---:|---:|---:|---|---|---|---:|---:|
| cad_bracket_fillets | 44 | 487 | 11.1 | 23,455.6 | 23,454.6 | 0.00% | ok | ok 1.000/0.006 | ok 1.000/0.006 | 39.4 | - |
| cad_cam_fillet | 82 | 3779 | 46.1 | 7,568.0 | 7,565.1 | 0.04% | ok | ok 1.000/0.008 | ok 1.000/0.008 | 25.8 | - |
| cad_cone | 3 | 3 | 1.0 | 16,493.7 | 16,493.4 | 0.00% | ok | ok 1.000/0.011 | ok 1.000/0.012 | 0.2 | 9.7 |
| cad_cross_holes_chamfer | 29 | 29 | 1.0 | 21,715.1 | 21,715.1 | 0.00% | ok | ok 1.000/0.002 | ok 1.000/0.002 | 0.7 | 16.8 |
| cad_cube | 6 | 6 | 1.0 | 24,000.0 | 24,000.0 | 0.00% | ok | ok 1.000/0.000 | ok 1.000/0.000 | 0.2 | - |
| cad_cylinder | 3 | 3 | 1.0 | 28,274.3 | 28,274.3 | 0.00% | ok | ok 1.000/0.001 | ok 1.000/0.001 | 0.7 | 6.5 |
| cad_enclosure_shell | 52 | 57 | 1.1 | 16,410.2 | 15,963.1 | 2.72% | ok | FAIL 1.000/0.011 | FAIL 0.915/0.051 | 3.7 | - |
| cad_gear | 75 | 75 | 1.0 | 23,467.9 | 23,467.9 | 0.00% | ok | ok 1.000/0.002 | ok 1.000/0.002 | 0.5 | - |
| cad_hollow_sphere | 2 | 2 | 1.0 | 19,373.2 | 19,373.2 | 0.00% | ok | ok 0.995/0.058 | ok 1.000/0.032 | 1.7 | 19.5 |
| cad_mixed_boolean | 10 | 10 | 1.0 | 34,051.5 | 34,051.5 | 0.00% | ok | ok 1.000/0.020 | ok 1.000/0.020 | 0.5 | 16.8 |
| cad_plate_holes | 13 | 13 | 1.0 | 28,608.1 | 28,608.1 | 0.00% | ok | ok 1.000/0.008 | ok 1.000/0.008 | 0.1 | 10.2 |
| cad_plate_holes_coarse | 13 | 13 | 1.0 | 28,614.8 | 28,608.1 | 0.02% | ok | ok 1.000/0.061 | ok 1.000/0.058 | 0.1 | 9.7 |
| cad_sphere | 1 | 1 | 1.0 | 33,510.3 | 33,510.3 | 0.00% | ok | ok 1.000/0.037 | ok 1.000/0.034 | 0.5 | 14.9 |
| cad_tapered_boss | 11 | 2656 | 241.5 | 4,289.6 | 4,287.9 | 0.04% | ok | ok 1.000/0.000 | ok 1.000/0.000 | 0.9 | - |
| cad_torus | 1 | 1 | 1.0 | 17,765.3 | 17,765.3 | 0.00% | ok | ok 1.000/0.030 | ok 1.000/0.030 | 1.2 | 15.6 |
| cad_tube_fillet | 16 | 941 | 58.8 | 9,727.7 | 9,728.1 | 0.00% | ok | ok 1.000/0.005 | ok 1.000/0.005 | 84.3 | - |
| cad_two_bodies | 9 | 9 | 1.0 | 1,785.4 | 1,785.4 | 0.00% | ok | ok 1.000/0.001 | MULTI | 0.9 | 7.2 |
| cad_bevel_gear | - | - | - | - | - | - | - | TIMEOUT | SKIPPED | 180.3 | 301.7 |

Surface types, in the order plane/cylinder/cone/sphere/torus/B-spline/other:

| Model | Native P/C/Co/S/T/B/O | Rust P/C/Co/S/T/B/O |
|---|---|---|
| cad_bracket_fillets | 8/20/0/10/4/2/0 | 434/15/0/10/4/24/0 |
| cad_cam_fillet | 2/6/0/0/0/74/0 | 3582/17/1/0/11/168/0 |
| cad_cone | 2/0/1/0/0/0/0 | 2/0/1/0/0/0/0 |
| cad_cross_holes_chamfer | 26/3/0/0/0/0/0 | 26/3/0/0/0/0/0 |
| cad_cube | 6/0/0/0/0/0/0 | 6/0/0/0/0/0/0 |
| cad_cylinder | 2/1/0/0/0/0/0 | 2/1/0/0/0/0/0 |
| cad_enclosure_shell | 12/24/0/16/0/0/0 | 17/24/0/16/0/0/0 |
| cad_gear | 74/1/0/0/0/0/0 | 74/1/0/0/0/0/0 |
| cad_hollow_sphere | 0/0/0/2/0/0/0 | 0/0/0/2/0/0/0 |
| cad_mixed_boolean | 6/2/1/1/0/0/0 | 6/2/1/1/0/0/0 |
| cad_plate_holes | 7/6/0/0/0/0/0 | 7/6/0/0/0/0/0 |
| cad_plate_holes_coarse | 7/6/0/0/0/0/0 | 7/6/0/0/0/0/0 |
| cad_sphere | 0/0/0/1/0/0/0 | 0/0/0/1/0/0/0 |
| cad_tapered_boss | 2/0/0/0/0/9/0 | 2656/0/0/0/0/0/0 |
| cad_torus | 0/0/0/0/1/0/0 | 0/0/0/0/1/0/0 |
| cad_tube_fillet | 8/3/0/0/0/5/0 | 851/3/0/0/35/52/0 |
| cad_two_bodies | 8/1/0/0/0/0/0 | 8/1/0/0/0/0/0 |
| cad_bevel_gear | - | - |

The run exits 1 with these gate failures:

```
cad_bracket_fillets: face-count
cad_cam_fillet: face-count
cad_enclosure_shell: rust-fit, rust-judge, native-judge, volume
cad_tapered_boss: face-count
cad_tube_fillet: face-count
cad_bevel_gear: rust-timeout
```

After the Phase 4 fast paths landed, every row passes. The bracket is 44
faces, the tapered boss 11, the tube 13, the bevel gear 12 with no native
face count (native times out), and the cam **4** faces. The cam was fixed by
the generic detector in `src/shapes/cam.rs`: 4 faces (2 plane, 2 B-spline),
7,559.52 mm³ against native 7,568.0 (−0.11%), both judges and OCP valid,
4.9 s native / 8.8 s browser against the 289 s native baseline. OpenCASCADE's fixed-order volume
rule reads 7,330.35 mm³ on the periodic caps; the adaptive rule used by the
native pipeline reads 7,559.44 mm³.

`cad_two_bodies` is `pass` with the note that the native reference judge
reads only the first body (`MULTI`).

The `Native s` column is filled only when the cache's original time is
recorded in `tests/out/suite.json` (the cache and that file came from an
earlier `run_suite.py` run); a cached STEP does not otherwise preserve it.
The uncached first pass in this worktree measured cube 8.3 s and bevel
301.7 s (timeout). Rust times were taken while other worktree builds were
running; bracket/tube are noticeably slower than the idle PHASE 4 numbers,
so use these as a sanity bound, not a benchmark.

### Browser acceptance baseline

Served by a static `http.server` on 8767 from this worktree (see the server
limitation below), Chrome, Rust/WASM engine:

| Model | fast_path | method | faces | volume | fit_ok | OCP | saved STEP | wall |
|---|---|---|---|---:|---:|---|---|---|---:|
| cad_gear | null | cad | 75 | 23,467.9 | true | one valid solid | browser-cad-cad_gear.step | 2.3 s |
| cad_plate_holes | null | cad | 13 | 28,608.1 | true | one valid solid | browser-cad-cad_plate_holes.step | 1.1 s |
| cad_mixed_boolean | null | cad | 10 | 34,051.5 | true | one valid solid | browser-cad-cad_mixed_boolean.step | 2.2 s |
| cad_cross_holes_chamfer | null | cad | 29 | 21,715.1 | true | one valid solid | browser-cad-cad_cross_holes_chamfer.step | 2.5 s |
| cad_tapered_boss (optional) | null | cad | 2656 | 4,287.9 | true | one valid solid | browser-cad-cad_tapered_boss.step | 16.2 s |

The four required files read back as one valid solid each with exactly the
native face count and volume. The tapered boss is saved and marked
`skipped` because there is no loft fast path yet (2656 > 200 faces). The
native judge also passes all four required browser STEPs (`ok=true`,
`within2=1.000`).

## Current limitations

- `cad_bevel_gear`: native conversion and Rust conversion both run past the
  timeouts used here. The native face count is therefore unavailable and the
  face-count gate is skipped for that model. It is run last so it does not
  delay the rest of the suite.
- `cad_bracket_fillets`, `cad_tube_fillet`, `cad_tapered_boss` and
  `cad_cam_fillet` were far above the native face count at this baseline.
  All four are fixed: the bracket is 44, the tube 13 (native 16), the tapered
  boss 11 and the cam 4. The gate now passes every model.
- `cad_enclosure_shell` was fixed after this baseline: 52 faces, native
  volume, both judges pass and OCP is valid. See `ENCLOSURE.md`; the table
  above is the pre-fix measurement.
- `cad_tapered_boss` was fixed after this baseline by the `loft` fast path:
  11 faces (2 plane, 9 B-spline), 4,292.09 mm³ against native 4,289.59,
  both judges pass, OCP valid. See `PHASE4.md`; the 2,656-face row above is
  the pre-loft measurement.
- `cad_bracket_fillets` was fixed after this baseline by the blend candidate:
  44 faces, 23,454.52 mm³, both judges pass, OCP valid. `cad_tube_fillet`
  was fixed by the generic plate/boss/bore detector: 13 faces (native 16),
  9,728.053 mm³, both judges and OCP pass, 1.3 s. See `PHASE4.md`.
- `cad_bevel_gear` was fixed after this baseline by the inner-loop loft:
  12 faces (2 plane, 9 B-spline, 1 bore cylinder), 6,507.28 mm³, 4.9 s,
  judge and OCP valid. Native has no measured face count because it times
  out. See `PHASE4.md`.
- `cad_cam_fillet` was fixed after this baseline by the four-face `cam`
  detector: 4 faces (2 plane, 2 B-spline), 7,559.52 mm³ against native
  7,568.0, both judges and OCP valid, 4.9 s native / 8.8 s browser. See `PHASE4.md`.
- The raw STL winding is now oriented before judging, and `judge.exe` repairs
  open STLs first, so `cad_hollow_sphere` and the enclosure no longer get the
  pessimistic wrong-way or raw-mesh distances.
- `cad_tube_fillet`'s in-memory report volume is 9,755.59 mm3 while the
  written Rust STEP reads back as 9,728.10 mm3 (0.28%). The gate uses the
  written STEP, which matches native (9,727.67). The in-memory report is the
  outlier; worth checking if the report volume is used as the acceptance
  number.
- `web/serve.py` now allows `web/gpu-preview.js` and `web/gpu-engine`; the
  documented server workflow and the plain static server both serve the page.
- The native judge with `DESIGN_VERDICT_FACE=1` is the most expensive part of
  a run on face-heavy models. Use `--no-native-judge` for a quick conversion
  check and `--native-judge-timeout` to bound it.
- `cad_two_bodies`: the native judge reads the first mesh body only, as
  `native_judge.py` always has, so it sees the second solid 25 mm away and
  fails. The harness reports `MULTI` and skips that verdict; the face and
  volume comparisons still cover the whole STEP. Use
  `--native-judge-multibody` to see the raw (misleading) verdict. This is a
  reference-judge limitation, not a conversion defect.
- Native timings that are not in `tests/out/suite.json` are shown as `-`
  when the STEP came from the cache. The cached STEP proves faces, types,
  validity and volume; it does not preserve the original conversion time.

## Using it after the fast paths land

1. Rebuild `mm-convert` and rerun the harness with the default gate.
2. A clean run should have every row `pass`, with `face-count` at or below
   `--max-face-factor`; for the loft and primitive cases use
   `--max-face-factor 1.5` to catch a regression to the old thousands of
   planar strips.
3. Update the baseline section above with the new numbers; keep the old table
   in the commit message or history rather than in this file.
4. Rerun the browser test. When `cad_tapered_boss` reports `fast_path:
   "loft"` and a native-sized face count, remove its optional escape hatch
   and add it to the required list.
5. Before a release, run the full engine suite as well:
   `.venv/bin/python -E -s -m pytest -q tests/engine` (and the desktop tests
   and lint listed in `CLAUDE.md`).
