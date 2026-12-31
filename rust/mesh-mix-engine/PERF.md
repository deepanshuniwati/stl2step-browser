# Engine performance and Wasm size

Measurements on 2026-12-08, release profile, Windows, Rust 1.100.1,
wasm-bindgen 0.2.130, binaryen 132. Browser timings are Chrome through the
Playwright CLI; native timings are `mm-convert` on the same files.

## Optional dense reducer (meshoptimizer, tuned)

This branch carries only the meshoptimizer reducer; `fidelity.rs` is
unchanged from main (no BVH reuse). The Windows release engine measured
10,179,049 B raw and 3,826,598 B gzip after Binaryen `-O3`. (The lazy JS
module described here was later replaced by the in-engine Rust port —
see "Rust meshoptimizer port" below; the numbers in this section are the
JS-module-era controls.)

The lazy meshoptimizer 1.3.0 module is 67,671 B raw and 19,873 B gzip
(level 9), including its embedded Wasm. The browser reducer proposes a mesh
using the original vertex indices. The Rust engine checks for closed topology,
self-intersections and degenerate faces, then checks the STEP read-back's
topology, volume and two-way fidelity before accepting it. The existing
kernel simplifier handles rejected or unavailable candidates. Reports expose
`meshoptimizer_status`, `meshoptimizer_ms` and `meshoptimizer_estimated_error`.
The last field is an estimate from the library. `decimation_error` continues
to report the kernel's collapse metric when the kernel reducer supplies the
result. `wasmMemoryBytes` measures Rust linear memory capacity and excludes
the optional module and browser heap.

At error scale 1.0 (the decimation budget unchanged),
`RegularizeLight` keeps 38,225 faces on the lumpy torus — 2.2× the
kernel's 17,309 — with a 71,468,366 B STEP and 891.3 MiB Rust capacity
(three-trial medians in the earlier A/B/C verification). Dropping
`RegularizeLight` is not a fix: at the same estimated error it stops at
6,580 faces, but sampled two-way distance to the source mesh is far
larger (p99 0.072 mm vs 0.019 mm), because its error estimate then
understates surface deviation. The tuned branch instead scales the
target error and tries scales 1.5 then 1.0, each fully verified as
above; only if both fail does the kernel reducer run.

Single-run Chrome 158 conversions on 2026-12-17, fresh worker each,
meshoptimizer enabled unless noted. Wall time includes worker startup.

| Reducer | Wall time | Simplification | Rust Wasm capacity | Faces | STEP bytes |
|---|---:|---:|---:|---:|---:|
| Kernel (this branch, off) | 39.93 s | 27.90 s | 423.1 MiB | 17,309 | 31,641,736 |
| Meshoptimizer ×1.25 | 14.74 s | 0.49 s | 626.8 MiB | 25,922 | 47,305,706 |
| Meshoptimizer ×1.5 | 12.88 s / 12.77 s | 0.47 s | 527.3 MiB | 18,618 | 33,694,378 |
| Meshoptimizer ×2.0 | 11.77 s | 0.42 s | 470.8 MiB | 11,164 | 19,848,691 |

Judge on the same runs (tolerance 0.0542 mm): kernel max 0.0508 mm,
p99 0.0281 mm; ×1.25 max 0.0538, p99 0.0285 (≈ kernel accuracy, hence
its larger output); ×1.5 max 0.0648, p99 0.0389; ×2.0 max 0.1043,
p99 0.0625 — rejected as tuning, since it buys size only by spending
judge headroom. Scale 1.5 matches the kernel's face count and STEP
size within ~7% at +25% Rust capacity, and its judge still passes with
certainty 1. The reducer stays opt-in.

Second dense fixture, single runs on 2026-12-17 (hop.stl,
1,046,556 triangles, genus 2, tolerance 0.0793 mm): kernel off-control
72.77 s wall, 61.93 s simplify, 8,130 simplified triangles, 13,956,913 B
STEP, 620.1 MiB, judge max 0.1456 mm / p99 0.0451 mm. Tuned
meshoptimizer ×1.5 accepted: 14.08 s wall, 1.60 s simplify, 4,088
simplified triangles, 6,775,615 B STEP, 619.4 MiB, judge max 0.2438 mm
/ p99 0.0676 mm, certainty 1. OCP reopened both STEPs as single valid
solids (96,655.7 mm³ vs 96,937.9 mm³). The calibration fitted on the
torus therefore generalizes as an accepted, judged, materially
smaller and faster result on hop, at reduced accuracy versus the
kernel (p99 +50%) — the trade-off the opt-in report fields disclose.

## Rust meshoptimizer port (post-1.3.2 tree, 2026-12-17)

