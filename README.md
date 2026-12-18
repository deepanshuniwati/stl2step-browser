# STL2STEP Browser

Convert STL files to STEP for your CAD tools. Preview the mesh, check its size, and download the converted solid. **Your files stay on your device.**

**[Open the browser app →](https://deepanshuniwati.github.io/stl2step-browser/web/)**

![STL2STEP workspace showing an interactive preview of a flanged bushing](docs/images/browser-gpu-preview.png)

## Why Rust and WebAssembly?

The Rust geometry engine compiles to WebAssembly and runs in a browser worker. Your STL stays on your device, and you can keep rotating the preview while the engine reconstructs CAD faces, checks the result against the input mesh, and reads the exported STEP back for verification.

The measured current release build is **3.89 MB with gzip** (10,426,938 B raw / 3,889,057 B gzip, after Binaryen `-O2`) for the conversion engine and **98 KB with gzip** for the optional GPU preview module. The optional meshoptimizer reducer is now a pure-Rust port (`meshoptimizer-rs`) compiled into the engine and only runs when that opt-in is enabled; the tagged 1.3.2 build instead carried it as a separate lazy JS module (engine 10,179,049 B raw / 3,826,598 B gzip, plus 67,671 B raw / 19,873 B gzip when enabled). A smaller download uses less data and can get the engine ready sooner on a slow connection. This supersedes the 3.69 MB figure quoted for the pre-meshoptimizer 1.3 bundle (9,848,491 B raw / 3,698,047 B gzip).

## Latest build — 1.3.2 (2026-12-17), and how it has improved since 1.0

The shipped version on `main` is **1.3.2** ([`VERSION`](VERSION), tag
`v1.3.2`). 1.3.2 is a verification release with no behaviour change from
1.3.1: the merged tree was retested end to end (`cargo test --release`:
100 passed, all 11 core browser suites, and the Open CASCADE STEP
validator). The gains below accumulated over 1.1–1.3.1. Numbers are
measured single runs unless a paired control is stated; see
[`PERF.md`](rust/mesh-mix-engine/PERF.md) for methodology and raw tables.

| Case | Before / kernel control | Now (1.3.2) |
|---|---|---|
| Dense two-hole plate, 602,560 tris | 373.6 s native engine / 285 s browser, 14 faceted faces | **7.6 s native / ~5 s Chrome**, exact planar reconstruction, same 14 faces, both 0.8 mm holes kept |
| Threaded screw, 17,864 tris / 8,444 regions | 292 s native; browser timed out at 136 s in “recognising surfaces” | **6.0 s native; browser exported in 74 s**, labelled faceted and judged |
| Wavy wall spline revolution, 50,820 tris | 113.72 s Chrome, 958.9 MiB Wasm | **52.43 s, 865.9 MiB (−93 MiB)**, editable surface of revolution, 4 CAD faces |
| Lumpy torus, 524,800 tris (kernel, default) | 48.02 s Chrome | **38.06 s** (STEP read-back volume reuse: volume step 6,947.6 ms → 2.0 ms), byte-identical STEP |
| Lumpy torus, opt-in meshoptimizer ×1.5 | 39.93 s kernel control, 27.90 s simplifying | **12.88 s, 0.47 s simplifying**, 18,618 faces / 33,694,378 B STEP — at 527.3 vs 423.1 MiB Rust capacity and judge max 0.0648 mm (tolerance 0.0542 mm, certainty 1) |
| Genus-2 `hop.stl`, 1,046,556 tris, opt-in meshoptimizer | 72.77 s kernel control, 13,956,913 B STEP | **14.08 s**, 6,775,615 B STEP; judge pass at reduced accuracy (p99 0.0676 vs 0.0451 mm) — disclosed in the report |
| Dense box, 1,000,000 tris | 6.48 s browser / 3.22 s native | **2.38 s browser / 0.94 s native**, analytic 6-face box |
| GPU preflight read-back, 1.2M tris | 9.6 MB statistics | **~0.30 MB** (64-triangle workgroup reduction); conversion starts after upload without waiting for the statistics |

What did **not** change: every exported STEP is still read back and
two-way judged against the original mesh (topology, volume and fidelity),
results that fail are labelled or rejected instead of silently degraded,
and the meshoptimizer path stays opt-in (`meshoptimizer: false` by
default) with kernel fallback on any failed candidate. Engine transfer
size from the 1.0-era build fell from 12,565,851 B raw to
**10,179,049 B raw / 3,826,598 B gzip** in tagged 1.3.2; the current tree,
with the reducer compiled in as pure Rust, is 10,426,938 B raw /
3,889,057 B gzip and the lazy JS module is gone.

> **Removed experiments:** the fidelity-BVH-reuse and hybrid
> WebGPU-reducer branches were evaluated and not shipped (BVH reuse turned
> out slower on current `main`; both predated the tuned 1.3.1 error
> scales), and have since been deleted. The meshoptimizer rows above are
> unchanged by the Rust port: the lumpy-torus STEP is still exactly
> 33,694,378 B, byte-identical to the JS-reducer runs. The local server is
> now also a Rust binary (`src/bin/serve.rs`) instead of Python.

## Convert a file

1. **Choose an STL** or drop it into the workspace. Select **Try sample flange** or **Try sample block** to see the full workflow.
2. **Check the units and dimensions.** Choose the units used when the STL was created. STEP files export in millimeters.
3. **Convert and download.** Select **Convert to STEP**, review the result and any warnings, then select **Download STEP**.

Drag the preview to rotate it. Scroll or use the on-screen zoom controls to zoom. **Reset view** restores the starting angle.
Keep exploring the input mesh during conversion while the app shows the current stage and elapsed time. Select **Cancel** to stop. After conversion, use **Input** and **Result** to compare the mesh with the preview of the exported STEP.

### Read the result

- **Reconstructed CAD solid** means the converter recovered CAD faces from the mesh.
- **Faceted STEP** means the result uses planar facets, including on surfaces that look curved.
- **STEP exported with warnings** means the result needs review before downstream use.

## Run locally

Clone the repository and open its folder.

```sh
git clone https://github.com/deepanshuniwati/stl2step-browser.git
cd stl2step-browser
```

**Windows PowerShell**

```powershell
.\scripts\run-server.ps1 -InstallPrerequisites
```

**Linux or WSL**

```bash
./scripts/run-server.sh --install-prerequisites
```

Open **[http://127.0.0.1:8765/web/](http://127.0.0.1:8765/web/)** and try the sample block. After the first successful run, use the same script without the install flag. Press **Ctrl+C** to stop the server.

## Technical details

<details>
<summary>Local setup and build options</summary>

- **Windows setup** uses winget to install missing Visual C++ Build Tools and Rustup. If PowerShell blocks the launcher, use the process-level command in the [Windows setup guide](AGENTS.md#host-requirements).
- **Linux setup** supports Debian, Ubuntu and dnf-based distributions. The [host requirements](AGENTS.md#host-requirements) also cover manual setup.
- The launchers build missing or stale WebAssembly bundles. Node.js 22+ with npm enables the pinned build optimizer and browser test tools. Configuration is via flags, including `-Port` on Windows and `--port` on Linux, and `-Fast`/`--fast` for unoptimized local-iteration bundles that must never be deployed. See the [launcher options](AGENTS.md#start-the-app).
- See the [build and test guide](web/README.md) for manual builds and browser acceptance tests. See [AGENTS.md](AGENTS.md) for architecture, contributor guidance, and the conversion lifecycle.

</details>

<details>
<summary>Conversion engine, limits, and verification</summary>

- The app runs Rust compiled to WebAssembly in a browser worker. It uses the [ogeom B-rep kernel](https://github.com/gilbertorconde/ogeom-rs) to recover supported CAD surfaces, repair common mesh issues, check fidelity against the input, and read back each exported STEP.
- The experimental in-engine pure-Rust meshoptimizer reducer (`meshoptimizer-rs`, a scalar port of meshoptimizer 1.3) can be enabled for dense curved conversion benchmarks. Since 1.3.1 it tries calibrated error scales 1.5 then 1.0 of the decimation budget; the engine checks topology, self-intersections, STEP read-back volume and the exported candidate against the original mesh, and retries with the kernel reducer if a candidate fails. It is opt-in (`meshoptimizer: false` by default) and its status, time and estimated error are reported.
- The picker accepts ASCII and binary STL files up to 60 MB, or about 1.2 million binary triangles. The lightweight preview works without WebGPU. Shaded preview is available when WebGPU can render the mesh.
- Dense planar parts can recover planar faces directly. Eligible meshes can also simplify into faceted solids within an error budget. On the documented 602,560-triangle plate, planar reconstruction kept 14 CAD faces and both 0.8 mm through-holes. [Benchmarks and methodology](rust/mesh-mix-engine/PERF.md)
- For a full turn with planar ends, a cylindrical wall, and a smooth opposite wall, the engine can fit a spline meridian and export an editable surface of revolution. The fitted solid passes the same fidelity and STEP read-back checks.
- GitHub Actions runs Rust tests and core browser acceptance checks. It also independently re-imports downloaded STEP files with Open CASCADE. [Browser build workflow](https://github.com/deepanshuniwati/stl2step-browser/actions/workflows/web.yml)
- [Security reporting](SECURITY.md)

</details>

<details>
<summary>Original Mesh Mix-S2C comparison gallery</summary>

These renders come from the original Mesh Mix-S2C build.

| Printed hub | Headrest mount |
| --- | --- |
| ![Printed hub](docs/images/compare_rim.png) | ![Headrest mount](docs/images/compare_mount.png) |

| Noisy scanned plate | Bevel gear |
| --- | --- |
| ![Noisy scanned plate](docs/images/compare_scan_plate_noisy.png) | ![Bevel gear](docs/images/compare_cad_bevel_gear.png) |

| Rounded cam | Tractor tire |
| --- | --- |
| ![Rounded cam](docs/images/compare_cad_cam_fillet.png) | ![Tractor tire](docs/images/compare_tire.png) |

</details>

## License and credits

STL2STEP Browser is licensed under the [GNU Affero General Public License v3.0](LICENSE) and is derived from **Mesh Mix-S2C**. [Attribution](NOTICE.md) · [Third-party notices](THIRD_PARTY_NOTICES.md)

Copyright © 2026 Tuna-The-First and Duvdivan.

## Updates

Releases are numbered `MAJOR.MINOR` (current version in [`VERSION`](VERSION),
published as GitHub releases). Minor increments mark significant improvements
merged to `main`; major increments mark breaking changes. Patch increments
mark focused fixes and calibrated refinements on a minor line.

### 1.3.2 — 2026-12-17: independent retest of the tuned reducer on merged `main`

- **Verification release.** No behaviour change from 1.3.1. The merged
  `main` tree (meshoptimizer-tune `78736f2` + 1.3.1 release commit)
  was independently retested end to end: `cargo test --release`
  100 passed, all 11 core browser suites pass, and the Open CASCADE
  STEP validator passes. The 524,800-triangle lumpy torus via the
  accepted meshoptimizer candidate measured (single Chrome run,
  RTX 3070 Ti) 13.8 s wall, 18,403 faces, 33,694,378 B STEP,
  527.3 MiB Rust Wasm capacity, judge max 0.0648 mm, reopened in
  Open CASCADE as one valid solid with the through-hole clear.

### 1.3.1 — 2026-12-17: tuned opt-in meshoptimizer reducer for dense meshes

- **Optional dense reducer.** Dense closed meshes can now use the
  vendored meshoptimizer 1.3 simplifier (loaded lazily in the worker)
  instead of the kernel simplifier. It stays opt-in
  (`meshoptimizer: false` by default) and reported
  (`meshoptimizer_status`, `meshoptimizer_ms`,
  `meshoptimizer_estimated_error`). Every candidate is still checked
  for closed topology and self-intersections, then judged against the
  source mesh on its STEP read-back before it is accepted; any failure
  falls back to the kernel reducer.
- **Calibrated error scales.** At the raw decimation budget the
  reducer kept 38,225 faces on the 524,800-triangle lumpy torus versus
  the kernel's 17,309 (71.5 MB STEP, 891.3 MiB Rust memory). Rust now
  tries error scales 1.5 then 1.0 of the budget. Measured single runs
  in Chrome: lumpy torus **12.8 s** (kernel off-control 39.9 s),
  18,618 faces, 33,694,378 B STEP, 527.3 MiB, judge max 0.0648 mm at
  0.0542 mm tolerance; the 1,046,556-triangle hop mesh **14.1 s**
  (kernel 72.8 s), 4,088 simplified triangles, judge-certain. See
  [`PERF.md`](rust/mesh-mix-engine/PERF.md).

### 1.3 — 2026-12-16: many-region meshes convert instead of timing out

- **Many-region shortcut.** Meshes tessellated into thousands of tiny
  regions (threaded screws are the motivating case: 17,864 triangles in
  8,536 sharp-edge components / 8,444 recognizer regions) spent minutes
  building thousands of tiny analytic faces and exceeded the browser
  deadline in "recognising surfaces". When a sharp-edge component count
  and the recognizer's own region count both confirm that shape, the
  engine now takes the exact faceted build — still judged against the
  original mesh and labelled faceted. Measured: screw STL native
  **292 s → 6.0 s** and browser timeout (136 s) → **exported in 74 s**;
  a 23,932-triangle machined part native 279 s → **6.8 s**, browser
  **31.7 s**. Controls (bevel-gear loft, bracket blend, wavy spline
  revolution) are unchanged. See [`PERF.md`](rust/mesh-mix-engine/PERF.md).
- **Volume reuse widened.** The read-back tessellation volume shortcut now
  also applies to faceted-fallback results, not only decimated ones
  (screw volume step: 81.3 s → ~1 ms).

### 1.2 — 2026-12-16: reduced GPU preflight readback

- **Workgroup-reduced preflight statistics.** The WebGPU compute pass now
  reduces each 64-triangle workgroup to one 16-byte record, so a
  1.2-million-triangle input reads back about 0.30 MB of statistics instead
  of 9.6 MB. Statistics are fetched asynchronously and conversion starts
  after upload without waiting for them; the engine still verifies sphere
  hints itself (now also requiring positive mesh volume).
- **GPU edge-grouping benchmark (experimental).** A WGSL integer edge table
  matched the CPU reference on every edge for the 524,800-triangle torus
  (GPU 18.0 ms vs CPU 218.8 ms) and 1,000,000-triangle box (34.2 ms vs
  595.8 ms), upload and read-back included. This benchmark is not yet used
  by the converter. See [`PERF.md`](rust/mesh-mix-engine/PERF.md).

### 1.1 — 2026-12-16: faster dense conversion, spline revolutions

- **Spline revolution fast path.** Full-turn parts with planar ends, a
  cylindrical wall and a smooth opposite wall (the 50,820-triangle wavy wall)
  now fit a spline meridian and export an editable surface of revolution
  instead of general recognition: Chrome **113.72 s → 52.43 s** and
  **958.9 → 865.9 MiB** Wasm memory (−93 MiB), keeping four CAD faces. The fit
  must pass the fidelity judge or recognition falls back to the previous path.
- **Dense faceted volume reuse.** All-planar faceted results now take their
  reported volume from the STEP read-back triangulation: the lumpy torus
  volume step fell from 6,947.6 ms to 2.0 ms, and Chrome conversion improved
  **48.02 s → 38.06 s** with a byte-identical STEP export.
- **Validation.** The wavy suite joined the CI core loop, and Open CASCADE
  now checks seven exports — including the wavy wall and bore radii matching
  the analytic profile to 0.0005 mm at 24 cross-sections. See
  [`PERF.md`](rust/mesh-mix-engine/PERF.md) for methodology and raw numbers.

### 1.0 — 2026-12-12: public release baseline

- Error-budget dense decimation with exact shell/genus preservation and a
  48,000-triangle ceiling (e.g. `hop.stl`: 1,046,556 → 8,130 triangles, judged
  faceted STEP), plus dense planar reconstruction (602,560-triangle plate:
  285 s → ~5 s in the browser, exact 14 faces with both through-holes kept).
- Redesigned browser workspace with drag-and-drop, a lightweight preview that
  works without WebGPU, shaded view, samples and a mobile layout.
- One-command server launchers for Windows/Linux (`scripts/`) and an
  [`AGENTS.md`](AGENTS.md) contributor guide; repository made public with
  GitHub Pages deployment.
