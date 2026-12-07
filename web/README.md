# Mesh Mix-S2C in the browser

The web UI has two execution modes:

- **Desktop Auto** sends the STL over loopback to `web/serve.py`, which runs
  the native merged Auto engine. It handles the full engine and is the
  reference result, but it needs a Python server on the same machine.
- **Browser (this device)** runs entirely in Chrome. It has two paths:
  - the existing **planar** path for closed shells with six planar faces;
  - the **guarded curved** path. It first reconstructs exact planes and
    cylinders for a solid of revolution (the flanged bushing class). If the
    mesh has other surfaces (a cone, sphere, torus, freeform or tilted
    plane), it uses the main app's universal faceted fallback: a valid STEP
    made of planar facets, still derived entirely from the uploaded STL.
    The BREP is meshed in a disposable Web Worker under a page-side deadline.

Nothing in the browser mode sends model data over the network. The page and
the workers read the application, the pinned Pyodide/OCP.wasm runtime and the
engine sources from the static server with GET requests. A Desktop Auto STEP
file is never reused for a browser-candidate download.

## What the browser curved path supports

- One closed, manifold, connected STL shell (analytic revolved up to 100,000
  triangles; faceted fallback up to 30,000; ASCII STL up to 2 MiB).
- A solid of revolution whose faces are **planes and cylinders**. The axis,
  each cylinder radius and each plane height are measured from the STL; no
  fixture dimensions are compiled into the converter.
- **Any other closed surface** up to 30,000 triangles through the faceted
  fallback. This is the same `mmm.faceted.build_faceted_shell` the desktop
  pipeline uses when no analytic fit is kept: cones, spheres, tori, freeform
  patches and tilted planes become valid planar-faceted STEP solids. They are
  not analytic CAD surfaces, and the UI says **Faceted fallback**.
- Rotated and translated parts. The axis may be any direction, and the part
  may sit far from the origin.
- STEP AP214 with exact planar and cylindrical faces for the analytic path,
  or planar facets for the universal path.

The faceted fallback is capped at 30,000 triangles (about 15,000 faces) so a
browser job stays within its build deadline. The analytic revolved path
accepts up to 100,000 triangles. The six-plane path still accepts binary STL
up to 1,000,000 triangles (50 MB) and ASCII STL up to 2 MiB. Multiple
shells/bodies, non-manifold meshes and open surfaces are still refused.

### Analytic revolved vs faceted fallback

The browser tries the small analytic reconstruction first because it gives the
few editable faces the desktop app aims for: three planes and three cylinders
for the flanged bushing. When the mesh is not a plane/cylinder solid of
revolution, `web/curved.py` calls the main app's faceted builder with no region
limit. That always produces a valid closed STEP for a closed manifold STL, but
every surface is a flat facet. This is the same trade-off the desktop pipeline
makes when nothing analytic fits: a valid STEP rather than no STEP. The status
message names the mode, and the faceted result says so explicitly.

## The guarded meshing contract

The desktop guard writes an exact binary BREP, meshes it in a watched child
process, and then repeats the same call in the main process. The browser has
no child processes; separate Web Workers have separate Wasm instances, so a
shape handle from one worker means nothing in another. The browser guard
therefore keeps the replayable state in the page and moves plain data:

1. **Replayable state outside the worker.** The page keeps the STL bytes and
   the BREP snapshot returned by the reconstruction worker. The BREP is
   written with `BinTools.Write_s`; every attempt receives a copy, so a
   terminated worker cannot consume the only copy.
2. **Attempt identity.** Every job carries a `jobId`, and every attempt an
   `attemptId`. A late answer with an old identity is ignored. Cancellation
   rejects the pending attempt and terminates its worker without a retry.
3. **Deadlines in the page.** Loading the runtime is excluded from the
   meshing deadline; the worker posts `ready` and the page starts the timer
   then. A synchronous Wasm call can only be stopped by terminating the
   worker, so the page does exactly that.
4. **Fallback order.** The whole shape is tried at 0.05 mm and 0.3 rad. On a
   timeout, kernel failure or an unmeshed face, the worker is replaced and
   the shape is tried face by face: requested settings first, then without
   `ControlSurfaceDeflection`, then coarser by 4x up to five times. Faces
   that still fail are reported as unmeshed. User cancellation ends the job
   without any automatic retry.
5. **The representation the caller reads.** The mesh worker returns a compact
   per-face container: float64 node coordinates, int32 triangle indices, the
   face index in `TopExp_Explorer` order, the deflection used, and the status
   (`ok`, `coarse`, `unmeshed`). The fidelity check consumes that container;
   it never needs a shape handle from the worker that meshed it.
6. **One active meshing job.** A timed-out or failed worker is terminated
   before the next one starts. A healthy worker is kept idle between jobs so
   a warm conversion does not reload Pyodide and OCP.wasm. The planar worker
   is also kept after a curved fallback, which makes the next file's
   six-plane check cheap.