The vendored JS/Wasm simplifier module (67,671 B raw / 19,873 B gzip,
loaded lazily by the worker) is replaced by the pure-Rust
`meshoptimizer-rs` 0.2.20 crate (scalar build: `default-features = false`
plus `std`, no `simd` feature) called directly from `guarded_facets.rs`
with identical settings: origin-relative f32 positions, target index
count 0 (error-only), `ERROR_ABSOLUTE | REGULARIZE_LIGHT`, target error
= budget × scale (1.5, then 1.0). Topology, self-intersection, STEP
read-back volume and fidelity guards are unchanged, as are all report
fields. The async JS-callback plumbing (`convert_with_meshoptimizer`
taking a JS `Function` and returning a Promise) is gone; the pipeline is
synchronous again.

Spot-checks (known answers from the JS runs above): `cargo test
--release` passes (101 tests, including a new `guarded_facets` unit test
asserting budget/topology on a subdivided cube), and the `browser-dense`
suite's meshoptimizer torus STEP is still exactly **33,694,378 B** —
byte-identical output to the JS module's runs, as the port claims.
Bundle: **10,426,938 B raw / 3,889,057 B gzip** (+247,889 B raw /
+62,459 B gzip vs the JS-lazy engine), minus the removed lazy module
(67,671 B / 19,873 B gzip): when the reducer is enabled, net transfer is
+42,586 B gzip; when it is not, everyone pays the +62,459 B gzip. The
reducer stays opt-in. (Supersedes the earlier `-O3` figures
10,307,095 B / 3,872,048 B when `wasm-opt` moved to `-O2`; see the
2026-12-18 build-time note below.)

The local development server is likewise Rust now
(`rust/mesh-mix-engine/src/bin/serve.rs`, std-only native bin): same
allowlist, CSP/security headers, loopback-Host check and
precompressed-Wasm negotiation as `serve.py`, verified side by side
(statuses, headers, lengths, 304 handling) before the Python server was
deleted. The build/launcher orchestration is Rust too now: the `xtask`
crate (`rust/xtask/`) replaces `start_server.py`, `build_rust.py` and
`setup_wasm.py`, and both launchers build and exec the `xtask` binary
directly. Current release bundles (`wasm-opt -O2`): engine 10,426,938 B
raw / 3,889,057 B gzip / 2,824,263 B brotli; GPU 234,641 B / 98,726 B /
80,783 B. `.wasm.br` sidecars are always written — the local server
prefers them, so browser transfer drops below the gzip figures.
Python remains only for test tooling (fixture preparation, OCP
validator).

## Build time

| Build | Time |
|---|---:|
| Clean Wasm build, all Cargo targets (fresh target dir) | **5m 14s** |
| Incremental engine rebuild, `--lib` only | **14s** |
| Fast profile incremental rebuild (`--profile fast`) | **4.9s** |
| Same rebuild, without `--lib` (six native bins linked for wasm) | **110s** |
| Longest single dependency (`ogeom-fillet`) | **147s** |

The Wasm build only needs the library. `xtask build` now passes
`--lib`, so the native `mm-convert`, `judge` and research probes are not
compiled or linked for `wasm32`. The dependency build is the remaining floor;
`ogeom-fillet` is the critical path.

`--profile fast` (opt-level 2, no LTO, 16 codegen units, incremental) is for
local iteration: an engine-only rebuild takes **4.9s** and produces a 15.1 MB
Wasm, so it is not for shipping. Release keeps opt-level 3, thin LTO and one
codegen unit.

### 2026-12-18: incremental `xtask` builds (single-run measurements)

`xtask build` previously reran bindgen, `wasm-opt` and compression on
every invocation even when cargo reported everything fresh, so a no-op
rebuild cost the same ~4 minutes as a real one (measured: Python
`build_rust.py` 231.7 s and the pre-change `xtask` 249.1 s for
incremental rebuilds on this machine). The build now has per-crate
stamps (`target/xtask/<name>.stamp`: cargo-Wasm fingerprint, profile,
settings, wasm-opt outcome, final bundle fingerprint), a
content-addressed `wasm-opt` cache (`target/xtask-cache/`), concurrent
engine/GPU builds, and concurrent gzip/brotli encoding. Each optimizer
cache entry includes a fingerprint of its Wasm payload. A missing or
invalid entry is regenerated. Normal startup verifies generated bundle
files against their stamps before serving them. Historical measurements
from 2026-12-18, single runs on a 12-core machine:

| Build | Time |
|---|---:|
| Cold full build (fresh target dirs, `xtask` itself compiled, crates parallel) | **340.8s** |
| No-change rebuild (stamp hit) | **0.4s** |
| Outputs deleted, rebuild via `wasm-opt` cache | **16.6s** |
| Compression levels changed, rebuild via `wasm-opt` cache | **18.7s** |
| Cold `--profile fast` build | **144.7s** (15.5 MB engine Wasm) |

`wasm-opt` dominates real changes. On the 13.5 MB pre-opt engine Wasm:
`-O3` 207.8 s → 10,672,531 B; `-O2` 146.5 s (−29%) → 10,792,808 B
(+1.1%); `-O1` 40.6 s → 11,084,445 B (+3.9%); `-Oz` 213.2 s → 10,565,335 B
(slower and barely smaller). Release therefore uses `-O2`: shipped
engine bundle 10,426,938 B raw (vs 10,307,095 B at `-O3`, +119,843 B),
GPU 234,641 B (vs 232,975 B). Browser STEP output is unchanged:
the dense-torus STEP remains byte-identical (SHA-256 verified against
the `-O3`/JS-reducer runs).

