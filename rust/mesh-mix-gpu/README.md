# mesh-mix-gpu

WebGPU preview and mesh preflight for STL2STEP Browser.

This crate is separate from `mesh-mix-engine` on purpose:

- the conversion worker does not link `wgpu`;
- a browser without WebGPU still converts STL files;
- the page can load the preview only when it has a canvas.

## What it does

- Parses binary or ASCII STL into GPU vertex data.
- Renders a flat-shaded preview with a camera uniform and depth buffer.
- Runs a WGSL compute pass over every triangle to total mesh area, signed
  volume and degenerate triangles. Each workgroup returns one summary so
  conversion can overlap the preview statistics read-back.
- Falls back cleanly: `create_preview` returns a rejected promise if WebGPU is
  unavailable, and the page hides the canvas.

The GPU preflight reports the **STL mesh** volume, not the reconstructed B-rep
volume. The two differ slightly because the B-rep is exact and the mesh is
faceted.

The optional `web/tests/browser-gpu-topology-bench.js` compares GPU edge
grouping against a CPU reference on the generated dense block and lumpy
torus. Prepare the fixtures, start the local server, then run it with the
Playwright CLI. See the [benchmark results](../mesh-mix-engine/PERF.md).

## Build

From the repository root:

```powershell
cargo run --release --manifest-path rust/xtask/Cargo.toml -- build
```

This emits:

- `web/rust-engine/` — the conversion module;
- `web/gpu-engine/` — this crate.

Both are ignored build outputs.
