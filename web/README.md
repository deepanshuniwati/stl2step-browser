# Mesh Mix-S2C in the browser

The web UI uses the same native Auto pipeline as the desktop app when
started with the local launcher. It also offers a browser-only mode for
closed STL shells with six planar CAD faces. The bundled 40 × 30 × 20 mm
block comes from the scaled cube triangles in
`tests/engine/test_engine_reading.py`, using the dimensions of `cad_cube`
in `tests/make_models.py`. Browser planar mode accepts binary STL with up to
1,000,000 triangles (50,000,084 bytes) and ASCII STL up to 2 MiB.
Export dense meshes as binary STL. Coordinates are interpreted as millimeters.

## Run locally

### Desktop Auto for complex STLs

With Python 3.14.7 and the desktop engine dependencies, run these commands
from the repository root in PowerShell. If you already have an environment
with the pinned dependencies, run the launcher with that Python instead.

```powershell
py -3.14 -m venv .venv
.\.venv\Scripts\python.exe -m pip install -r requirements.txt
.\.venv\Scripts\python.exe web/serve.py
```

Stop the static server first if it is using port 8765.
Open [the converter](http://127.0.0.1:8765/web/). **Desktop Auto** is selected
by default when the launcher is running. The native engine receives the STL
over loopback, uses temporary local files, and sends progress and the STEP
back to the page. The launcher removes its temporary files when the job ends.
This mode accepts STL files up to 50 MB and runs one job at a time. It uses
the merged engine's Auto preset with its standard repair and validation.

### Browser planar mode

With Python 3 and Chrome installed:

```powershell
python web/setup_runtime.py
python -m http.server 8765 --bind 127.0.0.1
```

Open [the converter](http://127.0.0.1:8765/web/), choose **Try sample block**
or select an STL and click **Convert to STEP**. Download STEP appears after
the worker reopens and validates the exported bytes. The one-time setup
downloads about 51 MiB. After setup the page reads its code and runtime
from the local static server. The selected STL and generated STEP only
pass between the browser page and the worker. The worker deletes its
temporary in-memory files after each job. If you already have the Desktop
Auto launcher running, select **Browser planar** in the page after running
`python web/setup_runtime.py`. Both modes use the same UI.

## Browser planar conversion and acceptance

The worker loads the upstream `mmm.meshio` STL reader, vertex weld,
half-edge topology, connected-component and winding functions. It calls
the desktop planar fallback's `build_faceted_shell` in `mmm.faceted`.
The browser passes a six-region limit so it can refuse unsupported geometry
before constructing CAD faces. The same path handles dense tessellation of
the supported six-plane shape without decimation.
The builder runs `mmm.planar.planar_regions`, `mmm.topology.RegionGraph`,
and `mmm.brep.BRepAssembler`. On the fixture these merge the twelve
triangles into six planes and build faces with shared edges. The worker
calls upstream `mmm.brep.make_solid` and uses `mmm.stepio` to write AP214,
read the STEP back and check the solid and its volume. The desktop pipeline
continues to use the same builder. The browser entry point supplies the
strict STL intake, supported-shape checks and round-trip acceptance.

- Planar merging uses the desktop builder with a distance tolerance of the
  larger of 0.0000001 mm and one millionth of the mesh diagonal.
- The STEP must reopen as a valid single solid with one shell and exactly six
  planar faces.
- The three axis-aligned spans must match the input within 0.00001 mm plus
  one part per million of each STL span. The enclosed volume must match
  within the larger of 0.000001 mm³ and one part per million of the welded,
  oriented STL's signed volume.
- The independent native check uses the known fixture extrema and analytic
  block volumes. It measures the extrema from the imported CAD vertices,
  checks them to 0.00001 mm, and calculates volume with native OpenCascade.

## Runtime compatibility

| Component | Browser version and result |
|---|---|
| Pyodide | 314.0.7 with CPython 3.14.2, loaded in a module Web Worker |
| OCP | OCP.wasm no-VTK wheel `8.0.1.1.post202609241841`, ABI `cp314-pyemscripten_2026_0-wasm32`, reports OCP 8.0.1.1 and matches the desktop pin's OCP API version |
| NumPy, SciPy | 2.4.6 and 1.18.0 from Pyodide's lockfile, used for the weld, connectivity and plane fit. Desktop pins are 2.5.4 and 1.18.1 |
| CAD APIs | B-rep wire, face, shell and solid builders, STEP transfer/write/read, validity, planar surface type, optimal bounds and volume properties. `Bnd_Box.Get()` returns an unregistered `Bnd_Box::Limits` in the native 8.0.1.1 bindings, so the browser check uses `CornerMin()` and `CornerMax()` |
| Desktop-only path | Browser initialization loads the `mms2c` package settings and imports the mesh guard through `stepio`. The rival conversions, desktop worker orchestration, guarded meshing, advanced reconstruction, repair and 3MF paths are outside this milestone. VTK, trimesh, manifold3d, fast-simplification, pymeshfix, pynanoinstantmeshes and rtree are unused here |

[OCP.wasm smoke test](http://127.0.0.1:8765/web/smoke.html) imports OCP in
Chrome, creates an OCP box, writes STEP, reopens it and checks the solid.
The actual conversion uses the chosen STL's vertices and topology.

Running the desktop reconstruction entirely inside WebAssembly still
depends on porting the desktop engine's child processes. The
browser smoke test tried `subprocess.run` and received
`OSError: [Errno 138] emscripten does not support processes.`
`mmm.meshguard` starts a watched Python child for meshing and wire checks,
and `mms2c` rivals and workers also rely on native process startup. A
browser entry point for the next reconstruction path needs a way to
run and time-limit those operations using browser workers. That path also
needs its own audit of native repair and simplification dependencies.

## Reproduce verification

### Desktop Auto

Run the local launcher and use its Python environment for the fixture and
native check. In a second PowerShell prompt at the repository root:

```powershell
New-Item -ItemType Directory -Force output/playwright | Out-Null
python web/tests/flanged_bushing.py make output/playwright/flanged-bushing.stl
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-desktop open http://127.0.0.1:8765/web/ --browser=chrome
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-desktop run-code --filename web/tests/browser-desktop.js
python web/tests/flanged_bushing.py verify output/playwright/flanged-bushing.step
```

### Browser planar

With either local server running, use Node.js and the Playwright CLI against
installed Chrome. From the repository root in PowerShell:

```powershell
New-Item -ItemType Directory -Force output/playwright | Out-Null
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-final open http://127.0.0.1:8765/web/ --browser=chrome
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-final run-code --filename web/tests/browser-flow.js
```

To reopen the downloaded files independently, use the native desktop pin
in a Python 3.14 environment:

```powershell
python -m pip install cadquery-ocp==8.0.1.1.0
python web/tests/verify_step.py output/playwright
```

### One-million-triangle check

Generate a binary STL for the same block, tessellated into exactly one
million triangles. The browser test warms the runtime with the sample,
uploads the generated STL through the picker and downloads a STEP file.
With the local server and native verification environment above:

```powershell
python web/tests/make_dense_block.py output/playwright/dense-block.stl
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-scale open http://127.0.0.1:8765/web/ --browser=chrome
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-scale run-code --filename web/tests/browser-dense.js
python web/tests/verify_step.py output/playwright dense-block.step
```

## Verified results

Desktop Auto converted a 1,260-triangle flanged bushing through the
Chrome file picker on 2026-12-07. The downloaded STEP independently
reopened as one valid solid. It matched the direct desktop Auto baseline:
three planes, three cylinders of radii 5, 12 and 17 mm, spans of
34 × 34 × 12 mm, and volume 6,308.318048 mm³. Chrome displayed native
progress. It reported a malformed STL and cleared the prior download.
The browser test allowed only loopback requests. The launcher also
rejected a cross-origin POST and requests for checkout metadata.

### Browser planar results

On 2026-12-07, Google Chrome 158.0.8127.108 on Windows ran the full
Playwright CLI 0.1.25 flow above. Playwright allowed only loopback GET
requests during conversion. The native read-back used Python 3.14.7
and cadquery-ocp 8.0.1.1.0.

| Download | Valid solids | Planar faces | Spans (mm) | Volume (mm³) |
|---|---:|---:|---|---:|
| `block.step` from the sample button | 1 | 6 | 40 × 30 × 20 | 24,000 |
| `translated.step` from the binary STL picker | 1 | 6 | 20 × 15 × 40 | 12,000 |
| `dense-block.step` from 1,000,000 binary STL triangles | 1 | 6 | 40 × 30 × 20 | 24,000 |

The 50,000,084-byte dense STL took about 10 seconds from file selection
to a verified result with the CAD runtime already loaded.

Truncated binary STL, invalid ASCII coordinates, an open STL and an OBJ
were each refused with an error and no stale download. A closed octahedron
and an over-limit ASCII file also produced clear errors. The ASCII fixture
then converted successfully through the picker in the same session.
The upstream reader and prism tests passed (24 tests) with
`python -E -s -m pytest -q tests/engine/test_engine_reading.py tests/engine/test_prism.py`.

The web code is AGPL-3.0. See [LICENSE](../LICENSE), [upstream attribution](../NOTICE.md)
and [dependency notices](../THIRD_PARTY_NOTICES.md).