Compression stayed at maximum ratio on purpose. Measured on the engine
bundle: brotli q7 0.8 s / 3,288,399 B, q9 1.4 s / 3,230,544 B, q10 9.5 s /
2,928,288 B, q11 15.0 s / 2,824,263 B; gzip 6 vs 9 differs by 0.1 s and
~5 KB. With stamps, compression runs only when the Wasm changes, so
q11's ~14 s buys 464 KB (−14%) on the encoding browsers download.
Lowering brotli quality would be a poor trade.

## Wasm size and transfer

The 2026-12-16 release build with the many-region shortcut is
9,848,491 B raw and 3,698,047 B gzip (the preceding GPU-preflight bundle
was 9,844,391 B / 3,696,794 B). The optional GPU bundle is 232,975 B raw
and 97,148 B gzip.

| File | Before | After |
|---|---:|---:|
| Engine Wasm | 12,565,851 B | **9,848,491 B** (−21.6%) |
| Engine Wasm, gzip -9 | 3,955,985 B | **3,698,047 B** (−6.6%) |
| GPU preview Wasm | 427,252 B | **232,975 B** |
| GPU preview, gzip | — | **97,148 B** |

The size rows were re-measured after the STL2STEP Browser rename, the
bracket blend-first gate, the SIMD128 build and the STL-units/STEP-validation
change (2026-12-11), after the dense genus 0/1 route and the judge
far-point budget (2026-12-12), after the error-budget dense route with
topology preservation, after dense planar reconstruction (2026-12-12), and
again after GPU preflight workgroup reduction, and after the many-region
shortcut (2026-12-16: 9,848,491 B raw / 3,698,047 B gzip);
the timing rows above are from the 2026-12-08 baseline.
SIMD128 also made the optimized Wasm smaller (9,736,720 B vs 10,088,944 B
non-SIMD) and the four slow browser cases 8–14% faster back-to-back: cam
9.46→8.28 s, bevel 25.87→22.22 s, bracket 15.38→14.11 s, wavy 123.15→110.13 s,
with identical faces and methods. The unit-scaling code adds 1,483 raw bytes
(476 gzip) but does not change the rounded size. Relaxed SIMD is not enabled;
it narrows browser support and is measured separately.
Thin LTO (one codegen unit) is kept; a fat-LTO build was started as a
comparison but not finished, because the expected gain is within run-to-run
variance and it lengthens every CI build.

The before file had 10.62 MB of code, 1.63 MB of function names and 0.30 MB
of data. `wasm-opt` removes the names and tightens the code (release now
uses `-O2`; see the 2026-12-18 note above — `-Oz` measured slower in both
build and browser runs). The name-only strip fallback (no binaryen) leaves
the unoptimized bindgen output.

Gzip dominates the transfer result: stripping names saves a lot of raw bytes
but compresses away to about 0.19 MB over the wire. If a host serves the Wasm
raw, `wasm-opt` saves the full 2.47 MB; if it serves gzip/brotli, the larger
win is enabling compression at all (12.6 MB → 3.69 MB).

`xtask build` writes `.wasm.gz` and `.wasm.br` sidecars. The Rust server bin (`src/bin/serve.rs`) chooses `.br`/`.gz` from
`Accept-Encoding`, sends `application/wasm`, `Content-Encoding`, `Vary` and
a revalidating cache header. A production static host should do the same.

## Conversion runtime

### GPU preflight and edge grouping experiment

The preview preflight reduces 64 triangles to one 16-byte record. A
1.2-million-triangle input therefore needs about 0.30 MB of statistics
read-back, compared with 9.6 MB with per-triangle records. The conversion
worker can start after upload without waiting for those statistics. The
geometry engine still verifies sphere hints and computes its own volume.

Single Chrome runs of `web/tests/browser-gpu-topology-bench.js` compared a
WGSL integer edge table with a JavaScript `Map` reference. Both used the same
exact-indexed binary STL. GPU time includes allocation, upload, dispatch and
read-back. The indexing pass and GPU pipeline setup were timed separately or
excluded. The browser reported a non-fallback adapter.

| Input | Shared indexing | CPU edge grouping | GPU edge grouping | Explicit GPU buffers |
|---|---:|---:|---:|---:|
| Lumpy torus, 524,800 triangles | 317.1 ms | 218.8 ms | 18.0 ms | 44.0 MiB |
| Dense box, 1,000,000 triangles | 585.4 ms | 595.8 ms | 34.2 ms | 84.7 MiB |

Every representative edge, incidence count and orientation balance matched.
This experiment compares against the JavaScript reference and has yet to
measure production Rust topology time or STEP conversion speed. The GPU
table is used by the benchmark only.