Default deadlines (in `web/guard.js`): build 180 s, whole-shape mesh 180 s,
per-face mesh 20 s, fidelity 120 s. Tests override them with
`window.meshMixGuardConfig`. These are page-side wall-clock deadlines. The
native guard can also watch child CPU and resident memory; the browser has no
such API, so the browser policy is deadline plus worker termination. The
reported Wasm heap is the worker's linear memory (`HEAPU8.byteLength`), kept
separate from total browser memory.

### Why the shipped OCP.wasm, not a second CAD kernel

A probe (`web/tests/probe.py`, run in Chrome by `browser-probe.js`) established
the contract before the guard was written:

- `BinTools.Write_s`/`Read_s` round-tripped a six-face revolved BREP, with the
  same six faces and the same per-face signatures in the same order.
- `BRep_Tool.Triangulation_s` returned float64 nodes and the same triangle
  indices after the round trip; the maximum radial node error was 3.6e-15 mm.
- The same round trip and face order held with the part translated to
  `(1e6, -1e6, 1e6)` mm.
- `IMeshTools_Parameters.ControlSurfaceDeflection = False` ran and still
  returned triangulation.
- `BRepCheck_Wire.SelfIntersect` ran in the browser worker.

Because the shipped runtime already delivers triangulation, stable face
identity, the relaxed-control retry and the wire check, no second CAD kernel
was added. In particular `@moket/occt-wasm` was not added: its Float32 vertex
output and its different face traversal would need an extra identity and
precision layer for no demonstrated benefit here.

## Run locally

### Browser-only (static server)

With Python 3 and Chrome installed, from the repository root:

```powershell
New-Item -ItemType Directory -Force output/playwright | Out-Null
python web/setup_runtime.py
python -m http.server 8765 --bind 127.0.0.1
```

The one-time setup downloads about 51 MiB into `web/runtime/` (git-ignored).
Open [the converter](http://127.0.0.1:8765/web/). Select **Browser (this
device)** if the Desktop Auto option is visible; a page served by the plain
static server has no `/api/engine` and uses the browser paths automatically.

The fixture and verification commands use Python 3.14 with native OCP. This
checkout already has such an environment at
`web/runtime/native/Scripts/python.exe` (CPython 3.14.7, cadquery-ocp
8.0.1.1). Substitute `python` below with that path if your system Python does
not have OCP.

### Desktop Auto reference

```powershell
.\web\runtime\native\Scripts\python.exe web/serve.py
```

