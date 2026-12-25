# Faster browser STL to STEP conversion

Research and measurements, 25 December 2026 · repository revision `79210f6` · Windows, release build, Rust 1.100.1, ogeom 0.24.3

## Engineering decision

There are three separate problems. Dense curved meshes spend time reducing triangles and building or reading thousands of STEP faces. The wavy wall is already recognized in a fraction of a second but expensive to verify. A general free-form part may lack a useful patch layout in the first place. Prioritize these experiments in order.

| Priority | Target | First test | Success measure |
|---|---|---|---|
| 1 | Spline verification | Seed the grid at spline spans, then parallelize refinement within a face | Lower judge time with unchanged acceptance and four STEP faces |
| 2 | Dense closed solids | Compare guarded reduction with feature locks and profile rejected detectors | More accepted files per minute at the agreed accuracy |
| 3 | Multicore browser | Connect the kernel's worker pool in a separate SIMD build | Lower cold and warm conversion times across real workloads |
| 4 | Free-form parts | Fit connected spline patches to the full-resolution source | More valid smooth solids, fewer facets and no lost openings |
| 5 | GPU | Batch high-volume residuals and candidate generation | Wall-time win after transfers, with a reliable CPU path |

## What the converter does today

- [Routing](../rust/mesh-mix-engine/src/lib.rs) uses a 500,000-triangle threshold for closed dense parts. On that route, only a single shell with fewer than two handles tries the exact primitive sequence. A single shell can still try planar reconstruction. Dense reduction then targets at most 48,000 triangles. An open or non-manifold part can miss this route entirely.
- [The optional reducer](../rust/mesh-mix-engine/src/guarded_facets.rs) already uses pure Rust meshoptimizer with absolute error and light regularization. It proposes an index set using relative f32 positions, restores original f64 vertices and verifies the STEP. Only single-shell dense candidates qualify. The default native CLI uses the kernel reducer. [The web README](../web/README.md) documents how to opt in.
- [The worker](../web/rust-worker.js) keeps conversion off the UI thread. The synchronous Wasm call runs on one worker. [The build](../rust/xtask/src/main.rs) already enables SIMD128. Parallel compilation, concurrent preview and multicore conversion are distinct.
- [The fidelity check](../rust/mesh-mix-engine/src/fidelity.rs) samples both ways, uses exact CAD evaluations for shape samples when available, checks normals and per-face faults, and may retessellate at half the chord tolerance with up to 450,000 requested samples per side. The source can be shared across those passes. The two CAD tessellations differ.

## Reproduced measurements

The table reports native engine `timings.total_ms` in seconds, excluding command startup, file I/O outside the converter and browser overhead. Wavy used three separate processes per configuration in order 1, 4, 4, 1, 1, 4. Torus used one run per setting. The machine exposed 12 logical processors. These results do not predict a browser speedup.

| Generated input | 1 thread | 4 threads | Main cost on 1 thread | Result |
|---|---:|---:|---|---|
| Wavy wall, 50,820 triangles | 25.71 s median | 25.45 s median | 25.41 s judge, 0.22 s recognition | 4 faces, including one spline revolution |
| Lumpy torus, 524,800 triangles, kernel | 23.81 s | 24.40 s | 16.33 s simplification, 2.39 s judge | 17,309 planar faces |

Wavy ranged from 23.70 to 27.67 s at one thread and 24.49 to 26.68 s at four. The 1% median difference is inside the observed variation. The torus difference is also inconclusive. The historical 38.60 to 22.92 s four-thread improvement in [PERF.md](../rust/mesh-mix-engine/PERF.md) was an isolated region pipeline. The current spline shortcut skips that pipeline.

Within each fixture the native STEP bytes matched across thread counts. Open CASCADE 7.9.3.1 independently imported one valid solid for each unique output. The wavy wall passed the repository's 24-section bore and wall check at 0.0005 mm. The torus had 17,309 faces and an unobstructed centre. Its imported volume was 38,361.48 mm³, 0.237% below the ideal smooth generator. The smooth reference is 2π² × 30 × 8² × (1 + (0.16² + 0.06²)/2), from integrating the variable circular cross-section. That reference includes no input tessellation error. The engine compares with the actual STL.

### What the new probes isolated

