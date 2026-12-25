# Third-party software

STL2STEP Browser is licensed under the GNU Affero General Public License v3.0
(see `LICENSE`). The browser build bundles the following open-source
software, each under its own license.

## Browser runtime

| Software | Used for | License |
|---|---|---|
| [ogeom](https://github.com/gilbertorconde/ogeom-rs) 0.24.3 and its `ogeom-*` crates | Pure-Rust B-rep kernel, mesh-to-solid recognition, STEP/STL I/O | LGPL-2.1-only (a derivative work of Open CASCADE Technology) |
| Local patched `ogeom-mesh` 0.24.3 (`rust/vendor/ogeom-mesh/`) | Tessellation grid seeding from spline knots and midpoint normals; see `STL2STEP-PATCH.md` | LGPL-2.1-only |
| [meshoptimizer-rs](https://github.com/Tavrin/meshoptimizer-rs) 0.2.20 | Optional in-engine mesh simplification (pure-Rust port of meshoptimizer 1.3, scalar build) | MIT |
| [wasm-bindgen](https://github.com/rustwasm/wasm-bindgen) 0.2.130 | Rust-to-Wasm JavaScript bindings | MIT OR Apache-2.0 |
| [js-sys](https://github.com/rustwasm/wasm-bindgen/tree/main/crates/js-sys) 0.3 | Browser callbacks | MIT OR Apache-2.0 |
| [wasm-bindgen-futures](https://github.com/rustwasm/wasm-bindgen/tree/main/crates/wasm-bindgen-futures) 0.4 | Async WebGPU setup | MIT OR Apache-2.0 |
| [web-sys](https://github.com/rustwasm/wasm-bindgen/tree/main/crates/web-sys) 0.3 | Canvas and WebGPU browser objects | MIT OR Apache-2.0 |
| [web-time](https://github.com/daxpedda/web-time) 1.1 | Wasm stage timings | MIT OR Apache-2.0 |
| [wgpu](https://wgpu.rs/) 30.0.2 | WebGPU renderer and compute preflight | MIT OR Apache-2.0 |
| [naga](https://github.com/gfx-rs/wgpu/tree/trunk/naga) 30 (via wgpu) | WGSL validation and translation | MIT OR Apache-2.0 |
| [glam](https://github.com/bitshifter/glam-rs) 0.30 | Preview camera matrices | MIT OR Apache-2.0 |
| [bytemuck](https://github.com/Lokathor/bytemuck) 1.25 | GPU buffer packing | Zlib OR Apache-2.0 OR MIT |
| [serde](https://serde.rs/) 1.0 | Conversion report serialization | MIT OR Apache-2.0 |
| [serde_json](https://github.com/serde-rs/json) 1.0 | Conversion report JSON | MIT OR Apache-2.0 |
| [nalgebra](https://nalgebra.org/) 0.35 | Linear algebra used by ogeom | Apache-2.0 |
| [spade](https://github.com/Stoeoef/spade) 2.15 | Triangulation used by ogeom | MIT OR Apache-2.0 |
| [robust](https://github.com/georust/robust) 1.1 | Robust geometric predicates | MIT OR Apache-2.0 |
| [hashbrown](https://github.com/rust-lang/hashbrown) 0.16 | Hash maps | MIT OR Apache-2.0 |

The full Rust dependency tree and exact versions are pinned in
`rust/mesh-mix-engine/Cargo.lock` and `rust/mesh-mix-gpu/Cargo.lock`; each
crate carries its own license text in the Cargo registry. The generated
`web/rust-engine/` and `web/gpu-engine/` files are build output, not source.

## Build and test tools

| Software | Used for | License |
|---|---|---|
| [wasm-bindgen-cli](https://github.com/rustwasm/wasm-bindgen) 0.2.130 | Generating the browser bindings | MIT OR Apache-2.0 |
| [Binaryen](https://github.com/WebAssembly/binaryen) (`wasm-opt`) | Release size optimization | Apache-2.0 |
| [Playwright](https://playwright.dev/) | Browser acceptance tests | Apache-2.0 |
| [Node.js](https://nodejs.org/) | Running the build/test CLI | MIT |
| [Python](https://www.python.org/) | Fixture preparation and STEP validation (tests only) | Python Software Foundation License |

The browser app does not bundle Python, Open CASCADE, PySide/Qt or any other
desktop runtime.
