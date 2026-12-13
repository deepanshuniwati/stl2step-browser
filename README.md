# STL2STEP Browser

**Convert STL meshes to STEP solids in your browser.** Preview a part, confirm its scale, and export it for CAD or CAM. Your STL stays on your device.

[![Browser build](https://github.com/deepanshuniwati/stl2step-browser/actions/workflows/web.yml/badge.svg?branch=main)](https://github.com/deepanshuniwati/stl2step-browser/actions/workflows/web.yml)

[Use the converter](#use-the-converter) · [Run locally](#run-locally) · [Features](#features) · [Verify and contribute](#verify-and-contribute)

![STL2STEP Browser workspace with a flanged bushing in the interactive mesh preview](docs/images/browser-gpu-preview.png)

## Use the converter

Open the workspace using the [local quick start](#run-locally).

1. Drop an STL file into the workspace or choose one from your device. **Try sample flange** and **Try sample block** run a conversion with a bundled model.
2. Select the STL's original units and confirm the displayed dimensions. STL has no built-in units. The app accepts millimeters, centimeters or inches and exports STEP in millimeters.
3. Inspect the mesh. Drag or use the arrow keys to rotate. Scroll, use the keyboard zoom keys, or tap the mobile zoom controls. **Reset view** restores the starting angle.
4. Select **Convert to STEP**, review the result, then select **Download STEP**.

| Result label | What to expect |
| --- | --- |
| **Reconstructed CAD solid** | The converter recovered CAD faces where it recognized the geometry. |
| **Faceted STEP** | The export follows the mesh as planar faces. Smooth surfaces may still be made of many faces. |
| **STEP exported with warnings** | Review the reported geometry or fidelity issue before using the file downstream. |

## Run locally

Install [Rust with rustup](https://www.rust-lang.org/tools/install) (stable 1.90 or newer), [Python](https://www.python.org/downloads/) and [Node.js with npm](https://nodejs.org/). CI uses Python 3.12 and Node.js 22.

```sh
git clone https://github.com/deepanshuniwati/stl2step-browser.git
cd stl2step-browser
python web/setup_wasm.py
npm ci
python web/build_rust.py
python web/serve.py
```

Open [http://127.0.0.1:8765/web/](http://127.0.0.1:8765/web/) and select **Try sample block**. The setup script installs the browser WebAssembly target and the pinned `wasm-bindgen` CLI. The build script generates the WebAssembly and JavaScript bindings for the converter and preview.

For faster development builds, use `python web/build_rust.py --profile fast`. Use the default release profile when packaging the static app. See the [browser build guide](web/README.md) for build options, test fixtures and hosting details.

## Features

| Feature | What it does |
| --- | --- |
| **Local conversion** | Runs the Rust engine in a WebAssembly worker. Files stay in the browser, and long conversions can be cancelled. |
| **Responsive workspace** | Drag-and-drop input, pre-conversion dimensions, bundled samples, and an interactive mesh view that works without WebGPU. Shaded view is available when WebGPU can render the mesh. |
| **Analytic CAD recovery** | Recognizes supported planes, cylinders, cones, spheres, tori, extrusions and revolutions. Specialized paths handle examples such as filleted brackets, cams, and plates with bosses and bores. |
| **Dense mesh handling** | Recognizes dense primitives and merges suitable coplanar regions into CAD faces. Eligible meshes can fall back to faceted STEP within a simplification error budget, with shell and handle checks. |
| **Repair and validation** | Attempts common mesh repairs, compares the output with the source mesh, and reads the written STEP back. CI also imports selected exports independently with Open CASCADE. |

### Model limits

- The picker accepts ASCII and binary STL files up to **60 MB**, or about 1.2 million triangles for binary STL. The lightweight pre-conversion preview samples large meshes and skips ASCII files over 6 MiB. Conversion uses the full file.
- Closed mechanical parts are a good fit for analytic reconstruction. Noisy scans, open meshes and complex freeform surfaces may take longer, need repair, or produce faceted output.
- STEP exports contain the reconstructed geometry. Original sketches, constraints and feature history are unavailable from STL input.
- On the documented 602,560-triangle test plate, the dense planar route produced **14 planar faces** and preserved both **0.8 mm through-holes**. See [performance measurements](rust/mesh-mix-engine/PERF.md) for timing, build settings and other fixtures.

## Verify and contribute

Run the Rust checks from the repository root:

```sh
cargo fmt --manifest-path rust/mesh-mix-engine/Cargo.toml -- --check
cargo test --release --manifest-path rust/mesh-mix-engine/Cargo.toml
```

With the local server running and Chrome installed, generate the fixtures and run the browser tests that produce STEP files for independent verification.

```sh
python web/tests/prepare_fixtures.py
npx --no-install playwright-cli -s=browser open http://127.0.0.1:8765/web/ --browser=chrome
npx --no-install playwright-cli -s=browser run-code --filename web/tests/browser-flow.js
npx --no-install playwright-cli -s=browser run-code --filename web/tests/browser-cad-complex.js
npx --no-install playwright-cli -s=browser run-code --filename web/tests/browser-dense.js
python -m pip install cadquery-ocp-novtk==7.9.3.1.1
python web/tests/verify_step_import.py
```

In Windows PowerShell, use `npx.cmd` if the PowerShell shim is blocked. Open CASCADE is a test dependency. The browser app uses the [ogeom](https://github.com/gilbertorconde/ogeom-rs) Rust B-rep kernel.

| Path | Purpose |
| --- | --- |
| [`web/`](web/) | Static UI, mesh previews, conversion worker and local server |
| [`rust/mesh-mix-engine/`](rust/mesh-mix-engine/) | Mesh repair, geometry recognition, fidelity checks and STEP export |
| [`rust/mesh-mix-gpu/`](rust/mesh-mix-gpu/) | Optional WebGPU rendering and mesh preflight |
| [`web/tests/`](web/tests/) | Browser tests, sample generators and independent STEP import checks |

Read the [contributor guide](AGENTS.md) before changing the engine. The [Phase 5 roadmap](rust/mesh-mix-engine/PHASE5.md), [research notes](rust/mesh-mix-engine/PHASE5_RESEARCH.md) and [CAD verification report](rust/mesh-mix-engine/PHASE4_VERIFY.md) document the engineering work. Report security issues using [SECURITY.md](SECURITY.md).

<details>
<summary>Gallery from the original Mesh Mix-S2C 1.6 build</summary>

These renders come from the project this browser converter was derived from.

| Printed hub | Headrest mount |
| --- | --- |
| ![Printed hub comparison](docs/images/compare_rim.png) | ![Headrest mount comparison](docs/images/compare_mount.png) |

| Scanned plate | Bevel gear |
| --- | --- |
| ![Noisy scanned plate comparison](docs/images/compare_scan_plate_noisy.png) | ![Bevel gear comparison](docs/images/compare_cad_bevel_gear.png) |

| Rounded cam | Tractor tire |
| --- | --- |
| ![Rounded cam comparison](docs/images/compare_cad_cam_fillet.png) | ![Tractor tire comparison](docs/images/compare_tire.png) |

</details>

## License and credits

STL2STEP Browser is licensed under the [GNU Affero General Public License v3.0](LICENSE). It is derived from the original **Mesh Mix-S2C** project. See [Attribution](NOTICE.md) and the [third-party notices](THIRD_PARTY_NOTICES.md).

Copyright © 2026 Tuna-The-First and Duvdivan.