An exploratory native `profile --only regions` run on the 50,820-triangle
wavy wall took 38.60 s with one thread and 22.92 s with four, returning the
same four regions and faces. This measures the general region pipeline
on a workstation also running browser checks. A browser thread pool and
its effect on spline-path fidelity still need their own measurements.

### Dense faceted volume and spline revolution

Paired single runs on Windows in Chrome 158 on 2026-12-16 used the
optimized release Wasm from `54ab274` and the optimized release build with
both changes. Time runs from clicking Convert to saving the downloaded STEP.
Memory is the fresh worker's Wasm linear-memory capacity at completion, in
MiB. It excludes the browser's other allocations.

| Input | Before | After | Wasm memory before → after | STEP |
|---|---:|---:|---:|---|
| Lumpy torus, 524,800 triangles | 48.02 s | 38.06 s | 423.1 → 423.1 MiB | Identical export, 17,309 planar faces |
| Wavy wall, 50,820 triangles | 113.72 s | 52.43 s | 958.9 → 865.9 MiB | Two planes, one cylinder and one spline revolution |
| Dense box, 1,000,000 triangles (control) | 2.79 s | 3.57 s | 510.3 → 510.3 MiB | Identical export, six planes |

The torus volume calculation fell from 6,947.6 ms to 2.0 ms by reusing the
closed STEP read-back triangulation. Simplification still accounted for
25.93 s of engine time. The wavy wall spent 0.83 s in recognition, down from
99.44 s, and 50.67 s in fidelity checks, including the normal finer recheck.
Both target cases passed the two-way judge. Open CASCADE reopened all three
outputs as valid solids, confirmed both openings, and checked the wavy wall
and bore radii to 0.0005 mm across 24 sections in each build.

### Many-region meshes (screw threads)

General recognition spends minutes building thousands of tiny analytic
faces on meshes tessellated into many small facets. A threaded screw
(17,864 triangles, 8,444 recognizer regions, 8,536 sharp-edge components)
took 195.9 s in recognition plus 81.3 s measuring volume on the resulting
8,444-face shape natively, and the browser aborted it at its 136 s deadline
in "recognising surfaces". Sweeps-off and patches-off profiles are
identical, so the cost is the face build itself.

When a sharp-edge component count (>4,000, joined across ≤1° edges) and
the recognizer's own region count under conversion options (>2,000) both
confirm that shape, conversion takes the exact faceted build instead and
judges it against the original mesh. The read-back volume reuse now also
applies to faceted-fallback results. Measured 2026-12-16:

| Input | Before | After |
|---|---|---|
| ScrewGeneggnerator.stl, 17,864 triangles | native 292 s; browser timeout at 136 s | native **6.0 s**; browser exported in **74 s** (12,753 faceted faces, judge max 0.000014 mm, volume exact) |
| Těleso1.stl, 23,932 triangles | native 279 s; browser timeout at 141.5 s | native **6.8 s**; browser exported in **32 s** (13,504 faceted faces, judge pass) |
| Bevel gear / bracket / wavy wall (controls) | loft 12 faces / blend 44 / spline revolution 4 | unchanged (gate never reached) |

### Live preview verification

The Result view reuses the tessellation already produced to measure the
re-imported STEP. The worker transfers at most 2,400 triangles (86,400 bytes
of normalized coordinates) for the preview. In one local Chrome run using
release-profile Wasm without post-link optimization, the dense box took
2.13 s, the lumpy torus 45.20 s, the dense cylinder 7.35 s, and the thin-hole
plate 5.15 s. These browser acceptance timings have no paired baseline.

### Cam

The cam fast path spent 6.5 s of its 7.8 s native conversion in the build,
mostly `make_pipe_shell_law`:

| Stage | 1e-4 pipe | 5e-4 pipe |
|---|---:|---:|
| Detection (patches/measure/verify) | 43 ms | 47 ms |
| Wall | 19 ms | 19 ms |
| Swept wedge | 3,921 ms | 1,874 ms |
| Top cap | 1,284 ms | 760 ms |
| Sew | 786 ms | 874 ms |
| Orient | 123 ms | 73 ms |
| Volume | 371 ms | 257 ms |
| **Build** | **6,504 ms** | **3,859 ms** |
| **Conversion** | **7.79 s** | **4.86 s** |

The 5e-4 pipe keeps the same 4 faces, volume (7,559.523 mm³), Rust and native
judge values and OCP adaptive volume. At 1e-3 the swept shell does not close
and the engine falls back to 3,779 faces, so 5e-4 is the useful limit.
Browser cam conversion is 8.80 s after the change (13.5 s before).

### Dense box

The 1M-triangle block was not hitting the twelve-triangle box path, so the
general recognizer merged a million coplanar triangles:

| Stage | Before | After |
|---|---:|---:|
| STL read/weld | 489 ms | 527 ms |
| Recognition | 2,389 ms | **294 ms** |
| Judge | 114 ms | 114 ms |
| **Native conversion** | **3.22 s** | **0.94 s** |
| Browser | 6.48 s | **2.38 s** |