The extra counters below came from a separate instrumented build, one run per cell. Wavy measured 28.38 s on one thread and 30.15 s on four in this pair. Use the stock medians above for overall performance. The probe isolates the expensive calls.

| Wavy wall, coarse and fine passes combined | 1 thread | 4 threads |
|---|---:|---:|
| CAD tessellation via `triangulate_with_faces` | 23.59 s | 27.31 s |
| CAD triangle BVH build | 1.54 s | 0.77 s |
| Both directions of batched nearest-point queries | 1.53 s | 0.52 s |
| Exact shape sampling including normals | 0.76 s | 0.53 s |

Both runs generated 316,042 face triangles initially and 859,016 on the finer check. Zero far-point corrections were requested. The final scattered wrong-way share was 0.787%, coherent wrong-way share zero and certainty 0.4. Keep the recheck. Speeding up every nearest query to zero cost would have saved only about 5.4% of this one-thread run. The dominant work is inside tessellation.

**An experiment that did not establish a speedup.** The judge only uses the individual faces. I tested `ogeom::mesh::face_meshes_for` in place of `triangulate_with_faces` inside the native comparison, keeping the same deflection and face order, returning an error for a failed face, and leaving STEP read-back intact. All six wavy results matched the original STEP bytes and full judge values. One-thread median was 29.81 s (25.12–30.29), four-thread median 23.42 s (22.75–29.84). The tests ran in different blocks, with overlapping ranges and no consistent improvement. Most of the tessellation time persisted. Skipping whole-shape welding alone is a low priority.

For the **optional Rust reducer** the instrumented torus runs took 9.52 s (one thread) and 7.96 s (four). They produced identical STEPs with 18,618 reduced triangles and **18,403 STEP faces** after construction. OCP confirmed one valid solid, a clear centre and volume 38,339.10 mm³. The outputs passed the judge but changed p99 from 0.02813 to 0.03892 mm and max from 0.05078 to 0.06475 mm versus the kernel. The reported tolerance was 0.05420 mm. The judge is percentile-based, so a pass is not a maximum-distance guarantee.

The complete one-thread dense topology call cost **60 ms**, unsuccessful exact detectors **3.38 s**, optional reduction including its initial checks **0.24 s**, judge **2.86 s** and STEP read-back **1.58 s**. On four threads topology took 51 ms and detector rejection 3.09 s. These are native measurements. The detector chain is the next dense target once fast reduction is enabled. Time each detector separately, share bounds and face data, and test cheap necessary conditions for rejection. A sample can put a detector first in the queue. It cannot establish that a legitimate exact match is impossible. Keep established winner order and full verification.

## Highest-value experiment for the wavy wall

The pinned kernel's `ogeom-mesh/src/triangulate/grid.rs` already refines by sag, and `region.rs` builds a constrained Delaunay triangulation and repairs chords. The kernel can distribute faces. One complex face still dominates a four-face model. Split work **within that face**. After improving the starting grid, test parallel evaluation of independent edge midpoints, normals and chord residuals, then apply refinement requests in deterministic order. Preserve exact predicates and the current seam and trim handling. The kernel's native `OGEOM_DEBUG=mesh` diagnostic reports boundary, interior and refinement times.

**The first change to test is better initial sampling of the spline profile.** A separate one-thread run with mesh diagnostics showed that the outer face used all 12 refinement rounds in both passes. In the first pass, 1,663 initial vertices grew to 157,896 in 4.76 s of refinement. In the finer pass, 5,371 grew to 429,255 in 14.50 s. The final round still added 21,765 vertices. The STEP bytes remained identical. This makes the initial grid and repeated scans of the triangulation higher priorities than optimizing edge grouping.

There is a specific reason to suspect undersampling. The kernel's initial directional test divides the range into two halves and checks midpoint sag and endpoint normal turn for each half. On this two-period spline, OCP measured radii near 10 mm at 0%, 25%, 50%, 75% and 100% of the profile. The midpoint discrepancies in the two halves were only about 0.000031 mm and endpoint normal turns were below 0.00027 rad, well below the 0.5 rad angular setting. At 12.5% and 37.5% the radii are **11.50 and 8.50 mm**. The initial probes miss both extrema. Later refinement does much more work. This is a measured sampling gap and a hypothesis for the runtime, pending a controlled change.

