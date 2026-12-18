# STL2STEP Browser engine (Rust/WASM)

The converter is a **Rust engine compiled to WebAssembly**. It uses
[`ogeom`](https://github.com/gilbertorconde/ogeom-rs), a pure-Rust B-rep
kernel, for mesh-to-solid recognition, exact analytic surfaces and STEP I/O.
No Pyodide, no Python, no OCP.wasm and no native child process are involved
in the app. CI uses Open CASCADE (OCP) only as an independent STEP checker;
that checker is test-only and is not part of the browser bundle.

This repository ships the browser build only. The native Python/OCP engine
and desktop apps are not included.

## Build the browser engine

Requirements:

- Rust stable 1.90 or newer;
- the standard browser WebAssembly (`wasm32`) target;
- `wasm-bindgen-cli` 0.2.130 (matching `rust/mesh-mix-engine/Cargo.lock`);
- Node.js 22/npm for the pinned test tools and optional `wasm-opt`;
- optional: `wasm-opt` from binaryen (`-O2` in release builds), which
  brings the release engine Wasm to 10,426,938 B.

```powershell
cargo run --release --manifest-path rust/xtask/Cargo.toml -- setup
npm ci                                   # pinned binaryen and Playwright
cargo run --release --manifest-path rust/xtask/Cargo.toml -- build
cargo run --release --manifest-path rust/xtask/Cargo.toml -- build --profile fast
```

The build tooling is the Rust `xtask` crate (`rust/xtask/`); its
`WASM_TARGET` constant is the only place that spells the toolchain's fixed
`wasm32-unknown-unknown` target name.

`xtask build` builds only the library for `wasm32`; the native
`mm-convert`, `judge` and research bins are not compiled. The two crates
build in parallel, and per-crate stamps under `target/xtask/` make a
no-change rebuild skip bindgen/`wasm-opt`/compression entirely (measured
0.4 s on 2026-12-18, single run); after outputs are deleted, a
content-addressed `wasm-opt` cache under `target/xtask-cache/` avoids
re-optimizing when the cached bytes match their fingerprint (historically
~17 s). The normal launcher verifies the generated JS, Wasm and compressed
copies against their stamps and rebuilds when they differ.
The release output is post-processed with
the pinned `wasm-opt -O2` from `node_modules` when binaryen is installed,
otherwise the wasm-bindgen name section is stripped. A release build also
writes `.wasm.gz` and `.wasm.br` copies for the local server (brotli
quality 11; the engine `.br` is about 2.82 MB).

`--profile fast` inherits the release profile with `opt-level = 2`, no LTO
and 16 codegen units. It is for iteration only: it overwrites the Wasm with
a larger, slower build, and does not run `wasm-opt`. The launchers expose
the same profile as `-Fast` (Windows) / `--fast` (Linux); the build stamp
records the profile, so a later release launcher run rebuilds instead of
silently serving fast bundles. Never deploy `--fast` bundles.

When the opt-in meshoptimizer reducer is enabled and a closed dense
single-shell mesh reaches the simplification stage after exact and planar
recognition, the Rust engine runs its in-engine pure-Rust meshoptimizer 1.3
port (`meshoptimizer-rs`, scalar build; it replaced the lazy JS/Wasm module
and produces byte-identical simplifications). The engine checks topology
and intersections, then checks the written STEP against the original STL.
A failed attempt retries with the kernel reducer. (Fidelity-BVH reuse is
**not** on `main` — its experimental branch measured slower and was
removed.) To test the
opt-in reducer through the UI, set `window.meshMixRustConfig.meshoptimizer = true`
before clicking Convert. For a worker-only benchmark, construct
`new RustEngine({meshoptimizer: true})` and compare against the default worker.

The generated JS and Wasm go to `web/rust-engine/`. That folder is build
output and is not committed.

## Run the browser converter

```powershell
cargo run --release --manifest-path rust/mesh-mix-engine/Cargo.toml --bin serve
# or, for browser-only use:
python -m http.server 8765 --bind 127.0.0.1
```

The [one-command launchers](../AGENTS.md#start-the-app) build missing or
stale bundles and start the loopback server. The guide covers both Windows and
Linux prerequisites, a custom port, and serving existing bundles.

Open <http://127.0.0.1:8765/web/>. No model data leaves the page: the server
only serves application and Wasm files with GET requests. The Rust server
bin (`rust/mesh-mix-engine/src/bin/serve.rs`, std-only) serves
`mesh_mix_engine_bg.wasm.br` (or the `.gz` copy) with `Content-Encoding`
when the browser accepts it, and revalidates the Wasm on each load. A
production static host should enable gzip or brotli for `.wasm`; the
uncompressed file is about 10.43 MB, the gzip copy about 3.89 MB, the
brotli copy about 2.82 MB.

Drop an STL on the upload area or open the file picker. The lightweight preview
appears before conversion and works without WebGPU. Drag or use arrow keys to
rotate. Scroll, use plus and minus on the keyboard, or tap the mobile zoom
buttons. Reset view returns to the starting angle. After conversion, Shaded view is available when WebGPU
can render the mesh. Try the included flange or block to see a complete export.

The input stays interactive during conversion. The workspace shows the active
engine stage and elapsed time, and Cancel stops the worker. After a successful
export with a renderable solid, Input and Result switch between the STL and a
sampled tessellation of the re-imported STEP while keeping the lightweight
viewer’s camera angle and zoom.

STL coordinates have no built-in unit. Choose millimeters, centimeters or inches
and check the input dimensions before converting. STEP files and result
measurements use millimeters. The result labels identify reconstructed solids,
faceted output and warnings from the solid or fidelity checks.

The picker accepts binary STL up to 60 MB (about 1.2 million triangles). A
closed edge-manifold mesh at 500,000+ triangles is classified by shell count
and genus. Single shells with at most one handle try the fast exact detectors
first. Dense single shells with a small set of supporting planes can merge
into planar CAD faces before faceting. Faceting uses a collapse error budget
and checks the reduced mesh's
shell count and genus before STEP export. The result reports its actual
triangle count, collapse error, and fidelity against the original. A mesh
that still needs more than 48,000 triangles at that budget gets an explanation
and can be retried with a smaller section.

## Test fixtures

The complex CAD fixtures are tracked in `web/tests/fixtures/` so the browser
tests run on a fresh clone without the native Python/OCP engine. Place them
where the tests expect and generate the 1M-triangle block with:

```powershell
python web/tests/prepare_fixtures.py
```

This writes the `output/playwright/` and `tests/models/` inputs used by the
browser tests. The 48 MB dense block is generated locally, not tracked.

## Browser acceptance tests

Start the server above, install the pinned tools and a Chrome/Chromium
browser, then:

```powershell
npm ci
npx.cmd playwright-cli -s=browser open http://127.0.0.1:8765/web/ --browser=chrome
npx.cmd playwright-cli -s=browser run-code --filename web/tests/browser-flow.js
npx.cmd playwright-cli -s=browser run-code --filename web/tests/browser-cad-complex.js
```

| Test | What it checks |
|---|---|
| `browser-flow.js` | Sample and translated blocks, unit previews and scale, invalid inputs, ASCII picker |
| `browser-result-labels.js` | Faceted and warning states with controlled worker reports |
| `browser-curved.js` | Bushing and rotated/translated variant, planar sample |
| `browser-any.js` | Cone and torus must be analytic |
| `browser-dense.js` | 1,000,000-triangle block, dense exact cylinder, dense torus, thin plate with two through-holes |
| `browser-repair.js` | Open, duplicate, degenerate, shattered, fin, T-junction and self-intersecting blocks |
| `browser-gpu.js` | WebGPU preview and compute preflight |
| `browser-gpu-sphere.js` | GPU preflight chooses the exact-sphere path |
| `browser-gpu-fallback.js` | Conversion continues without WebGPU |
| `browser-workspace.js` | Mobile layout, interactive preview, file drop, sample, and STEP download |
| `browser-user-scale.js` | Torus at the reported file scale |
| `browser-primitives.js` | Box, cylinder, cone and torus, axis-aligned and rotated |
| `browser-sweeps.js` | Extrusion and stepped revolution, axis-aligned and rotated |
| `browser-cad-complex.js` | Gear, plate, mixed boolean, chamfered cross holes, tapered loft, bracket fillet network, bevel gear, tube and cam |
| `browser-judge.js` | Block, bushing and coarse plate judge verdicts |
| `browser-judge-wavy.js` | 50,820-triangle wall, four-face spline revolution, and fidelity |
| `browser-rust-all.js` | Engine-only worker run over seven fixtures |
| `browser-rust-recovery.js` | Timeout/cancel recovery and a dense block |
| `browser-bracket.js` | The 44-face bracket blend-first regression case |

CI imports seven browser-downloaded STEP files with Open CASCADE. It checks solid
validity, physical dimensions, volume, the wavy wall's surface of revolution,
and clearance through the torus, thin plate and wavy bore. To repeat that check
after running the browser flow, complex CAD, dense and wavy suites, install the
test-only package and run:

```powershell
python -m pip install cadquery-ocp-novtk==7.9.3.1.1
python web/tests/verify_step_import.py
```

The full suite takes a few minutes; the 50k wavy wall is still the longest
single conversion. The bracket is about 15 s after the blend-first gate.
`browser-bench.js` is the conversion benchmark harness, not part of the
acceptance loop. The WebGPU tests require a browser and GPU with WebGPU
support; the fallback test can run without WebGPU.

The GitHub workflow runs the Rust tests, builds the Wasm, prepares fixtures
and runs the core browser tests. On a public `main` branch it also deploys
the app to GitHub Pages (this repository is public; use a manual workflow
run on `main` to redeploy).

## Performance

The current measurements are in
[`PERF.md`](../rust/mesh-mix-engine/PERF.md):

- engine Wasm **10.43 MB** raw / **3.89 MB gzip** (SIMD128); GPU preview **0.23 MB**;
- no-change rebuild **0.4 s** (skip-if-unchanged stamps; cold full build
  measured 341 s on 2026-12-18, single run; see `PERF.md`);
- fast-profile cold build measured **145 s** (single run, same machine);
- cam **4.9 s** native / **8.8 s** browser, 4 faces;
- 1M dense block **0.94 s** native / **2.38 s** browser, 6 faces;
- dense lumpy torus **48.02 → 38.06 s** in Chrome with the same faceted STEP;
- wavy spline revolution **113.72 → 52.43 s** in Chrome, four CAD faces and **93 MiB** less Wasm memory;
- historical fixed-count dense bracket `hop.stl` **48 s** native / **75 s** browser: 1.05M → 12k
  triangles, 11,689 faceted faces, judge pass, 20.9 MB STEP.
- release engine **10,426,938 B raw / 3,889,057 B gzip** including the
  in-engine pure-Rust meshoptimizer port (+62,459 B gzip vs the 1.3.2
  JS-lazy build, whose lazy module was 67,671 B raw / 19,873 B gzip and is
  now removed, for a net +42,586 B gzip when the reducer is enabled;
  opt-in unchanged, `meshoptimizer: true`).
- many-region screw (17,864 tris): native **292 s → 6.0 s**, browser
  timeout at 136 s → exported in 74 s as labelled facets (see `PERF.md`).

## Project layout

- `rust/mesh-mix-engine/` — the Rust/WASM engine, fast paths and judge.
- `rust/mesh-mix-gpu/` — the WebGPU preview and mesh preflight.
- `web/` — browser UI, worker, GPU preview and acceptance tests.
- `web/tests/fixtures/` — tracked browser test meshes.
- `docs/images/` — comparison renders used by the root README.

## License

STL2STEP Browser is licensed under AGPL-3.0. See [`LICENSE`](../LICENSE),
[`NOTICE.md`](../NOTICE.md) and
[`THIRD_PARTY_NOTICES.md`](../THIRD_PARTY_NOTICES.md).