`boxy.rs` now has a dense-box pass: the largest triangle fixes one axis, the
largest perpendicular triangle the second, and every triangle must lie on
one of the six planes, cover its face's rectangle and match the box volume.
It accepts rotated boxes too and rejects a dense box with a missing triangle.

### Other cases

| Case | Native | Browser |
|---|---:|---:|
| Bracket fillet network (44 faces) | 13.9 s | **14–15 s** (blend-first; 55–59 s before the gate) |
| Bevel gear (12 faces) | 8.1 s | 12–13 s |
| Tube (13 faces) | 0.9 s | 2.2 s |
| Wavy freeform (4 faces, general recognition baseline) | 26–32 s | 118 s |

The bracket blend-first gate runs the blend candidate before the general
recognizer for a measured bracket-like mesh; the browser bracket is 14–15 s
instead of 55–59 s, and the general 487-face build is skipped. The gate is a
triangle-count/fill proxy and should be refined with a dihedral/small-strip
signature. The wavy spends 20.6 s in `ogeom-recon`; `sweeps = false` is much
faster but returns 12,288 faceted faces, so that is a kernel-side
optimization, not an engine switch.

### Dense planar reconstruction

The 602,560-triangle plate with two 0.8 mm through-holes was measured in
Node on the same Windows host. The table reports a single conversion per
version, using Rust release-profile WASM. The base reused the packaged WASM
from main. The branch build skipped post-link optimization.

| Two-hole plate | Base `f73c838` | Planar reconstruction |
|---|---:|---:|
| Total engine time | 373.56 s | 7.64 s |
| Triangle simplification | 367.75 s | Skipped |
| Faces | 14 planar faces after faceting | 14 reconstructed planar faces |
| Volume | 1,917.44 mm³ | 1,917.44 mm³ |
| Fidelity judge | Pass | Pass |

The local Chrome acceptance suite also measured the two-hole plate at
5.18 s, compared with 285 s in the preceding release-profile run. Both runs
skipped post-link optimization. The planar route checks supporting planes,
closure, topology, volume and fidelity. Dense curved meshes such as the
lumpy torus still use the error-budget route.

### Previous dense fallback measurements with an error budget

Local Chrome check on 2026-12-12 using the release-profile build without
post-link optimization. These are single runs, with other suites running on
the same machine. Treat them as validation measurements.

| Fixture | Browser time | Output |
|---|---:|---|
| Dense box, 1,000,000 triangles | 2.7 s | Six planar faces |
| Dense cylinder, 546,000 triangles | 6.6 s | Three analytic faces |
| Lumpy torus, 524,800 triangles | 56.6 s | Faceted solid with its center passage open |
| Thin plate, 602,560 triangles | 285 s | Faceted solid with both 0.8 mm through-holes open |

Open CASCADE imported the last three STEP downloads and confirmed the
openings and adjacent material for both faceted models. The flat plate is
a slow simplification case. The browser-deadline scan harness completed
the 4,000-triangle noisy-sphere proxy in 7.1 s and reported 73.4 MiB of Wasm
linear memory capacity. The 382k scan still needs a run.

### Historical dense fallback at a fixed triangle count

The following measurements used the original fixed 12,000-triangle target.
The current branch uses an error budget and validates the output topology.

#### Dense genus-two fallback (`hop.stl`, retested 2026-12-12)

Re-running the browser conversion on 2026-12-12 reproduced the table below
(75.6 s in the browser, byte-identical STEP to the native export).

A closed genus-two bracket with 1,046,556 triangles is decimated to 12,000
triangles, built as facets and judged against the original mesh:

| Stage | Native | Browser |
|---|---:|---:|
| STL read/weld | 0.49 s | 0.81 s |
| Simplify 1,046,556 → 12,000 | 41.5 s | 58.3 s |
| Faceted build (11,689 faces) | 0.12 s | 0.28 s |
| Volume | 0.33 s | 4.27 s |
| Judge against the original 1M mesh | 4.17 s | 7.46 s |
| STEP write + read-back | 0.94 s | 0.98 s |
| **Total** | **48.0 s** | **74.6 s** |

The simplifier reports a 0.0397 mm worst error; the judge reports 100% within
2 × tolerance and a largest gap of 0.081 mm. The STEP is 20.9 MB with 11,689
planar faces and one valid solid in OCP. The original mesh is kept only for
the judge and is not exported.

#### Dense genus 0/1 meshes (measured 2026-12-12)

Closed meshes at 500k+ triangles with genus 0 or 1 used to run every
primitive detector and then general recognition. On generated probes with
known genus (a 516,800-triangle lumpy sphere and a 524,800-triangle torus
with a modulated tube radius), the cylinder detector alone took 104–112 s
to reject, cam 56–109 s, tube ran past a 300 s timeout, and an exact
516,800-triangle sphere timed out in general recognition (all native).
They now try only the exact detectors whose cost stays flat at this size
(box, cone, torus, extrusion, revolution, and cylinder behind an `O(n)`
normal-bucket/azimuth/radius gate), then decimate to 12,000 triangles and
judge the faceted result against the original:

| Case | Before | After (native wall) |
|---|---|---|
| Lumpy torus, 524,800 tris, genus 1 | >300 s timeout in detectors | **28.7 s**, 11,887 faceted faces, judge pass |
| Lumpy sphere, 516,800 tris, genus 0 | >300 s timeout in detectors | **46.0 s**, 11,872 faceted faces, judge pass (rechecked) |
| Exact sphere, 516,800 tris, no GPU hint | >300 s timeout in recognition | **39.0 s** judged faceted; the browser hint keeps the exact sphere |
| Exact cylinder, 546,000 tris | 0.4 s detector, analytic | still analytic (3 faces) via the gate |
| Dense box, 1,000,000 tris | analytic box | unchanged |

One judge cost fell out of the sphere probe: exact far-point
re-measurement ran ~0.3 s per query against the 11,872-face shape (1,098
far points, ~330 s). It is now skipped when every face is planar (the BVH
triangle distance is already exact) and bounded by a far-points × faces
work budget otherwise; the sphere judge itself takes ~5 s including the
450k-point recheck.

## What was not changed

- Recognition order and the general kernel path are unchanged.
- The cam pipe tolerance is the only geometry change; it was verified against
  both judges and OCP.
- The dense box pass is a new exact fast path before the general recognizer.
- `sweeps = false`, `opt-level = "z"` and Cargo `strip = "symbols"` were
  measured and rejected: they lose quality, speed or wasm-bindgen's
  `target_features` respectively.

## Next candidates

1. Profile the finer fidelity check for the wavy spline result, and measure
   general recognition separately on freeform parts without a shared axis;
   this is the largest remaining kernel cost.
2. Measure the real 382k scan (below the 500k floor) and dense open or
   non-manifold meshes, which cannot take the closed-mesh decimation route
   yet; decide from timings whether a judged route should cover them.
   Dense closed genus 0/1 now decimates after the cheap exact detectors
   (see "Dense genus 0/1 meshes" above).
3. Profile the bevel loft/bore build and try fewer than nine profile
   segments if the volume rule and judges still pass.
4. SIMD128 is shipped (see the size table above). Next: measure relaxed-SIMD
   separately, and only adopt it with a non-relaxed fallback bundle.
5. Consider a lazily loaded general-recognition module if initial download
   matters more than total size; the fast paths and the general path can be
   split.

The blend-first gate reduced bracket conversion from 55–59 s to 14–15 s
with the same 44 faces and judge result. The gate still uses a triangle-count
and fill proxy.

## v1.5 optimization pass — 2026-12-25

Release-profile measurements on Windows (Rust 1.100.1, ogeom 0.24.3 with the
local `rust/vendor/ogeom-mesh` patch). Native figures are `mm-convert` engine
times; browser figures are local Playwright Chrome runs against the release
Wasm with the local server. Single runs unless a count is given; timings vary
between runs and machines.

### 1. Spline tessellation grid seeding (local `ogeom-mesh` patch)

The 50,820-triangle wavy wall used to spend all twelve refinement rounds on
the spline meridian because the initial three-point grid sampled only the
flat-looking endpoints and midpoint. The patched `ogeom-mesh/src/triangulate/grid.rs`
seeds each chart direction from spline knot spans and includes the midpoint
normal in the turn error, leaving all existing refinement, constraints and
verification unchanged.

| Wavy wall | Before (2026-12-25 baseline) | After (3 native runs) |
|---|---:|---:|
| Native total | 24,804.9 ms | 1,571–1,636 ms (median 1,608 ms) |
| Native judge | 24,481.7 ms | 1,228–1,270 ms |
| Native faces / kind | 4, spline revolution | 4, spline revolution |
| Judge certainty / recheck | 0.4 / yes | 1.0 / no |
| Judge p99 / max | 0.006104 / 0.007181 mm | 0.005858 / 0.007179 mm |
| STEP bytes | SHA-256 prefix `B16DF801B784…` | identical (`B16DF801B784…`) |
| Local Chrome conversion | (1.4 historical wall 52.43 s, 865.9 MiB) | 4,853–5,039 ms conversion; 4,931–5,457 ms wall; **108,134,400 B (103.1 MiB) Wasm memory** |

The browser verification run reports certainty 1.0, no recheck, the same
four faces and a passing judge. Native `mm-convert` writes byte-identical
STEP output.

### 2. Dense-mesh paths

- **Detector rejection gate.** The revolution detector now rejects a
  candidate axis early unless face normals lie in its meridian plane
  (`|n · (axis × radial)| ≤ 0.35`). Fast-profile per-detector timing on the
  524,800-triangle torus put `revolution` at 1,981 ms of 2,863 ms total
  detector time (cone 283 ms, extrusion 299 ms, cylinder gate 185 ms,
  torus 61 ms, box 56 ms); after the gate the detector total fell to about
  1.49 s in the same profile. In release, the full native torus kernel run
  now measures `recognize_ms` 956 ms (previously failed detectors were hidden
  in `recognize_ms = 0`) and 23,016 ms total (18,556 ms simplification,
  2,048 ms judge, 1,512 ms read-back), 17,309 faces, p99 0.02813 mm,
  max 0.05078 mm.