First test seeding from nonempty knot spans, split further at identified extrema, and bound each span with derivative or control-polygon information. Keep existing refinement and verification. Compare initial rows, repair rounds, triangles, time and memory. Include off-phase waves, higher frequencies, nearly flat profiles and rotated controls. If scans still dominate, mark only changed triangles and their affected neighbors for reconsideration, with a full reference pass to detect missed updates.

### A smaller, bounded candidate mesh for a surface of revolution

For an untrimmed full-turn outer wall, evaluate the spline meridian once per row, precompute angular rotations, and connect adjacent rings deterministically. Restrict the first experiment to a verified regular profile away from the axis. Handle the periodic seam once. Share cap samples and keep UV coordinates, winding and analytic normals. Leave trimmed, singular, folded and unsupported cases on the current tessellator. The [2026 study of shared-curve compatibility](https://www.sciencedirect.com/science/article/pii/S0097849326001780) is useful for synchronizing edges before refining multiple patch interiors.

I checked the actual STEP with OCP. Its outer meridian is a non-rational cubic with 55 poles. A conservative interpolation estimate for triangles in one angular and profile-parameter cell is

```text
position error ≤ R Δu² / 8 + D Δu Δv / 4 + E Δv² / 8
```

Here R bounds radius, D bounds the radial component of the first profile derivative, and E bounds the norm of the second derivative. The spline control polygons for the curve and its two derivatives give bounds of 11.50071, 1.58220 and 1.64849 respectively, rounded up. The formula follows by Taylor expansion about the barycentric parameter point. The linear terms cancel. Each parameter's weighted variance is at most one quarter of its squared range, and Cauchy-Schwarz bounds the mixed term. These are geometric estimates, without a floating-point rounding certificate.

| Pass | Current requested chord | Trial angular × profile intervals | Outer wall triangles only | Estimated position bound | Largest sampled OCP discrepancy |
|---|---:|---:|---:|---:|---:|
| First | 0.004246 mm | 220 × 160 | 70,400 | 0.003179 mm | 0.002331 mm |
| Finer | 0.002123 mm | 300 × 224 | 134,400 | 0.001666 mm | 0.001222 mm |

The spot check evaluated edge midpoints and both triangle centroids in one angular sector for every profile interval. Rotation repeats that sector. For the same outer wall alone the kernel diagnostic counted 315,530 and 857,992 triangles respectively. The trial grids would use about 78% and 84% fewer outer triangles, before imposing seam and boundary constraints. No runtime gain has been measured for these grids. This calculation demonstrates a promising candidate density only. The complete mesher must also satisfy angular limits, aspect, boundary compatibility, trims, normal checks, per-face attribution and the full judge. A new triangulation changes the sampling distribution. Require explicit quality review before adopting it.

## Dense meshes and free-form geometry

### 1. Spend the reduction budget where it changes the STEP

The existing fast reducer is the first dense option to evaluate. Historical single-run Chrome figures in [PERF.md](../rust/mesh-mix-engine/PERF.md) show **39.93 → 12.88 s** on the torus and **72.77 → 14.08 s** on the 1,046,556-triangle hop mesh. Those paired timings used the earlier JS/Wasm module. The subsequent Rust port matched the torus export size. In the torus comparison the 1.5 setting increased p99 deviation from 0.0281 to 0.0389 mm and Rust linear memory capacity from 423 to 527 MiB. Hop p99 increased from 0.0451 to 0.0676 mm. Keep this opt-in pending a quality decision.

- Keep the current 1.5 → 1.0 → kernel order as the control. Test feature protection on boundaries, bore rims, thin ribs and sharp creases using [meshoptimizer's simplification options](https://github.com/zeux/meshoptimizer) as a reference. The pinned [Rust port](https://github.com/Tavrin/meshoptimizer-rs) exposes `simplify_with_attributes` and `VertexFlags::LOCK`. The current call uses position-only simplification. The crate’s SIMD kernels target codecs and related operations, while its parallel batch API schedules independent jobs. Neither switch alone parallelizes this single reduction.
- Measure reduction, compacting, topology, intersections, face construction, writing, read-back and judging separately. `meshoptimizer_ms` includes verification and retries and overlaps other fields. Summing it with the stage fields double counts work. Also time failed detectors, which can currently consume time while `recognize_ms` stays at zero.
- When a coarse proposal fails locally, try retaining more detail only in implicated source regions plus a boundary halo. Track the mapping back to source triangles, constrain interfaces and validate the whole reassembled result. If the mapping or seam cannot be proved, retain today's full retry. Compare against [FA-QEM, May 2026](https://arxiv.org/abs/2605.14029) for boundary and normal penalties and [CGAL's conservative envelope filter](https://doc.cgal.org/latest/Surface_mesh_simplification/) for rejecting unsafe local collapses. Neither metric proves two-way fidelity.
- For inputs below 500k and open meshes, first log edge incidence, shells, region count, curvature, sampling noise, repair work and detector times. Test a second eligibility check after successful repair. Preserve the repair report and use the repaired, oriented geometry for comparison. A large opening is never evidence for an automatic planar cap. Avoid moving the threshold globally.

### 2. Fit smooth surfaces before committing to thousands of facets

The current general recognizer already attempts spline patches. Its [region diagnostics](https://docs.rs/ogeom-recon/latest/ogeom_recon/mesh_solid/struct.MeshSolidReport.html) distinguish non-disk, narrow and unverified regions. Collect those counters in a native probe to identify why fits fail. On the dense faceted branch the engine explicitly disables patch fitting.

1. Preserve verified primitives, sharp boundaries and hole loops. Use a reduced proxy only to suggest segmentation. Transfer labels to full-resolution triangles and refit against original coordinates. Keep a time and memory budget per candidate.
2. Start with a non-axisymmetric, smooth four-sided surface over a planar base. Add a second test with a smooth join and a third with a crease. Fit a small spline control grid and refine spans with high residuals. Hold out samples near trims and high curvature. Split folded charts and regions with holes into disk-like pieces without filling holes.
3. Use [ogeom's network fitter](https://docs.rs/ogeom-fit/latest/ogeom_fit/network/index.html), already re-exported in the pinned kernel. `fit_network` takes a supplied patch layout and fits shared boundary poles. [`fit_loop_quads`](https://docs.rs/ogeom-fit/latest/ogeom_fit/network/fn.fit_loop_quads.html) needs sides, spokes and points for a loop. Inspect `worst_gap`, `worst_tangent` and per-patch residuals. Preserve creases. The result is a shell, so assembling a closed, consistently trimmed solid remains a separate task.
4. Test a periodic variable-radius tube next. The generated lumpy torus supplies a known answer. Split the periodic directions at shared seams and verify the central opening. Compare success rate, face count, output bytes, p99, max, volume and full elapsed time against both faceted controls. A smaller file can still take longer to make.
5. Reject self-intersections, missing trims, flipped or folded patches, extra shells or lost handles. Keep the current judged route available and disclose any faceting. A successful surface fit alone is insufficient for STEP acceptance.

**References for implementation.** [SurfaceCraft](https://github.com/d0pawlus/SurfaceCraft) shows a Rust/Wasm workflow for single-region fits and quad networks. [PCL](https://pointclouds.org/documentation/tutorials/bspline_fitting.html) demonstrates iterative B-spline fitting and trimming with a roughly planar initialization. [Variational curve approximation, July 2026](https://pubmed.ncbi.nlm.nih.gov/41921159/) suggests fitting shared cuts and closed loops under constraints. [mesh2cad](https://github.com/gregfranco/mesh2cad) is an external comparison using Python and OCP. [Autodesk DualBrep](https://github.com/AutodeskAILab/DualBrep) is useful for studying segmentation and rebuilding, but its GPU inference stack and variable sealing success make it a poor fit for a deterministic local converter. Keep OCP test-only and all models on-device.

## Multicore and WebGPU implementation plan

**Two Wasm builds.** Keep the present single-threaded SIMD128 bundle. Build a second optimized, shared-memory SIMD128 variant under its own path and build stamp. Keep the release profile, pin a compatible Rust toolchain and bindgen CLI, and test the atomics, bulk-memory, shared-memory maximum and rebuilt standard library required by [wasm-bindgen-rayon](https://github.com/RReverser/wasm-bindgen-rayon). Accept more download bytes where measured time or successful conversions improve. Select one module before inspection and reuse it for conversion. Avoid fetching both on a normal run.

**One supervisor and one shared model.** Initialize the pool once from the existing conversion worker. Bridge Rayon to [`ogeom::core::parallel::Pool`](https://docs.rs/ogeom-core/latest/src/ogeom_core/parallel.rs.html) via `set_pool`. The kernel's ordered mapping already covers batched BVH work and parts of reconstruction. Adding Rayon alone leaves these hooks unwired. Test 1, 2 and 4 compute workers first, cap by available cores and measured memory, and keep progress messages on the supervisor. Preserve deterministic sample generation, ordered outputs, tie selection, summation order and cancellation. Exercise immediate cancellation, timeout and a second conversion for orphaned workers or retained memory.

**Hosting.** Use [cross-origin isolation](https://developer.mozilla.org/en-US/docs/Web/API/Window/crossOriginIsolated) on the loopback server and a static test host with configurable response headers. Set `Cross-Origin-Opener-Policy: same-origin` and `Cross-Origin-Embedder-Policy: require-corp`. Check `crossOriginIsolated`, `SharedArrayBuffer`, [Wasm thread support](https://github.com/GoogleChromeLabs/wasm-feature-detect) and successful pool startup. Ensure worker imports and nested workers comply with the existing self-only CSP and the server's asset allowlist. Keep the baseline on GitHub Pages where response headers cannot be set directly. [A service worker workaround](https://github.com/gzuidhof/coi-serviceworker) adds reload and caching complexity. A [static host with custom headers](https://developers.cloudflare.com/pages/configuration/headers/) is cleaner for a trial. No hosting change is required to keep today's app working.

| GPU experiment | What to transfer | CPU responsibility and stop condition |
|---|---|---|
| Edge grouping | Welded u32 corner indices, then compact paired edge or adjacency records | Verify correct pairs and orientation, vertex sharing, shell connectivity and Euler handles. Compare against production Rust including transfer. Stop if end-to-end wall time does not improve. |
| Nearest-triangle hints | Packed positions relative to a local origin and batches of queries. Return triangle IDs. | Recompute each proposed distance in f64 to seed an upper bound. Traverse the exact CPU BVH for all potentially closer or tied triangles. Invalid IDs or device loss use normal traversal. Skip if pruning saves less than dispatch plus read-back. |
| Regions and fitting | Per-tile normal histograms, curvature candidates or residual summaries | Refit and verify on full-resolution f64 geometry. No GPU result alone accepts, rejects or changes a STEP. |

The [existing WebGPU experiment](../web/tests/browser-gpu-topology-bench.js) compared 18.0 ms GPU grouping with 218.8 ms for a JavaScript Map on the torus. The shared indexing step took another 317.1 ms. These figures exclude the remaining topology test. The current Rust path uses sorted edge keys and union-find. Reuse Rust's welded index space. The synchronous Wasm call cannot simply await a GPU buffer. Prototype a staged worker interface that yields at a batch boundary, then resumes with validated hints.

Study [WebGPU-Radix-Sort](https://github.com/kishimisu/WebGPU-Radix-Sort) and [GPUPrefixSums](https://github.com/b0nes164/GPUPrefixSums) for sorting and compacting work lists. [three-mesh-bvh](https://gkjohnson.github.io/tools/docs/three-mesh-bvh/webgpu/) provides WGSL closest-point examples, and [FCPW](https://github.com/rohan-sawhney/fcpw) provides a CPU/GPU traversal reference. Check [device limits](https://developer.mozilla.org/en-US/docs/Web/API/GPUSupportedLimits) and tile buffers to fit. Standard [WGSL](https://www.w3.org/TR/WGSL/) arithmetic cannot be assumed to reproduce Rust f64 predicates.

### Research worth benchmarking separately

| Reference | Useful idea | Caution |
|---|---|---|
| [WebGPU STEP tessellator](https://github.com/prakashsanker/step-gpu-tesselator) | Polygon triangulation and GPU batching | Its renderer handles a different task from exact trimmed spline reconstruction. |
| [P2M++ (2026)](https://arxiv.org/abs/2605.00429) and [P2M code](https://github.com/Martin-JC-Xu/P2M) | Precompute candidate neighborhoods for repeated distance queries on the same mesh | Include preprocessing and index memory. The linked code is the earlier P2M method. |
| [Certified GPU Hausdorff (2026)](https://github.com/fhp-transient/gpu-hausdorff) | Independent lower and upper bounds for directed mesh distances, run both ways on test assets | CUDA/C++ reference. A triangulated STEP comparison also has chord error. It does not cover normal or per-face checks. |
| [PaMO](https://github.com/SarahWeiii/pamo) and [CuMesh](https://github.com/JeffreyXiang/CuMesh) | Study batches of independent collapses, conflict handling and intersection avoidance | Native GPU approaches. Remeshing can change holes or move thin walls. Verify licensing and geometry before reuse. |
| [WebGPU Inspector](https://github.com/brendan-duncan/webgpu_inspector) and [bindgen debug information](https://wasm-bindgen.github.io/wasm-bindgen/reference/debug-info.html) | Diagnose pass costs and Wasm stacks in local profiling builds | Re-measure shipping release bundles without diagnostic overhead. |

## Memory, measurement and release gates

1. **Reduce peak live data.** The current picker permits 60,000,084 bytes, or 1,200,000 binary triangles. [app.js](../web/app.js) reads a local file during inspection and again for conversion. Measure returning the inspected ArrayBuffer by transfer and reusing it for preview and conversion with a selection token. Discard it on replacement or cancellation. Avoid duplicating the entire input per CPU worker.
2. **Reuse only invariant data.** Per conversion, consider retaining the oriented source surface, its BVH, area distribution, noise, deflection and thinness when a recheck or another candidate uses identical mesh, weld, tolerance and clean-mode settings. Keep the finer CAD mesh, its BVH and new sample stream separate. Drop temporary hit arrays and buffers promptly. Bench memory alongside CPU time. On wavy the source BVH build alone is too small to justify a large cache.
3. **Separate download size from capacity.** The recorded release engine is about 10.43 MB raw and 2.82 MB Brotli. [Wasm32 addressing](https://v8.dev/blog/4gb-wasm-memory) caps a linear memory at 4 GiB, with practical limits often lower. Extra code bytes cannot fix large allocations. Track linear memory high-water marks, browser heap, peak process memory, GPU allocations and STEP bytes separately. The worker's `wasmMemoryBytes` is capacity at reporting time. Test recycling a worker after unusually large jobs. Keep the current file cap until larger inputs pass memory and cancellation tests.
4. **Build a representative matrix.** Include tiny block, exact dense cylinder, million-triangle box, lumpy torus, thin-hole plate, wavy wall, filleted bracket, bevel gear, non-axisymmetric spline, noisy scan, open shell, non-manifold input, and matched tessellations just below and above the dense threshold. Add large world-coordinate offsets and very thin features for GPU precision tests. Keep sensitive models local.
5. **Measure the user experience.** Start with the existing [browser benchmark](../web/tests/browser-bench.js), [wavy](../web/tests/browser-judge-wavy.js), [dense](../web/tests/browser-dense.js), [worker recovery](../web/tests/browser-rust-recovery.js) and [GPU fallback](../web/tests/browser-gpu-fallback.js) cases. Run separate cold and warm trials in alternating order. Report median and range for small samples, p95 only with enough trials. Include compilation, pool creation, GPU upload, dispatch and read-back, download readiness, failures and timeouts. Report how many files produce acceptable solids.
6. **Keep acceptance unchanged.** Compare all non-timing report fields, including method, face kinds and counts, topology, volume, worst points, p99/p999, normal errors, per-face faults and recheck status. For equivalence work require identical geometry and deterministic verdicts. For a new representation require an explicit quality decision. Run the full Rust and browser suites, release Wasm and independent [Open CASCADE import](../web/tests/verify_step_import.py) before shipping. No silent fallback or weaker judge.

### Reproducing the baseline

From the repository root in PowerShell, with the toolchain installed and the generated test fixtures prepared, run the following. The native CLI uses the default reducer.

```powershell
cargo build --locked --release --manifest-path rust/mesh-mix-engine/Cargo.toml --bin mm-convert
$study = New-Item -ItemType Directory -Path (Join-Path 'output' ([guid]::NewGuid().ToString()))
$oldThreads = $env:OGEOM_THREADS
try {
    foreach ($case in @('wavy', 'lumpy-torus')) {
        $order = if ($case -eq 'wavy') { 1,4,4,1,1,4 } else { 1,4 }
        $trial = 0
        foreach ($count in $order) {
            $trial++
            $env:OGEOM_THREADS = "$count"
            $stem = Join-Path $study.FullName "$case-$trial-$count"
            $report = & .\rust\mesh-mix-engine\target\release\mm-convert.exe "output/playwright/$case.stl" "$stem.step"
            if ($LASTEXITCODE -ne 0) { throw "Conversion failed for $case" }
            $report | Set-Content -Encoding utf8 "$stem.json"
            ($report | ConvertFrom-Json).timings
            Get-FileHash "$stem.step"
        }
    }
} finally {
    $env:OGEOM_THREADS = $oldThreads
}
```

The separate diagnostic builds were native-only scratch binaries made from this revision with the same locked dependencies and release profile. They called `convert_scaled_stl` at scale 1 with an empty hint, no preview and the optional reducer enabled. They timed topology, the complete detector call and each stage of `compare` with a monotonic clock. No instrumentation was added to the browser library. These probes are research evidence only. No browser speedup or change to production behaviour is claimed.

## Implementation check — 2026-12-25 (v1.5)

The findings above were reproduced on the same Windows machine, then the
following changes were implemented and verified:

- **Spline verification (priority 1).** Added `rust/vendor/ogeom-mesh`
  (patched `ogeom-mesh` 0.24.3): grid directions are seeded from spline knot
  spans and `cell_error` includes the midpoint normal turn. Wavy wall native
  total fell from 24.80 s to 1.57–1.64 s (median 1.61 s) with byte-identical
  STEP bytes and judge certainty 1.0 without recheck; local Chrome conversion
  is 4.85–5.04 s (4.93–5.46 s wall) with Wasm memory 865.9 → 103.1 MiB. The
  judge also reuses its source-mesh surface, BVH and curvature/noise data
  across the optional finer recheck. The multicore/parallel-refinement and
  surface-of-revolution grid experiments remain future work; seeding removed
  the observed bottleneck without a browser thread pool.
- **Dense closed solids (priority 2).** Profiled rejected detectors on the
  dense torus (fast profile: revolution 1.98 s of 2.86 s) and added a
  meridian-tangent rejection gate to the revolution detector; release
  `recognize_ms` is now counted for failed detectors and reads 0.96 s on the
  torus (23.02 s kernel total, 17,309 faces). The opt-in guarded reducer now
  locks vertices on creases sharper than 60°: on `hop.stl` max deviation
  improves 0.2438 → 0.1545 mm (p99 0.0676 → 0.0636 mm) at 5,169 vs 3,923
  faces and 8.65 vs 6.46 MB; the unlockable smooth torus stays byte-identical
  (release opt-in 5.58 s, 18,403 faces, p99 0.0389 mm vs kernel 23.02 s /
  17,309 faces / 0.0281 mm). An exploratory scale sweep confirmed the earlier
  trade-off: scale 1.25 gives 25,592 faces, 45.1 MB, p99 0.02855 mm, max
  0.05380 mm (kernel-equivalent accuracy); scale 1.5 stays fastest/smallest.
  The maintainer decision for v1.5 is to enable the reducer by default at
  error scale 1.25 (retrying 1.0), with `meshoptimizer: false` to opt out.
  Native release: torus default 1.25 = 7.42 s, 25,592 faces, 47,305,706 B
  STEP, p99 0.02855 mm, max 0.05380 mm; hop default 1.25 = 7.22 s, 6,144
  faces, p99 0.05377 mm, max 0.15164 mm.
- **Browser memory and build (priority 3/5 work not done).** Removed the
  worker's duplicate input copy and the STEP getter clone (`take_step`), and
  discarded idle workers whose Wasm memory exceeds 256 MiB (measured: dense
  block 510.3 MiB → next conversion in a fresh 1.5 MiB worker). Engine Wasm:
  10,426,214 B raw / 3,894,199 B gzip / 2,826,123 B brotli. Multicore Wasm,
  GPU batching and free-form patch-network fitting were left as research:
  the measured gains in the report are unproven or require hosting changes,
  and the spline bottleneck is already removed.
- **Acceptance unchanged.** 101 Rust tests plus the block integration test,
  17 non-WebGPU browser suites and the Open CASCADE validator pass (the two
  GPU-only browser suites time out in this headless environment waiting for a
  WebGPU adapter). Native wavy STEP hash and browser test expectations are
  unchanged.