Open [the converter](http://127.0.0.1:8765/web/). **Desktop Auto** is the
default. It accepts STL up to 50 MB and runs one job at a time through the
native merged Auto engine. Do not run the Desktop Auto launcher and a static
server on the same port; a browser-only acceptance run must not have
`/api/convert` available.

## Reproduce verification

### Curved browser conversion

```powershell
.\web\runtime\native\Scripts\python.exe web/tests/flanged_bushing.py make output/playwright/flanged-bushing.stl
.\web\runtime\native\Scripts\python.exe web/tests/revolved_bushing.py make output/playwright/revolved-variant.stl

npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-final open http://127.0.0.1:8765/web/ --browser=chrome
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-final run-code --filename web/tests/browser-curved.js

.\web\runtime\native\Scripts\python.exe web/tests/flanged_bushing.py verify output/playwright/browser-flanged-bushing.step
.\web\runtime\native\Scripts\python.exe web/tests/revolved_bushing.py verify output/playwright/browser-revolved-variant.step
```

### Any closed surface: faceted fallback

```powershell
.\web\runtime\native\Scripts\python.exe web/tests/curved_shapes.py make cone output/playwright/cone.stl
.\web\runtime\native\Scripts\python.exe web/tests/curved_shapes.py make torus output/playwright/torus.stl

npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-any open http://127.0.0.1:8765/web/ --browser=chrome
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-any run-code --filename web/tests/browser-any.js

.\web\runtime\native\Scripts\python.exe web/tests/curved_shapes.py verify output/playwright/browser-any-cone.step output/playwright/cone.stl
.\web\runtime\native\Scripts\python.exe web/tests/curved_shapes.py verify output/playwright/browser-any-torus.step output/playwright/torus.stl
```

`browser-any.js` converts a cone and a 22,050-triangle torus, checks that the
UI names the faceted fallback, and allows only loopback GET requests. The
native verifier accepts the STEP by solid validity, volume against the STL and
extents; it does not require analytic surface types.

`browser-curved.js` allows only loopback GET requests. It fails if model data
is posted or `/api/convert` is used. It downloads the bushing and the
dimension-varied, X-axis, translated variant, then converts the sample block
through the planar path in the same tab.

### Guard, recovery and cancellation

```powershell
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-guard open http://127.0.0.1:8765/web/ --browser=chrome
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-guard run-code --filename web/tests/browser-guard.js

npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-recovery open http://127.0.0.1:8765/web/ --browser=chrome
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-recovery run-code --filename web/tests/browser-recovery.js

npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-cancel open http://127.0.0.1:8765/web/ --browser=chrome
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-cancel run-code --filename web/tests/browser-cancel.js
```

`browser-guard.js` runs a normal job, a forced per-face fallback (one face
coarse, one unmeshed), a stuck mesh call with a 1.5 s deadline, a controlled
worker failure, a user cancellation, and two concurrent jobs. Each failure is
followed by a normal job in the same page. `browser-recovery.js` checks the
same recovery through the actual UI and checks that the degraded status names
the coarse/unmeshed faces. `browser-cancel.js` checks the Cancel button and a
normal job afterwards.

The heap figures in the results table are reproduced with:

```powershell
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-memory open http://127.0.0.1:8765/web/ --browser=chrome
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-memory run-code --filename web/tests/browser-memory.js
```

### Engineering probe

```powershell
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-probe open http://127.0.0.1:8765/web/tests/probe.html --browser=chrome
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-probe run-code --filename web/tests/browser-probe.js
```

### Planar baseline and one-million-triangle block

```powershell
.\web\runtime\native\Scripts\python.exe web/tests/make_dense_block.py output/playwright/dense-block.stl
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-final open http://127.0.0.1:8765/web/ --browser=chrome
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-final run-code --filename web/tests/browser-flow.js

npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-scale open http://127.0.0.1:8765/web/ --browser=chrome
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-scale run-code --filename web/tests/browser-dense.js

.\web\runtime\native\Scripts\python.exe web/tests/verify_step.py output/playwright
.\web\runtime\native\Scripts\python.exe web/tests/verify_step.py output/playwright dense-block.step
```

### Desktop Auto regression

```powershell
.\web\runtime\native\Scripts\python.exe web/tests/flanged_bushing.py make output/playwright/flanged-bushing.stl
# with web/serve.py running on 8766, beside the static server on 8765:
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-desktop open http://127.0.0.1:8766/web/ --browser=chrome
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-desktop run-code --filename web/tests/browser-desktop.js
.\web\runtime\native\Scripts\python.exe web/tests/flanged_bushing.py verify output/playwright/desktop-flanged-bushing.step
```

### Engine tests

```powershell
.\web\runtime\native\Scripts\python.exe -E -s -m pytest -q tests/engine/test_engine_reading.py tests/engine/test_prism.py
```

## Verified results

Chrome 158.0.8127.108 on Windows, Playwright CLI 0.1.25, 2026-12-07.
Native read-back used CPython 3.14.7 and cadquery-ocp 8.0.1.1. "Cold" is the
first curved conversion in a fresh tab, including the planar pre-check and the
CAD runtime load; "warm" is the next curved conversion in the same tab.

| Input | Mode | Result | Independent STEP check | Elapsed | Wasm heap |
|---|---|---|---|---:|---:|
| Flanged bushing, 1,260 triangles | browser guarded curved | 6 faces: 3 planes, 3 cylinders | valid solid; radii 5/12/17 mm; spans 34.000002 × 34.000002 × 12; 6,308.318407 mm³ (2008π) | 23.3 s cold, 2.86 s warm | 374 MB after build, 448-538 MB after judge |
| Dimension-varied bushing, X axis, translated (500, -700, 900) | browser guarded curved | 6 faces: 3 planes, 3 cylinders | valid solid; radii 4/9/13 mm; spans 10 × 26.000095 × 26.000095; 2,871.427576 mm³ (914π within 4.2e-6) | 2.86 s warm | 448-538 MB |
| Cone frustum, 1,052 triangles | browser faceted fallback | 369 planar faces | valid solid; 1,216.513456 mm³ (STL 1,216.513453); spans 15.996419 × 15.998210 × 12 | 24.4 s cold | ~374 MB |
| Torus, 22,050 triangles | browser faceted fallback | 11,025 planar faces | valid solid; 3,785.406580 mm³ (STL 3,785.406580); spans 31.992839 × 31.996420 × 7.999105 | 31.6 s warm | ~448-538 MB |
| 40 × 30 × 20 block sample | browser planar | 1 solid, 6 planes | valid solid; 40 × 30 × 20; 24,000 mm³ | baseline | not measured |
| Translated block, binary picker | browser planar | 1 solid, 6 planes | valid solid; 20 × 15 × 40; 12,000 mm³ | baseline | not measured |
| 1,000,000-triangle block | browser planar | 1 solid, 6 planes | valid solid; 40 × 30 × 20; 24,000 mm³ | 10.0 s warm | not measured |
| Flanged bushing | Desktop Auto (reference) | 1 solid, 6 CAD faces | valid solid; radii 5/12/17 exactly; spans 34 × 34 × 12; 6,308.318048 mm³ | 7.0 s | native |

The curved guard itself measured 11.2 s cold (build 8.45 s including the
OCP.wasm load, mesh 0.33 s, fidelity 2.39 s) and 2.51 s warm (build 0.33 s,
mesh 0.25 s, fidelity 1.93 s). Cold runtime-load times varied by a few
seconds between runs (23-32 s end to end). The page JS heap stayed at 3.5-3.9 MB; the
Wasm heap figures are the CAD worker's linear memory and are separate from
total browser memory. `performance.measureUserAgentSpecificMemory` is not
available in this Chrome, so total process memory is not reported.

Fallback evidence:

- A forced per-face fallback reported face 2 as coarse at 0.20 mm instead of
  0.05 mm and face 3 as unmeshed. The fidelity verdict failed with a 3.48 mm
  maximum gap, `unmeshed_faces: [3]`, and the UI named both faces. The STEP
  still independently reopened as a valid bushing solid.
- A stuck whole-shape mesh call hit the 1.5 s deadline, the worker was
  terminated, and the job resumed face by face and completed.
- A controlled worker failure and a user cancellation each ended the job with
  no retry; a normal job succeeded afterwards in the same tab.
- Two concurrent guard jobs kept distinct `jobId`s and did not exchange
  results.
- The planar six-plane path, the translated block, invalid inputs, and the
  one-million-triangle block still behave as before. Only loopback GET
  requests were observed during the browser curved run.

## Remaining limits and the next step

The browser guard is real; the analytic reconstruction is still narrow, but
the browser no longer refuses a valid closed manifold STL. Anything outside
the plane/cylinder revolved class becomes a faceted STEP through the main
app's own fallback.

- **Full desktop CAD reconstruction remains blocked.** `engine/mms2c/workers.py`
  imports `multiprocessing` and creates a `ProcessPoolExecutor`; Pyodide
  reports `OSError: [Errno 138] emscripten does not support processes` when
  the merged engine tries to start a worker. `engine/mmm/meshguard.py` starts
  a watched child process for the same reason. The browser milestone replaces
  those two process uses for its own path: the JS page supervises disposable
  workers, and `web/curved.py` reconstructs the narrow revolved class without
  `mms2c`. The full `mmm.cad.build_cad_shell`/`mms2c.merged` feature-guided
  path still needs an in-process or Wasm scheduler for `mms2c.workers`.
- **The drybox axle and `f_long_d8_l12` fixtures are not in this checkout.**
  Their thread-flank failure is referenced only in engine comments. The stuck
  operation and the coarse/unmeshed face in the tests are simulated by
  injectable test options, not by those real thread geometries. The real
  helical-border regression still needs the fixture.
- **Faceted fallback, not analytic cones/spheres/tori/freeform.** A cone,
  sphere, torus or freeform mesh now converts, but its STEP is made of planar
  facets, not fitted CAD surfaces. The analytic `mmm.cad.build_cad_shell`
  path is still desktop-only: a 1,052-triangle cone took about 197 s natively
  with process pools disabled, producing 529 faces (343 planes, 186 freeform
  surfaces), while the browser faceted fallback produced 369 planar faces in
  under a second of Python work. Porting the analytic path remains the next
  quality step.
- **Faceted cap.** The faceted fallback accepts up to 30,000 triangles
  (about 15,000 faces); the 22,050-triangle torus took 23 s of build time in
  the browser. Larger arbitrary curved meshes are refused with a clear
  message; the six-plane planar path still handles 1,000,000 triangles.
- **Fidelity limit.** The browser surface check compares the guarded mesh with
  the STL; its effective tolerance is the larger of the fitted tolerance, the
  STL's own chordal deflection and half the meshing step. It is a bounded
  sampling check, not the full desktop `judge`. The STEP's exact radii,
  spans and volume are checked separately by native OCP.
- **Next step.** Port `mms2c.workers` to a browser-safe scheduler (or provide a
  synchronous in-worker path) so `mmm.cad.build_cad_shell` can run in the
  disposable worker and produce analytic cones, spheres, tori and freeform
  patches instead of the faceted fallback. Run it on the drybox axle and
  `f_long_d8_l12` once those fixtures are available. A smaller next win is to
  try the planar six-plane check inside the CAD worker so a page needs only
  one runtime for files below 100,000 triangles.

The web code is AGPL-3.0. See [LICENSE](../LICENSE), [upstream
attribution](../NOTICE.md) and [dependency notices](../THIRD_PARTY_NOTICES.md).
No new third-party runtime was added for this milestone; it uses the existing
pinned OCP.wasm no-VTK wheel and Pyodide/NumPy/SciPy.