- **Judged source reuse.** The fidelity judge builds the source mesh surface,
  BVH, local curvature, deflection and noise once and reuses them for the
  finer recheck pass; `compare` no longer rebuilds them. The browser judge
  suites pass unchanged.
- **Guarded reducer now default (1.25×), with 60° feature locks.** Vertices
  on sharp creases are passed to `simplify_with_attributes` as
  `VertexFlags::LOCK` (no attributes; skipped when more than half the mesh
  would be pinned). The torus has no 60° creases and its output is
  byte-identical to the unlocked reducer. `hop.stl` (1,046,556 triangles)
  changes from 3,923 faces / 6.46 MB while accepting 0.2438 mm max to 5,169
  faces / 8.65 MB and 0.1545 mm max (p99 0.0676 → 0.0636 mm) with a 1.5
  error scale. The default is now error scale **1.25 then 1.0** before the
  kernel fallback (user/product decision on 2026-12-25). On the torus, 1.25
  gives **7,416 ms** release total (6,031 ms reduce/verify, 2,489 ms judge),
  25,592 faces, 47,305,706 B STEP, p99 0.02855 mm and max 0.05380 mm,
  matching the kernel's sampled accuracy (23,016 ms, 17,309 faces, 31.6 MB,
  p99 0.02813 mm, max 0.05078 mm). On `hop.stl`, default 1.25 gives 6,144
  faces, 10.32 MB STEP, p99 0.05377 mm and max 0.15164 mm.
  In local Chrome the same default 1.25 torus run measured 11.62 s wall
  (11.40 s conversion, 4.02 s judge, 0.60 s simplify), 25,592 faces, p99
  0.02855 mm, max 0.05380 mm, 621.3 MiB Wasm capacity (651,493,376 B;
  worker recycled after the job). The faster 1.5
  scale (opt-in comparison) gives 18,403 faces, 18,618 triangles,
  33,694,378 B STEP, p99 0.03892 mm, max 0.06475 mm, judge pass and
  **5,581 ms** release total (4,257 ms reduce/verify, 2,157 ms judge). Set
  `meshoptimizer: false` to use only the kernel reducer.
- **Timing accounting.** Detector time is now included in `recognize_ms`
  even when no fast path wins, so dense timings no longer report zero
  recognition time for rejected detectors.

### 3. Browser memory and transfer

- `web/rust-worker.js` no longer wraps the transferred input in another
  `Uint8Array`, removing a full-file copy in the worker.
- `Conversion::take_step()` moves the STEP buffer out of Wasm instead of
  cloning it through the `step` getter; the worker uses it before freeing.
- Idle conversion workers whose Wasm memory grew past 256 MiB are discarded
  (`rust-engine.js`). Measured in the local browser: a 1M-triangle dense
  block reports 535,035,904 B (510.3 MiB) Wasm capacity; after recycling,
  the next sample-block conversion uses a fresh worker reporting
  1,572,864 B (1.5 MiB).

### 4. Build outputs and acceptance

| File | 1.4 | 1.5 | Change |
|---|---:|---:|---:|
| Engine Wasm | 10,426,938 B | 10,426,214 B | -724 B |
| Engine gzip -9 | 3,889,057 B | 3,894,199 B | +5,142 B |
| Engine brotli q11 | 2,824,263 B | 2,826,123 B | +1,860 B |
| GPU Wasm / gzip / br | 234,641 / 98,726 / 80,783 B | unchanged | 0 |

`cargo test --release` passes 101 unit tests plus the block integration test
(on the final 1.25 default build). The 17 non-WebGPU browser suites pass
locally (the two WebGPU-only suites time out waiting for an adapter on this
headless machine; CI does not run them).
The Open CASCADE validator passes all seven exports, including the wavy wall
and bore at 0.0005 mm across 24 sections and the dense torus through-hole.

## Edge connectivity

Local release comparison on Windows, 2026-12-31, against `2b0c620`.
Rust 1.100.1, Binaryen 132 at `-O2`, Chrome 159.0.8154.113.

### Rationale and implementation

