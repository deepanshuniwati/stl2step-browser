# Third-party software

Mesh Mix-S2C is licensed under the GNU Affero General Public License v3.0 (see `LICENSE`).
The app bundles the following open-source software, each under its own license:

| Software | Used for | License |
|---|---|---|
| [Open CASCADE Technology](https://dev.opencascade.org/) | CAD geometry kernel, STEP reading and writing | LGPL-2.1 with the Open CASCADE exception |
| [OCP](https://github.com/CadQuery/OCP) (cadquery-ocp) | Python bindings for Open CASCADE | Apache-2.0 |
| [VTK](https://vtk.org/) | needed by OCP | BSD-3-Clause |
| [MeshFix](https://github.com/MarcoAttene/MeshFix-V2.1) via [PyMeshFix](https://github.com/pyvista/pymeshfix) | mesh repair | GPL-3.0 (MeshFix) / AGPL-3.0 (PyMeshFix) |
| [Manifold](https://github.com/elalish/manifold) (manifold3d) | mesh cleanup and simplification | Apache-2.0 |
| [Instant Meshes](https://github.com/wjakob/instant-meshes) via [pynanoinstantmeshes](https://pypi.org/project/pynanoinstantmeshes/) | quad remeshing for the Smooth preset | BSD-3-Clause |
| [fast-simplification](https://github.com/pyvista/fast-simplification) | mesh decimation | MIT |
| [trimesh](https://github.com/mikedh/trimesh) | mesh loading and processing | MIT |
| [Rtree](https://github.com/Toblerity/rtree) and libspatialindex | spatial lookups | MIT |
| [NumPy](https://numpy.org/) (with OpenBLAS) | math | BSD-3-Clause and others (see the NumPy license) |
| [SciPy](https://scipy.org/) | math, fitting | BSD-3-Clause |
| [Python](https://www.python.org/) | runtime for the conversion engine | Python Software Foundation License |
| [PyInstaller](https://pyinstaller.org/) | packaging the engine (and the Windows/Linux app) | GPL-2.0-or-later with the bootloader exception |

The Windows and Linux versions also bundle:

| Software | Used for | License |
|---|---|---|
| [Qt 6](https://www.qt.io/) via [PySide6](https://doc.qt.io/qtforpython-6/) | the app window, 3D preview (OpenGL) | LGPL-3.0 (Qt and PySide6 are used unmodified, as separate libraries) |
| Mesa llvmpipe (`opengl32sw.dll`, Windows only, shipped with Qt) | 3D preview on PCs without a graphics driver | MIT |
| [certifi](https://github.com/certifi/python-certifi) | trusted certificates for the update check | MPL-2.0 |
| [Inno Setup](https://jrsoftware.org/isinfo.php) (Windows installer) | installing, updating and uninstalling | Inno Setup License (BSD-style) |
| [AppImage runtime](https://github.com/AppImage/type2-runtime) (Linux) | running the AppImage | MIT |

The full license texts are included with each package's source code at the links above.

## Browser runtime

The browser engine is Rust compiled to WebAssembly. It no longer loads
Pyodide, Python, OCP.wasm or OCCT in the page. The desktop Auto mode still
uses the Python/OCP engine listed above.

| Software | Used for | License |
|---|---|---|
| [ogeom](https://github.com/gilbertorconde/ogeom-rs) 0.23.5 and its `ogeom-*` crates | Pure-Rust B-rep kernel, mesh-to-solid recognition, STEP/STL/3MF/OBJ/PLY I/O | LGPL-2.1-only (a derivative work of Open CASCADE Technology) |
| [wasm-bindgen](https://github.com/rustwasm/wasm-bindgen) 0.2.130 | Rust-to-Wasm JavaScript bindings | MIT OR Apache-2.0 |
| [js-sys](https://github.com/rustwasm/wasm-bindgen/tree/main/crates/js-sys) 0.3 | Progress callback into JavaScript | MIT OR Apache-2.0 |
| [wasm-bindgen-futures](https://github.com/rustwasm/wasm-bindgen/tree/main/crates/wasm-bindgen-futures) 0.4 | Async WebGPU setup and buffer mapping | MIT OR Apache-2.0 |
| [web-sys](https://github.com/rustwasm/wasm-bindgen/tree/main/crates/web-sys) 0.3 | Canvas and browser WebGPU objects | MIT OR Apache-2.0 |
| [web-time](https://github.com/daxpedda/web-time) 1.1 | Native and Wasm stage timings | MIT OR Apache-2.0 |
| [wgpu](https://wgpu.rs/) 30.0.2 | WebGPU renderer and compute preflight | MIT OR Apache-2.0 |
| [naga](https://github.com/gfx-rs/wgpu/tree/trunk/naga) 30 (via wgpu) | WGSL validation and translation | MIT OR Apache-2.0 |
| [glam](https://github.com/bitshifter/glam-rs) 0.30 | Preview camera matrices | MIT OR Apache-2.0 |
| [bytemuck](https://github.com/Lokathor/bytemuck) 1.25 | GPU buffer packing | Zlib OR Apache-2.0 OR MIT |
| [serde](https://serde.rs/) 1.0 | Repair and conversion report serialization | MIT OR Apache-2.0 |
| [serde_json](https://github.com/serde-rs/json) 1.0 | Conversion report JSON | MIT OR Apache-2.0 |
| [nalgebra](https://nalgebra.org/) 0.35 | Linear algebra used by ogeom | Apache-2.0 |
| [spade](https://github.com/Stoeoef/spade) 2.15 | Triangulation used by ogeom | MIT OR Apache-2.0 |
| [wasm-bindgen-cli](https://github.com/rustwasm/wasm-bindgen) 0.2.130 (build only) | Generates the browser bindings | MIT OR Apache-2.0 |

The full Rust dependency tree and exact versions are pinned in
`rust/mesh-mix-engine/Cargo.lock`; each crate carries its own license text in
the Cargo registry. The generated `web/rust-engine/` files are build output
and are not source.
