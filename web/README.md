# Mesh Mix-S2C browser engine (Rust/WASM)

The browser converter is now a **Rust engine compiled to WebAssembly**. It
uses [`ogeom`](https://github.com/gilbertorconde/ogeom-rs), a pure-Rust B-rep
kernel, for mesh-to-solid recognition, exact analytic surfaces and STEP I/O.
The browser no longer loads Pyodide, Python, OCP.wasm or the desktop child
processes.

Desktop Auto is still the native Python/OCP engine behind `web/serve.py`. It is
the reference result and remains available when the Rust engine cannot handle a
file.

## Build the browser engine

Requirements:

- Rust stable 1.90 or newer;
- the `wasm32-unknown-unknown` target;
- `wasm-bindgen-cli` 0.2.130 (matching `rust/mesh-mix-engine/Cargo.lock`);
- optional: `wasm-opt` from binaryen, which shrinks the release Wasm from
  about 10.9 MB (names stripped) to about 10.1 MB.

```powershell
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
python web/build_rust.py                 # release; wasm-opt if installed
python web/build_rust.py --profile fast  # fast local builds, no wasm-opt
```

`web/build_rust.py` builds only the library for `wasm32`; the native
`mm-convert`, `judge` and research bins are not compiled, which cuts an
incremental Wasm build from about 110 s to about 14 s. The release output is
post-processed with `wasm-opt -O3` when binaryen is on `PATH` (or available
through `npx`), otherwise the wasm-bindgen name section is stripped. A
release build also writes `.wasm.gz` for the local server; a `.wasm.br` is
written when Python's `brotli` module is installed.

`--profile fast` inherits the release profile with `opt-level = 2`, no LTO
and 16 codegen units. It is for iteration only: it overwrites the Wasm with
a larger, slower build, and does not run `wasm-opt`.

The generated JS and Wasm go to `web/rust-engine/`. That folder is build
output and is not committed. Build time, Wasm size and the fast-path
measurements are in [`PERF.md`](../rust/mesh-mix-engine/PERF.md).

## Run the browser converter

```powershell
python web/serve.py                       # compressed Wasm + desktop Auto
# or, for browser-only use:
python -m http.server 8765 --bind 127.0.0.1
```

Open <http://127.0.0.1:8765/web/>. The browser engine is selected when
Desktop Auto is not available. No model data leaves the page: the static
server only serves application and Wasm files with GET requests.
`web/serve.py` serves `mesh_mix_engine_bg.wasm.gz` with
`Content-Encoding: gzip` when the browser accepts it and revalidates the
Wasm on each load. A production static host should enable gzip or brotli for
`.wasm`; the uncompressed file is about 10.1 MB, the gzip copy about
3.8 MB.

Try the sample block or select any closed manifold STL.

### If the old Python message appears

This message came from the removed Python browser path:

> This browser milestone reconstructs solids of revolution made of planes and
> cylinders…

It is no longer in the source. If it appears, the tab is still running an old
cached page or an older deployment. Hard-refresh with **Ctrl+Shift+R**, close
old converter tabs, and check that the details line says **Rust/WASM engine**.
The module URLs carry `?v=31` so a reload picks up the new engine and Wasm. If a
hosted URL still shows the message, that host is serving an older commit.

## What the Rust engine does

1. Reads binary or ASCII STL (`ogeom::io::stl`), including the STL encoding
   quantum so recognition does not over-fit single-precision coordinates.
2. Runs the repair pipeline below when the mesh is open, has inconsistent
   winding, or cannot be recognised; if repair cannot close it, reports the
   remaining open and non-manifold edges instead of exporting a bad solid.
3. Calls `ogeom::algo::solid_from_mesh`, which:
   - welds repeated STL vertices;
   - merges coplanar triangles into planar faces;
   - recognises cylinders, cones, spheres and tori;
   - rebuilds extrusions and surfaces of revolution;
   - fits B-spline patches where no analytic surface fits.
4. Compares the result with the mesh both ways, checks its surface directions,
   classifies the mesh (clean, coarse or scan), and runs a finer second check
   when the first verdict is close to a limit. If the CAD result fails, it
   tries the exact faceted build.
5. Writes STEP, reads it back with the same kernel, and requires at least one
   solid.
6. Returns the STEP bytes and a JSON report with face counts by surface type,
   spans, volume, the judge verdict and repair/recognition statistics.
7. Runs in a Web Worker under a page-side deadline. The page can terminate a
   stuck conversion and keeps a healthy worker for the next file.

Supported browser input: one STL shell up to 1,000,000 triangles / 50 MB.
Exact analytic surfaces are produced where the mesh supports them; otherwise
the kernel fits a B-spline patch or leaves planar facets.

### WebGPU preview and preflight

`rust/mesh-mix-gpu` is a separate `wgpu` 30 crate, so the conversion worker
does not carry a graphics stack. It provides:

- a WGSL flat-shaded STL preview on a canvas, with drag orbit, wheel zoom and
  a reset button;
- a WGSL compute preflight over every triangle, returning triangle count,
  degenerate count, mesh surface area and signed mesh volume.

The add-on is about 0.23 MB of Wasm (0.10 MB gzip). On the 1,000,000-triangle
block the GPU preview plus preflight added about one second to the 2.4 s
conversion. The
preflight measures the raw STL mesh, not the reconstructed B-rep; the two
volumes differ slightly because the B-rep is exact while the mesh is faceted.

The preflight also checks whether every triangle's vertices sit on one sphere
and every non-degenerate normal points away from its centre. That gives the
engine a **sphere hint**. The engine verifies the hint itself, then builds an
exact sphere instead of running general recognition. A 327,680-triangle sphere
took 137.9 s through general recognition natively; in the browser with the GPU
hint it took **0.925 s** and produced a valid one-sphere STEP with volume
4.188790 mm³. Non-spheres fall through to the normal path.

If `navigator.gpu` is missing, the canvas is hidden and the page says so; the
Rust/WASM conversion still runs. The page grants `'wasm-unsafe-eval'` in its
Content-Security-Policy so the main-thread preview module can be instantiated.
WebGPU requires a secure context, which `127.0.0.1` and `localhost` satisfy.

### Exact primitive fast paths

Before general recognition, the engine checks whether the closed mesh is one
exact primitive. Each detector verifies the whole mesh and returns `None`
unless it is certain; a failed check falls through to the old path unchanged.

| Shape | Detector | Verified browser result |
|---|---|---|
| Sphere | GPU vertex/normal hint, engine verifies | 327,680 triangles: 0.925 s, one sphere, 4.188790 mm³ |
| Box | 8 corners, 12 triangles, 6 orthogonal planes | 0.03 s, six planes, 24,000 mm³ |
| Cylinder | axis/radius/cap fit with whole-mesh verification | 0.01 s, 2 planes + 1 cylinder, 6,283.185329 mm³ |
| Cone/frustum | cap circles, axis, conical surface verification | 0.01 s, 1 plane + 1 cone, 2,094.395110 mm³ |
| Torus | PCA axis, Gauss-Newton R/r fit, whole-mesh verification | 0.05 s, one torus, 3,789.928015 mm³ |
| Extrusion | two parallel caps, profile loop, exact prism | 0.008–0.04 s, 8 planes, 1,840 mm³ |
| Revolution | axis, meridian profile, exact full revolution | 0.01–0.03 s, 3 planes + 2 cylinders, 1,709.0264 mm³ |
| Loft | two parallel caps, affine profile, exact ruled loft | 0.7 s, 2 planes + 9 B-splines, 4,292.09 mm³ |

The box, cylinder, cone, torus, extrusion, revolution and loft paths are
tested axis-aligned and rotated/translated; the sphere is tested through the
GPU hint.
Every generated STEP is independently read back with native OCP. The JSON
report carries `fast_path` (`"sphere"`, `"box"`, `"cylinder"`, `"cone"`,
`"torus"`, `"extrusion"` or `"revolution"`); the UI says `exact … fast path`.

The checks are deliberately strict:

- box: exactly 12 triangles and 8 corners; chamfers, holes and extra
  tessellation are rejected;
- cylinder: flat caps and a whole-mesh radial/volume check; a regular 6+-sided
  prism can be geometrically indistinguishable from a coarse cylinder;
- cone: right circular cones/frustums only; coarse faceting and oblique cones
  fall back;
- torus: full ring tori only; horn/spindle, partial and noisy tori fall back;
- sphere: closed, outward-wound, all vertices on one radius;
- extrusion: one outer profile loop, two planar caps, no through-holes and no
  side wall subdivided between the caps;
- revolution: straight-segment meridian profiles only. A mixed widening and
  narrowing profile is deferred: `ogeom` currently emits negative cone
  half-angles that OCP cannot construct. The 50k wavy profile extracts to 112
  corners in ~0.25 s but takes the general path for this reason.

Extrusion and revolution fast paths are in place for their verified classes.
The wavy freeform revolution remains on the general path until the cone-angle
STEP-writer issue is fixed or the profile is split into positive-angle pieces.
A 400,000-triangle cylinder takes the exact cylinder path in **0.62 s native**
The 1,000,000-triangle block now takes the dense-box fast path:
recognition falls from 2.57 s to 0.29 s and the browser total from
5.4–6.0 s to 2.4 s. Its exact-box judge shortcut costs about 0.12 s.

### Phase 0 profiling

The native harness and full tables are in
[`rust/mesh-mix-engine/PROFILE.md`](../rust/mesh-mix-engine/PROFILE.md). It
splits `MeshRegions::find` from `MeshRegions::build` and compares the
`sweeps`, `patches` and `recognize` options.

Key results, one worker (the browser case):

| Fixture | `find` | `build` | What it means |
|---|---:|---:|---|
| 327,680-triangle sphere | 167.4 s | 2.1 s | 98.7% is finding one huge smooth region; `find` grows about `n^1.5` |
| 50,820-triangle wavy | 13.7 s | 14.3 s | half region finding, half face building |
| 4,096-triangle torus | 25.6 ms | 33.8 ms | small primitives are already at the noise floor |

Turning recognition off is not a workaround: wavy drops from 27.8 s to 0.88 s
but produces 12,392 planar faces instead of four analytic faces, and on the
torus it is slower than keeping recognition. The primitive fast paths avoid
the expensive region finding entirely for their shapes; the next targets are
dense single-region meshes and per-face build cost.

### Phase 2 coarse proxy: measured no-go

A prototype harness and full results are in
[`rust/mesh-mix-engine/PHASE2.md`](../rust/mesh-mix-engine/PHASE2.md). It
tested decimating first and running recognition on the proxy, with the intent
of refitting exact surfaces to the original vertices.

Result: **no-go for production** with the current public kernel APIs.

- At reductions that save real time, surface types are lost: wavy at 20k
  becomes 11,668 planes; the 20k/50k sphere becomes 19,891/49,525 planes.
- At reductions that preserve all four wavy surfaces, the proxy is equal to or
  slower than full recognition. A 100k sphere proxy took 164.8 s against
  133.7 s full.
- B-rep volume errors reached **33.1%** on a stepped fixture and **10.2%** on
  a flange, even though the proxy mesh volume was close and no fallback was
  reported.
- The public APIs expose proxy vertex/region labels but no original-triangle
  to proxy-triangle or face-to-region map, and no region-seeded build entry
  point. The dominant cost, `MeshRegions::find`, must still run on the
  original mesh.

The prototype binary is retained for future kernel work. Production should
target the existing region finder/build path, or add the kernel APIs listed in
`PHASE2.md`, rather than wiring this proxy into the converter.

### Phase 3 native-quality judge

The Rust engine now ports the native `fidelity.judge`. The full report is in
[`rust/mesh-mix-engine/PHASE3.md`](../rust/mesh-mix-engine/PHASE3.md).

Every conversion is sampled both ways against the mesh. Shape points are
evaluated on the face's own `(u, v)` surface, not on the chordal triangles, so
a coarse revolution profile cannot hide a gap. A mesh point over the limit is
measured again on the trimmed faces with `ogeom::algo::PointDistance`. The
judge reports `within`, `within2`, `p99`, `max`, `wrong_way`, `mesh_kind`,
`certainty`, `local_max` and `rechecked`; when certainty is low it repeats on
a finer shape with three times the points.

On the same STL/STEP pairs the Rust and native judges agreed on `ok`,
`within`, `within2`, `mesh_kind`, `certainty` and the recheck decision for the
box, cylinder, 327k sphere, wavy revolution, stepped revolution, flanged
bushing, plate and coarse plate. The Rust judge was 0.04–3.8 s against
3.3–14.0 s native. The wavy wall takes 9.2–10.1 s to judge in the browser.

The browser status now says `File checked: …% of the surface is within … mm`
or `Warning: …`. If the CAD verdict fails, the converter retries with
`recognize:false`, the mesh's exact faceted surface, and keeps it only when
its verdict passes. The report carries `"method": "cad" | "faceted"` and
`"fallback": "faceted" | null`.

Per-face faults are now reported (`face_off`, `face_poor`, `face_words`).
A 0.6 mm bump on a box face is named by the same 100 mm² planar top face in
both judges. The exact faceted build is the valid fallback: when it builds it
follows the mesh by construction, so a separate two-version selector is not
needed. The noise/deflection filters are close to native but not identical.
Scan classification is verified on a noisy sphere (both judges choose
`scan`, recheck and pass); a full 382k-triangle scan conversion is still too
slow and did not finish in 30 minutes. The 1,000,000-triangle block judge uses
an exact-box check and costs about 0.12 s; the browser block takes 2.4 s

### Phase 4 complex CAD geometry

The full baseline and workstream results are in
[`rust/mesh-mix-engine/PHASE4.md`](../rust/mesh-mix-engine/PHASE4.md),
[`ROUNDS.md`](../rust/mesh-mix-engine/ROUNDS.md),
[`SWEEP.md`](../rust/mesh-mix-engine/SWEEP.md),
[`ENCLOSURE.md`](../rust/mesh-mix-engine/ENCLOSURE.md) and
[`PERF.md`](../rust/mesh-mix-engine/PERF.md).

- **Loft fast path:** `cad_tapered_boss` now takes `fast_path: "loft"`:
  **11 faces** (2 planes + 9 B-splines), **4,292.09 mm³** against native
  **4,289.59** (+0.06%), both judges pass, OCP valid, **0.7 s**. The same
  detector accepts one central circular bore: `cad_bevel_gear` is **12
  faces** (2 plane + 9 B-spline + 1 bore cylinder), **6,507.28 mm³**,
  judge/OCP valid, **4.9 s** instead of a timeout. Non-circular, off-axis and
  multiple holes fall back.
- **Enclosure:** repaired correctly to **52 faces** and native volume; both
  judges and OCP pass.
- **Complex verifier:** `web/tests/parity_cad.py` compares native/Rust face
  counts, surface types, volume, OCP and both judges across the CAD suite;
  `web/tests/browser-cad-complex.js` covers the browser.
- **Fillet rounds:** the production blend candidate now reaches native
  **44 faces** for `cad_bracket_fillets` (8 plane, 20 cylinder, 10 sphere,
  4 torus, 2 B-spline), 23,454.52 mm³, both judges and OCP pass. It uses
  public region union + patch fitting with a volume gate; the deeper kernel
  changes in `ROUNDS.md` remain the general fix.
- **Swept fillets:** the generic detector in `src/shapes/tube.rs` reads the
  plate frame, boss/bore radii, span and joint radius from the mesh and builds
  the tube in **13 faces** (native 16), 9,728.053 mm³, both judges and OCP
  pass, 0.8 s. The cam is also solved by `src/shapes/cam.rs`: **4 faces**
  (2 plane + 2 B-spline), **7,559.523 mm³** against native 7,568.0 (−0.11%),
  both judges and OCP valid, **4.9 s native** and **8.8 s in the browser**
  against the 289 s native baseline.
  The quarter-round is a true pipe-shell sweep along the rim's offset spine.
  OpenCASCADE's fixed-order rule misreads the periodic caps at 7,330.35 mm³;
  the adaptive rule used by the native pipeline reads 7,559.44 mm³.

Every complex-suite row now passes. The bevel gear has no native face count
because native times out; the cam's fixed-order OCP volume caveat matches
the bevel's and does not affect either judge.

### Mesh repair

Before recognition, a shape that is open or cannot be recognised goes through
the repair pipeline:

1. Remove zero-area triangles, true duplicates and zero-thickness pairs.
2. Repair winding: turn triangles to agree with their neighbours and each
   closed piece to face outward.
3. Weld repeated/cracked vertices. A triangle soup (about three vertices per
   triangle) gets a global weld at the smallest tested tolerance that closes
   most edges; a normal mesh keeps its shared vertices.
4. Split pinched vertices into manifold fans.
5. Stitch border cracks and T-junctions, widening the reach in steps up to
   0.2% of the diagonal, and reseal narrow loops. A T-junction where a vertex
   sits on a neighbour's long edge is split at that vertex.
6. Fill open rims. Small rims get a curved patch; a large opening gets a flat,
   unrefined patch as a last resort (counted as `large_holes_filled`, because
   that surface is an estimate). Rims that `ogeom` refuses because they touch
   an edge another face owns are fanned shut from a rim vertex instead.
7. On a closed mesh of up to 250,000 triangles, detect exact
   self-intersections and resolve them into an embedded union.

The JSON report carries `repair.holes_filled`, `large_holes_filled`,
`holes_unfilled`, `degenerate_removed`, `duplicate_removed`,
`windings_flipped`, `vertices_welded`, `border_stitched`, `cracks_sealed`,
`open_edges`, `non_manifold_edges`, `self_intersections_found` and
`self_intersections_resolved`; the UI says `Repaired: …`. `shape_hint` says
whether the GPU sphere hint was used. It also reports per-stage `timings` and
the worker sends progress (`reading STL`,
`recognising surfaces`, `repairing mesh`, `measuring volume`, `writing STEP`,
`checking STEP`) to the status line.

Verified repair cases:

| Input | Repair | Result |
|---|---|---|
| Block with one facet removed, 11 triangles | 1 hole filled | 6 planes, 40 × 30 × 20, 24,000 mm³ |
| Block with a duplicate facet | 1 duplicate removed | 6 planes, 24,000 mm³ |
| Block with a zero-area facet | degenerate dropped | 6 planes, 24,000 mm³ |
| Block as a jittered triangle soup | global weld + border stitch | 6 planes, 40.000 × 30.001 × 20.002, 24,000.08 mm³ |
| Block with one T-junction | 1 crack stitched | 6 planes, 24,000 mm³ |
| Block with a dangling fin | 1 dangling triangle removed | 6 planes, 24,000 mm³ |
| Flanged bushing with 60 T-junctions | 60 cracks stitched | valid solid, 3 planes + 3 cylinders + 1 extrusion, 6,308.44 mm³ |
| Icosphere with 86 triangular holes | 86 holes filled | 1 sphere, 4.188790 mm³ |
| Two overlapping 20 mm cubes | 18 crossings resolved | 12 planes, 30 × 30 × 30, 15,000 mm³ (union) |

## Measured results

Chrome 158.0.8127.108 on Windows, Rust 1.100.1, `ogeom` 0.23.5. Browser times
include the Rust/Wasm worker; native times are the `mm-convert` release binary.

| Input | Browser result | Independent native STEP check | Browser time |
|---|---|---|---:|
| 40 × 30 × 20 block, 12 triangles | 1 solid, 6 planes | valid; 40 × 30 × 20; 24,000 mm³ | 0.03 s (box fast path) |
| Flanged bushing, 1,260 triangles | 1 solid, 3 planes + 3 cylinders | valid; radii 5/12/17 mm; 34 × 34 × 12; 6,308.318061 mm³ | 0.93 s |
| Dimension-varied bushing, X axis, translated | 1 solid, 3 planes + 3 cylinders | valid; radii 4/9/13 mm; 10 × 26 × 26; 2,871.412791 mm³ | 0.21 s |
| Cone frustum, 1,052 triangles | 1 solid, 2 planes + 1 cone | valid; 16 × 16 × 12; 1,218.937950 mm³ | 0.52 s (cone fast path) |
| Torus, 22,050 triangles | 1 solid, 1 torus | valid; 32 × 32 × 8; 3,789.928093 mm³ | 0.32 s (torus fast path) |
| Sphere, 5,618 triangles | 1 solid, 1 sphere | valid; 20 × 20 × 20; 4,188.790205 mm³ | 0.06 s (sphere hint) |
| Sphere, 327,680 triangles + GPU hint | 1 solid, 1 sphere | valid; 2 × 2 × 2; 4.188790 mm³ | 0.925 s (137.9 s native without hint) |
| 1,000,000-triangle block | 1 solid, 6 planes | valid; 40 × 30 × 20; 24,000 mm³ | 2.4 s (dense-box fast path) |
| Torus, 2,560 triangles (reported-file scale) | 1 solid, 1 torus | valid; 32 × 32 × 8; 3,789.928036 mm³ | 0.1 s (torus fast path) |
| Wavy freeform wall, 50,820 triangles | 4 faces: 2 planes + 1 cylinder + 1 freeform | valid; 23 × 23 × 12; 3,473.06 mm³ | 118–120 s browser, 20.6 s + 4.2 s judge native |

The conversion Wasm module is about 10.10 MB (uncompressed, after wasm-opt; about
3.77 MB gzip, after linking the prism/revolution/loft builders and the judge) and is built from `ogeom` and its dependencies.
The optional WebGPU preview module is about 0.23 MB (0.10 MB gzip). The Rust engine does not use the 350+ MB Pyodide/OCP.wasm heap.

### Large files and stage timings

The browser deadline scales with the estimated triangle count: 2 minutes plus
0.9 s per 1,000 triangles, capped at 20 minutes. The status line names the
current stage, and the JSON `timings` say where the time went. That is enough
to distinguish a slow STL read from slow recognition; a timeout also reports
the last stage reached.

Measured on the freeform wavy wall:

| Size | Read | Recognition | Volume | Write | Read-back | Total |
|---|---:|---:|---:|---:|---:|---:|
| 50,820 triangles, native | 0.03 s | 19.5 s | 0.39 s | 0.002 s | 0.05 s | 20.0 s |
| 152,460 triangles, browser | 0.13 s | 160.1 s | 3.5 s | 0.01 s | 0.21 s | 164.6 s |
| 1,000,000-triangle block, native | 0.53 s | 0.29 s | 0.001 s | 0.0003 s | 0.002 s | 0.94 s (0.11 s judge) |
| 327,680-triangle sphere, browser + GPU hint | 0.28 s | 0.047 s | 0.004 s | 0.003 s | 0.023 s | 0.36 s |

Recognition (`ogeom::algo::solid_from_mesh`) is the dominant cost on freeform
meshes: 97% of the 50k wavy wall and 97% of the 152k browser run. STL loading,
STEP writing and read-back are together under 1%.

**WebGPU is not a drop-in fix for that stage.** `solid_from_mesh` is a
sequential B-rep/topology pipeline: region segmentation, surface fitting, face
and edge construction, and tolerance checking. It cannot be moved to a compute
shader without rewriting the kernel. The GPU-friendly parts here (per-vertex
welding, normals, candidate pairs) are a few percent of the time, and uploading
and reading back a 50 MB mesh would add its own cost. A usable WebGPU path
would need a separate algorithm, a CPU fallback for browsers without WebGPU,
and a much larger validation suite. The next speed work should target freeform
recognition itself, or offer an explicitly labelled fast faceted mode, rather
than putting the existing kernel on the GPU. The one GPU shape classifier that
does pay off is the sphere hint described above; it bypasses general
recognition only when the mesh verifies as a single sphere.

## Reproduce verification

Generate the fixtures with Python 3.14 and native OCP:

```powershell
.\web\runtime\native\Scripts\python.exe web/tests/flanged_bushing.py make output/playwright/flanged-bushing.stl
.\web\runtime\native\Scripts\python.exe web/tests/revolved_bushing.py make output/playwright/revolved-variant.stl
.\web\runtime\native\Scripts\python.exe web/tests/curved_shapes.py make cone output/playwright/cone.stl
.\web\runtime\native\Scripts\python.exe web/tests/curved_shapes.py make torus output/playwright/torus.stl
.\web\runtime\native\Scripts\python.exe web/tests/curved_shapes.py make sphere output/playwright/sphere.stl
.\web\runtime\native\Scripts\python.exe web/tests/make_dense_block.py output/playwright/dense-block.stl
.\web\runtime\native\Scripts\python.exe web/tests/make_broken.py
.\web\runtime\native\Scripts\python.exe web/tests/make_user_scale.py
.\web\runtime\native\Scripts\python.exe web/tests/make_primitives.py
.\web\runtime\native\Scripts\python.exe web/tests/make_extrusion_revolution.py
.\web\runtime\native\Scripts\python.exe web/tests/make_face_fault.py
.\web\runtime\native\Scripts\python.exe tests/make_models.py cad
.\web\runtime\native\Scripts\python.exe tests/make_models.py sweeps
.\web\runtime\native\Scripts\python.exe web/tests/make_noisy_scan.py tests/models/cad_sphere.stl output/playwright/scan-noisy-sphere.stl
```

With the static server running:

```powershell
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-rust open http://127.0.0.1:8765/web/ --browser=chrome
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-rust run-code --filename web/tests/browser-rust-all.js
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-rust run-code --filename web/tests/browser-gpu.js
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-rust run-code --filename web/tests/browser-gpu-sphere.js
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-rust run-code --filename web/tests/browser-primitives.js
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-rust run-code --filename web/tests/browser-sweeps.js
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-rust run-code --filename web/tests/browser-cad-complex.js
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-rust run-code --filename web/tests/browser-bracket.js
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-rust run-code --filename web/tests/browser-judge.js
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-rust run-code --filename web/tests/browser-judge-wavy.js
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-rust run-code --filename web/tests/browser-gpu-fallback.js
```

The acceptance tests are:

- `browser-flow.js` — sample, translated block, invalid inputs, ASCII picker.
- `browser-curved.js` — bushing and rotated/translated variant, planar sample.
- `browser-any.js` — cone and torus must be analytic, not faceted.
- `browser-dense.js` — 1,000,000-triangle block.
- `browser-gpu.js` — WebGPU preview and compute preflight on the sample and
  flanged bushing; verifies the mesh volume and interaction.
- `browser-gpu-sphere.js` — GPU normal/vertex preflight recognizes a sphere and
  the engine uses the exact-sphere fast path.
- `browser-primitives.js` — box, cylinder, cone and torus, axis-aligned and
  rotated; each must report its exact `fast_path` and produce a solid.
- `browser-sweeps.js` — L-shaped extrusion and stepped revolution, axis-aligned
  and rotated; each must report its exact `fast_path` and produce a solid.
- `browser-cad-complex.js` — gear, plate, mixed boolean, chamfered cross holes,
  tapered loft, bracket fillet network, bevel gear, tube and cam; each must
  pass the judge, stay at or below the expected face count and produce a STEP
  for OCP.
- `browser-bracket.js` — the slow blend-patch bracket case; 44 faces, judge
  pass, STEP for OCP.
- `browser-judge.js` — block, flanged bushing and coarse plate must pass the
  judge, report the expected `mesh_kind`, and show `File checked`.
- `browser-judge-wavy.js` — the 50,820-triangle wavy wall must pass the judge
  and stay within the stated tolerance.
- `browser-gpu-fallback.js` — hides the GPU preview and still converts when
  `navigator.gpu` is unavailable.
- `browser-repair.js` — open, duplicate, degenerate, shattered, fin,
  T-junction and self-intersecting blocks; the repaired STEPs are checked
  independently.
- `browser-user-scale.js` — a 2,560-triangle torus, the scale of the reported
  2,477-triangle file; it must be one analytic torus, not the old Python
  plane/cylinder refusal.
- `browser-rust-recovery.js` — 1 ms deadline, cancellation, and a normal job
  afterwards in the same tab.
- `browser-rust-all.js` — engine-only run over block/bushing/variant/cone/
  torus/sphere through `rust-engine.html`.

Independent native checks:

```powershell
.\web\runtime\native\Scripts\python.exe web/tests/verify_step.py output/playwright
.\web\runtime\native\Scripts\python.exe web/tests/verify_step.py output/playwright dense-block.step
.\web\runtime\native\Scripts\python.exe web/tests/flanged_bushing.py verify output/playwright/browser-flanged-bushing.step
.\web\runtime\native\Scripts\python.exe web/tests/revolved_bushing.py verify output/playwright/browser-revolved-variant.step
.\web\runtime\native\Scripts\python.exe web/tests/verify_rust_shapes.py output/playwright/browser-any-cone.step cone
.\web\runtime\native\Scripts\python.exe web/tests/verify_rust_shapes.py output/playwright/browser-any-torus.step torus
.\web\runtime\native\Scripts\python.exe web/tests/verify_repair.py output/playwright/browser-open.step open
.\web\runtime\native\Scripts\python.exe web/tests/verify_repair.py output/playwright/browser-shattered.step shattered
.\web\runtime\native\Scripts\python.exe web/tests/verify_repair.py output/playwright/browser-fin.step fin
.\web\runtime\native\Scripts\python.exe web/tests/verify_repair.py output/playwright/browser-tjunction.step tjunction
.\web\runtime\native\Scripts\python.exe web/tests/verify_repair.py output/playwright/browser-selfint.step selfint
.\web\runtime\native\Scripts\python.exe web/tests/verify_primitives.py output/playwright/browser-box-primitive.step box
.\web\runtime\native\Scripts\python.exe web/tests/verify_primitives.py output/playwright/browser-cylinder-primitive.step cylinder
.\web\runtime\native\Scripts\python.exe web/tests/verify_primitives.py output/playwright/browser-cone-primitive.step cone
.\web\runtime\native\Scripts\python.exe web/tests/verify_primitives.py output/playwright/browser-torus-primitive.step torus
.\web\runtime\native\Scripts\python.exe web/tests/verify_sweeps.py output/playwright/browser-extrusion-l.step extrusion
.\web\runtime\native\Scripts\python.exe web/tests/verify_sweeps.py output/playwright/browser-revolution-stepped.step revolution
.\web\runtime\native\Scripts\python.exe web/tests/verify_rust_shapes.py output/playwright/browser-torus-2560.step torus
.\web\runtime\native\Scripts\python.exe web/tests/verify_valid_solid.py output/playwright/browser-tjunction.step output/playwright/browser-fin.step
.\web\runtime\native\Scripts\python.exe web/tests/verify_valid_solid.py output/playwright/browser-judge-block.step output/playwright/browser-judge-flanged-bushing.step output/playwright/browser-judge-cad_plate_holes_coarse.step output/playwright/browser-judge-wavy.step
.\web\runtime\native\Scripts\python.exe web/tests/native_judge.py output/playwright/wavy.stl output/playwright/browser-judge-wavy.step
.\web\runtime\native\Scripts\python.exe web/tests/parity_judge.py output/playwright/wavy.stl output/playwright/browser-judge-wavy.step tests/models/cad_plate_holes_coarse.stl output/playwright/rust-cad_plate_holes_coarse.step
.\web\runtime\native\Scripts\python.exe web/tests/parity_judge.py output/playwright/box-primitive.stl output/playwright/face-fault.step
.\web\runtime\native\Scripts\python.exe web/tests/parity_judge.py output/playwright/scan-noisy-sphere.stl output/playwright/cad_sphere.step
.\web\runtime\native\Scripts\python.exe web/tests/verify_valid_solid.py output/playwright/browser-cad-cad_tapered_boss.step output/playwright/browser-cad-cad_gear.step output/playwright/browser-cad-cad_plate_holes.step
.\web\runtime\native\Scripts\python.exe web/tests/verify_enclosure.py
.\web\runtime\native\Scripts\python.exe web/tests/parity_cad.py --only-cached --native-judge-timeout 120
```

Rust tests:

```powershell
cargo test --release --manifest-path rust/mesh-mix-engine/Cargo.toml
```

The Python engine tests still cover Desktop Auto:

```powershell
.\web\runtime\native\Scripts\python.exe -E -s -m pytest -q tests/engine/test_engine_reading.py tests/engine/test_prism.py
```

## Desktop Auto reference

```powershell
.\web\runtime\native\Scripts\python.exe web/serve.py
```

Open <http://127.0.0.1:8765/web/> and choose **Desktop Auto**. It runs the
native merged Auto engine and remains the full-feature path.

Desktop Auto verification:

```powershell
.\web\runtime\native\Scripts\python.exe web/tests/flanged_bushing.py make output/playwright/flanged-bushing.stl
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-desktop open http://127.0.0.1:8766/web/ --browser=chrome
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-desktop run-code --filename web/tests/browser-desktop.js
.\web\runtime\native\Scripts\python.exe web/tests/flanged_bushing.py verify output/playwright/desktop-flanged-bushing.step
```

## What is still missing

The Rust engine is a working vertical slice, not full desktop parity yet.

- **Mesh repair is conservative**: small holes, duplicate/degenerate triangles
  and self-intersections are repaired, but large missing sides, noisy scans,
  internal walls, non-manifold T-junctions and overlaps above 250,000
  triangles are left open/counted or refused. The desktop mesh check is still
  broader than this pipeline.
- **Formats**: STL only in the UI. `ogeom` can read OBJ, PLY, 3MF and glTF;
  those importers are not wired into the app, and 3MF slicer-project semantics
  (modifiers, supports, plates, split parts) are not implemented.
- **Smooth preset**: no quad remesh, Catmull-Clark or smooth patch pipeline.
  `ogeom` fits B-spline patches, but not the desktop’s Instant Meshes path.
- **Feature recognition**: `ogeom` recognises general surfaces and sweeps, and
  ruled-loft, plate/boss, bracket blend and rounded-top prism fast paths now
  handle their verified classes exactly. It does not yet recover the desktop's
  thread, screw, gear and design-intent rules. See `PHASE4.md` and
  `ROUNDS.md`/`SWEEP.md`.
- **Fidelity/judge**: the two-way distance, normal, mesh-kind, certainty,
  second-check, per-face fault and faceted-fallback gate are now in place
  (`PHASE3.md`). The exact facets are the valid fallback, so there is no
  separate two-version selector; the noise/deflection filters are close to,
  but not identical to, the native ones. Scan classification is verified;
  full scan conversion still needs a faster recognition path.
- **UI**: the WebGPU STL preview, stage progress, `File checked` verdict and
  face warning are in place; there is no STEP preview, face colouring, or
  separate per-fault panel yet.
- **Multi-body and 3MF projects**: `ogeom` can return a compound for disjoint
  pieces, but the UI and report are written for one solid.
- **Large freeform meshes are single-threaded**: the 50,820-triangle wavy
  wall took 106 s in the browser (19 s recognition + 9 s judge natively).
  Single sphere, box, cylinder, cone and torus meshes now bypass general
  recognition; multi-feature CAD parts and freeform scans still need a
  larger deadline or a future coarse-proxy/decimation step.

Extrusion, revolution and ruled-loft fast paths are now in place for their
verified classes, as are the bracket blend, plate/boss tube and rounded-top
cam detectors. The next implementation steps are: the kernel blend-patch
and region-union work from `ROUNDS.md` for general fillet networks, the
Smooth
candidate and preset/quality controls, faster scan recognition, the wavy
mixed-slope revolution (the negative cone half-angle writer issue), faster
`MeshRegions::find` and per-face build for multi-feature/freeform meshes,
OBJ/PLY/3MF input, and thread/gear/design-intent recognition. The coarse-proxy
route was measured and rejected for now; see `PHASE2.md`. Mesh repair is in
place for the common local defects.

## License

The Rust engine depends on `ogeom`, which is LGPL-2.1-only and a derivative
work of Open CASCADE Technology. The app is AGPL-3.0. See
[THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md), [NOTICE.md](../NOTICE.md)
and [LICENSE](../LICENSE).
