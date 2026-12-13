<p align="center">
  <img src="docs/images/app-icon.png" alt="STL2STEP Browser" width="112">
</p>

<h1 align="center">STL2STEP Browser · Rust/WASM engine</h1>

<p align="center">
  <strong>STL → editable STEP, in the browser.</strong><br>
  A pure-Rust B-rep converter compiled to WebAssembly.
</p>

<p align="center">
  <code>Phase 0–4 ✅</code> · <code>Optimization ✅</code> ·
  <code>94 Rust tests</code> · <code>9/9 complex CAD</code> ·
  <code>19/19 browser suites</code>
</p>

> This repository ships the **browser** converter only. The native Python/OCP
> engine is not bundled or required by the app. CI uses OCP only as an
> independent STEP test checker.

## What this build is

This repository contains **STL2STEP Browser**, the browser build derived from
the original Mesh Mix-S2C project. It turns STL meshes into editable STEP
solids using [`ogeom`](https://github.com/gilbertorconde/ogeom-rs), a pure-Rust
B-rep kernel, compiled to WebAssembly and run in the page. No Pyodide, no
OCP.wasm and no native child process are involved in the app. The OCP checker
used by CI is test-only and is not part of the browser bundle.

The browser engine is the only converter in this repository. Where the phase
tables quote native reference times, those are historical verification
measurements from the original Mesh Mix-S2C build; the native engine is not
bundled or required.

The work is organized as Phase 0–4, a performance/size optimization pass, and
a units/STEP-validation pass. Every phase gate and every complex-CAD row
passes.

## Build status

| Phase | Status | What shipped |
|---|---|---|
| **0 · Profiling** | ✅ Complete | Stage harness (`PROFILE.md`); recognition identified as the dominant cost on freeform meshes |
| **1 · Primitive fast paths** | ✅ Complete | Exact box, cylinder, cone, sphere, torus, extrusion and revolution paths |
| **2 · Coarse proxy** | ✅ Complete — measured NO-GO | Investigated and documented; deliberately not integrated |
| **3 · Judge and fallback** | ✅ Complete | Two-way fidelity judge, certainty/recheck, faceted fallback, STEP read-back |
| **4 · Complex CAD** | ✅ Complete | Bracket fillets, plate/boss tube, exact cam, bevel gear with bore, enclosure, ruled loft |
| **Optimization** | ✅ Complete | Faster `--lib` Wasm builds, fast local profile, `wasm-opt`, SIMD128, gzip serving, cam and dense-box speedups |
| **Units and STEP validation** | ✅ Complete | mm/cm/in input, dimension preview, millimetre STEP output, result labels, independent OCP import check |
| **Dense-mesh fallback** | ✅ Complete | Closed 500k+ meshes can export as judged facets within a geometric error budget. Simple single-shell primitives try exact reconstruction first. |

### Phase 4 results

| Model | Faces | Volume (mm³) | Native | Browser |
|---|---:|---:|---:|---:|
| Bracket fillet network | **44** | 23,454.52 | 13.9 s | **14–15 s** (blend-first; 55–63 s general) |
| Plate / boss / bore tube | **13** | 9,728.05 | 0.8 s | 2.2 s |
| Cam with rounded rim | **4** | 7,559.52 | 4.9 s | 8.8–9.4 s |
| Bevel gear with bore | **12** | 6,507.28 | 7.7 s | 13 s |
| Enclosure | **52** | 16,410.18 | 17.1 s | — |
| Ruled tapered boss | **11** | 4,292.09 | 0.7 s | 1.3 s |
| 1M-triangle dense box | **6** | 24,000.00 | 0.94 s | 2.38 s |

The browser result passes the Rust judge and STEP read-back. The **Native**
column records the original Mesh Mix-S2C reference measurement; that engine is
not bundled. The original phase verification also checked the browser STEP
with OCP and the native judge. The bevel gear has no native face count because
the native reference conversion timed out.

## Features added

- **Browser-native conversion.** The Rust engine reads STL, reconstructs the
  B-rep, judges the result against the mesh and writes STEP entirely in the
  browser.
- **Exact primitive and sweep paths.** Boxes, cylinders, cones, spheres,
  tori, extrusions and revolutions bypass general recognition.
- **Complex CAD features.** Region-union bracket fillets, the plate/boss/bore
  tube, the quarter-round cam, the inner-loop bevel loft and the enclosure
  shell.
- **A dense-box path.** A box tessellated into a million coplanar triangles
  is recognized as a box instead of being merged by the general recognizer.
- **A real judge, not a validity check.** Every result is compared with the
  mesh in both directions, with mesh-kind-specific tolerances, a second check
  when certainty is low, and a faceted fallback.
- **STEP round-trip checking.** Every written STEP is read back and checked
  before it is accepted.
- **Faster builds and smaller downloads.** Library-only Wasm builds, a fast
  local profile, `wasm-opt -O3`, SIMD128, gzip/brotli serving and a versioned
  cache.
- **STL units and independent STEP validation.** Choose millimetres,
  centimetres or inches; the browser scales the mesh to millimetres before
  reconstruction and writes a millimetre STEP. CI re-imports the downloaded
  STEP files with OCP 7.9 and checks dimensions, volume and cylinder count;
  that checker is test-only and is not bundled with the browser app.
- **Fast fallback for oversized topology.** The picker accepts up to 60 MB
  (about 1.2 million binary triangles). A closed edge-manifold mesh at
  500,000+ triangles is classified by shell count and genus. Single shells
  with at most one handle try the fast exact detectors first. Dense single
  shells with a small set of supporting planes can merge into planar CAD
  faces before simplification. The faceted route adapts its triangle count to an error budget and checks that shell
  count and genus survive. It reports the collapse error and judges the STEP
  against the original mesh. The faceted route stops if the error budget would
  leave more than 48,000 triangles.

## From the original Mesh Mix-S2C build

These comparison renders are from the original Mesh Mix-S2C 1.6 build. They
show the kind of clean CAD output the engine aims for; the current Rust/WASM
numbers are in the phase tables above.

| | |
|:--:|:--:|
| <img src="docs/images/compare_rim.png" alt="Printed hub comparison" width="100%"> | <img src="docs/images/compare_mount.png" alt="Headrest mount comparison" width="100%"> |
| **Printed hub** — 2,243 smooth patches in 1.5.1 → **214 CAD faces** in 1.6.0 | **OpenSCAD headrest mount** — 2,156 patches → **182 faces** |
| <img src="docs/images/compare_scan_plate_noisy.png" alt="Noisy scanned plate comparison" width="100%"> | <img src="docs/images/compare_cad_bevel_gear.png" alt="Bevel gear comparison" width="100%"> |
| **Noisy scanned plate** — 443 patches → **13 faces**, counterbore kept as true cylinders | **Bevel gear** — 662 strips → **5 faces** in the original Mesh Mix-S2C build; current Rust build: **12 faces with the central bore** |
| <img src="docs/images/compare_cad_cam_fillet.png" alt="Cam fillet comparison" width="100%"> | <img src="docs/images/compare_tire.png" alt="Tractor tire comparison" width="100%"> |
| **Cam with a rounded edge** — 55 pieces → **8 faces** in the original Mesh Mix-S2C build; current Rust build: **4 exact faces** | **Tractor tire** — 1,186 faces → **610 faces**, straight borders between tread faces |

### Browser preview

| | |
|:--:|:--:|
| <img src="docs/images/browser-gpu-preview.png" alt="Browser workspace with flanged bushing preview" width="100%"> | <img src="docs/images/browser-gpu-preview-block.png" alt="Browser workspace with sample block converted" width="100%"> |
| **Interactive preview** — lightweight mesh preview before conversion, no WebGPU required | **Sample block** — converted with the exact box fast path; a shaded WebGPU view is available when the preflight can render the mesh |

## Verification

| Check | Result |
|---|---|
| Rust unit/integration tests | **97 passed** |
| Complex browser suite | **9/9 models pass** |
| Dense-mesh fallback (`hop.stl`, 1,046,556 triangles) | **7,881-face faceted STEP, judge pass** (48 s native · 69 s browser; error-budget decimation to 8,130 triangles, browser STEP byte-identical to native) |
| Dense genus 0/1 probes (516–525k triangles, generated) | Historical fixed-count baseline in [PERF.md](rust/mesh-mix-engine/PERF.md). Current tests also cover two narrow through-holes. |
| Full browser suite, documented static server | **19/19 pass** |
| Independent STEP import (OCP 7.9, CI only) | **pass** |
| Browser server (`web/serve.py`) | **pass** |
| Engine Wasm | **9.83 MB** raw · **3.69 MB gzip** · SIMD128 · cache `?v=44` |
| GPU preview Wasm | **0.23 MB** · 0.10 MB gzip |
| Incremental library Wasm build | **14 s** (was 110 s with native bins) |
| Fast-profile incremental build | **4.9 s** |

The GitHub workflow runs the core browser tests and the OCP check; the full
19-suite is the local acceptance suite. The OCP package is a pinned CI-only
test dependency, not part of the browser bundle.

## What's next — Phase 5

**General recognition and kernel performance.** The detailed plan, targets and
acceptance criteria are in [`PHASE5.md`](rust/mesh-mix-engine/PHASE5.md).

1. **Bracket blend-first — first gate shipped.** The verified blend candidate
   now runs before general recognition for a measured bracket-like mesh; the
   bracket is **14–15 s** instead of 55–63 s, with the same 44 faces and judge.
   Next: replace the triangle/fill proxy with a dihedral/small-strip signature.
2. **Wavy freeform recognition.** The wavy conversion is still about 115 s,
   dominated by `ogeom-recon`; `sweeps = false` is fast but produces 12,288
   faceted faces, so this needs kernel work or a dedicated freeform-prism
   fast path.
3. **Scan conversion speed.** A full 382k-triangle scan still exceeds the
   30-minute limit; recognition, not the judge, is the bottleneck.
4. **SIMD and lazy loading.** SIMD128 is shipped: 8–14% faster on the slow
   cases and a smaller Wasm. Next: measure relaxed-SIMD separately, and split
   general recognition into a lazily loaded module if initial download
   matters more than total size.
5. **Design intent.** Threads, screws, gears and other features the original
   engine recognizes but the browser fast paths do not yet cover.

Known limits are tracked in [`PERF.md`](rust/mesh-mix-engine/PERF.md),
[`PHASE5.md`](rust/mesh-mix-engine/PHASE5.md),
[`PHASE2.md`](rust/mesh-mix-engine/PHASE2.md),
[`PHASE4_VERIFY.md`](rust/mesh-mix-engine/PHASE4_VERIFY.md) and
[`SWEEP.md`](rust/mesh-mix-engine/SWEEP.md).

## Start the browser app

[Open the live browser app](https://deepanshuniwati.github.io/stl2step-browser/web/).
To build from source, run the launcher for your OS from the repository root.

| System | Command |
| --- | --- |
| Windows PowerShell | `.\scripts\run-server.ps1` |
| Linux or WSL | `./scripts/run-server.sh` |

The launcher builds missing or stale WebAssembly bundles and serves the app at
[http://127.0.0.1:8765/web/](http://127.0.0.1:8765/web/).
On a fresh machine, use `-InstallPrerequisites` (Windows) or
`--install-prerequisites` (Linux). See the [agent and contributor guide](AGENTS.md#start-the-app)
for prerequisites, supported installers, and port options.

## Build and run manually

Requirements: Rust 1.90+ with the standard browser WebAssembly target,
`wasm-bindgen-cli` 0.2.130, and optionally `wasm-opt` from binaryen.

`python web/setup_wasm.py` installs the browser target and the pinned
wasm-bindgen CLI; the build scripts use the simple `wasm32` name.

```powershell
python web/setup_wasm.py                 # browser target + wasm-bindgen
npm ci                                   # pinned wasm-opt and test tools

python web/build_rust.py                 # release + wasm-opt + gzip
python web/build_rust.py --profile fast  # fast local iteration
python web/tests/prepare_fixtures.py     # tracked fixtures + 1M block
python web/serve.py                      # compressed static server
```

For browser-only use, `python -m http.server 8765 --bind 127.0.0.1` also
works. `--profile fast` overwrites the Wasm with a larger, slower build and
is not for shipping.

The browser engine's technical notes, tests and build details are in
[`web/README.md`](web/README.md). Test fixtures are tracked in
`web/tests/fixtures/`; `python web/tests/prepare_fixtures.py` places them
where the tests expect them and generates the 1M block.

The independent STEP check is test-only. After running the browser flow and
complex-CAD tests, install the pinned OCP package and validate the downloaded
STEP files:

```powershell
python -m pip install cadquery-ocp-novtk==7.9.3.1.1
python web/tests/verify_step_import.py
```

## Project map

- `rust/mesh-mix-engine/` — the Rust/WASM engine, fast paths and judge.
- `web/` — browser UI, worker, GPU preview and browser acceptance tests.
- `web/tests/fixtures/` — tracked browser test meshes.
- `web/tests/verify_step_import.py` — test-only independent STEP checker.
- `docs/images/` — comparison renders used above.
- [`AGENTS.md`](AGENTS.md) — contributor/agent guide: architecture, build
  and verification protocol for working on this repository with an AI agent.

Deeper notes: [`PROFILE.md`](rust/mesh-mix-engine/PROFILE.md),
[`PHASE2.md`](rust/mesh-mix-engine/PHASE2.md),
[`PHASE3.md`](rust/mesh-mix-engine/PHASE3.md),
[`PHASE4.md`](rust/mesh-mix-engine/PHASE4.md),
[`PHASE4_VERIFY.md`](rust/mesh-mix-engine/PHASE4_VERIFY.md),
[`PHASE5.md`](rust/mesh-mix-engine/PHASE5.md),
[`PHASE5_BASELINE.md`](rust/mesh-mix-engine/PHASE5_BASELINE.md),
[`PHASE5_RESEARCH.md`](rust/mesh-mix-engine/PHASE5_RESEARCH.md),
[`PERF.md`](rust/mesh-mix-engine/PERF.md),
[`ENCLOSURE.md`](rust/mesh-mix-engine/ENCLOSURE.md),
[`ROUNDS.md`](rust/mesh-mix-engine/ROUNDS.md),
[`SWEEP.md`](rust/mesh-mix-engine/SWEEP.md) and
[`TUBE_CAM.md`](rust/mesh-mix-engine/TUBE_CAM.md).

## Security

Report vulnerabilities privately through the GitHub security advisory link in
[`SECURITY.md`](SECURITY.md). The app is static and client-side; files are not
uploaded. The repository runs `cargo audit` and `npm audit` in CI. CodeQL is
configured for the JavaScript UI and activates when code scanning is available
(a public repository or GitHub Advanced Security). The OCP STEP checker is a
pinned CI-only test dependency and is not shipped in the browser bundle.

## License and credits

STL2STEP Browser is free and open-source software under the **GNU Affero
General Public License v3.0** (AGPL-3.0). It is derived from the original
Mesh Mix-S2C project. See [`LICENSE`](LICENSE) and
[`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).

Copyright © 2026 Tuna-The-First and Duvdivan.