A [November 2026 connectivity study](https://www.sciencedirect.com/science/article/pii/S0965997826002012)
describes the locality benefits of compressed sparse rows for repeated reads
of fixed topology. [Meshoptimizer's simplifier](https://github.com/zeux/meshoptimizer/blob/master/src/simplifier.cpp)
also uses counts and offsets to construct adjacency. The browser engine
has a different query to answer. It needs every triangle incident to each
undirected edge, including the original direction of each use.

`edge_rows.rs` counts uses by the lower vertex ID and places them in one
contiguous buffer. Sorting each row by the other vertex and directed face
ID preserves multiplicities, winding and deterministic adjacency order.
High-valence lookups use binary search. On a 512 × 512 triangulated grid
the isolated native prototype grouped 787,456 edges in 7.5 ms versus
89.3 ms for a global tuple sort, with identical ordered records. This
single microbenchmark excludes STEP construction and verification.

Topology, sharp-region counting and crease locks now use this layout. The
fidelity check builds rows after welding and reuses them for orientation,
both curvature measures and, when required, scan noise. Winding changes
preserve undirected face incidence. The original direction bits are used
only before flipping faces. The judge takes ownership of the welded mesh,
avoiding a second copy. Tolerances, sampling, reducer settings, topology
and intersection checks, STEP re-import and the two-way verdict are unchanged.

### Output verification

Three paired native runs of each of the six benchmark cases produced
identical STEP bytes and identical reports excluding timing fields.
Comparing all 36 tracked fixtures once gave 33 byte matches. The three
cone fixtures also varied between runs of the unmodified binary. Three
additional exports per cone per build were re-imported with Open CASCADE
7.9.3.1. All 18 were valid single solids with the same face counts per
fixture, bounding coordinates agreeing within 4e-15 mm and volumes within
7e-13 mm³. The rotated cone's sampled maximum varied between 0.01114 and
0.01135 mm on the baseline. All repeat verdicts passed.

The optimized engine is 10,427,871 bytes raw, 3,893,193 bytes gzip and
2,826,724 bytes Brotli, compared with 10,426,214 / 3,894,199 / 2,826,123
for the control. The GPU Wasm is unchanged. The 102 unit tests and block
integration test passed. Open CASCADE validated seven browser downloads,
including both small holes in the plate, the torus opening and the wavy
surface and bore at 24 cross-sections.

### Reproduction and native controls

Run `python web/tests/prepare_fixtures.py` and build each revision with
`cargo build --release --manifest-path rust/mesh-mix-engine/Cargo.toml --bin mm-convert`.
Use `mm-convert --meshoptimizer input.stl output.step` on the fixtures in
`output/playwright/`. Keep both executables, alternate candidate and control
on the same file and compare the report, STEP file hash and stage times.

Native medians in milliseconds over three runs per revision. Wasm
optimization was still active during these controls, so the timings are
sensitive to contention. Use the separate browser comparison below for the
user-facing impact.

| Fixture | Total before | Total after | Judge before | Judge after | STEP faces |
|---|---:|---:|---:|---:|---:|
| Lumpy torus | 9793 | 7633 | 3216 | 1263 | 25,592 |
| Thin plate with holes | 8421 | 2373 | 5046 | 786 | 14 |
| Dense cylinder | 5163 | 2485 | 2967 | 768 | 3 |
| Dense block | 1558 | 1531 | 173 | 197 | 6 |
| Wavy wall | 3013 | 2772 | 2385 | 2043 | 4 |
| Flanged bushing | 89.7 | 82.1 | 56.2 | 51.6 | 6 |

### Chrome comparison

Build both versions with `rust/xtask` in release mode. Use the same UI
and swap both `mesh_mix_engine.js` and `mesh_mix_engine_bg.wasm` together.
Use a fresh page per conversion with WebGPU disabled to isolate the engine.
For each fixture run the control then the candidate, and repeat with the
order reversed. Read `window.meshMixLastResult.report.timings` and
`window.meshMixLastResult.wasmMemoryBytes` after the download appears.
Times below are means of two runs per version and exclude page load,
worker startup and preview rendering. Capacity is Wasm linear memory at
completion and excludes the JS heap. These are local observations on a
shared machine. Small changes can be timing noise.

| Fixture | Total ms before → after | Change | Judge ms before → after | Wasm MiB before → after |
|---|---:|---:|---:|---:|
| Lumpy torus | 23,845 → 16,832 | −29.4% | 9754 → 4184 | 621.3 → 585.2 |
| Thin plate with holes | 8219 → 5765 | −29.9% | 4603 → 2202 | 351.6 → 360.8 |
| Dense cylinder | 11,340 → 9466 | −16.5% | 5818 → 3764 | 300.1 → 337.6 |
| Dense block | 3281 → 3377 | +2.9% | 239 → 284 | 510.2 → 510.2 |
| Wavy wall | 8133 → 7831 | −3.7% | 6452 → 6116 | 103.1 → 101.9 |
| Flanged bushing | 369 → 374 | +1.3% | 200 → 202 | 17.6 → 17.6 |

The torus, plate and cylinder improved in both orders. The torus
measurements varied considerably, from 31.49 to 20.69 s in the first
pair and from 16.20 to 12.97 s in the second (control to candidate).
The block took slightly longer both times. The wall and bushing changed
direction between pairs. The cylinder and plate used 37.5 and 9.2 MiB
more Wasm capacity respectively. The largest measured capacity across
the six cases fell by about 36 MiB.

Both orders preserved face count, volume, one STEP solid, judge acceptance,
p99 and sampled maximum deviation for each fixture. The torus retained
25,592 faces, p99 0.02855 mm and maximum 0.05380 mm. All 19 browser suites
passed locally, including WebGPU preflight, the sphere hint and the
Canvas-only fallback. The GPU tests open Renderer details to inspect the
same statistics and the fallback tests dispose of their WebGPU overrides.
