# Phase 5 research — mesh-to-STEP projects and performance ideas

Research date: 2026-12-10. This is a design survey, not a code import. No
third-party code has been copied into the repository.

## What was surveyed

GitHub projects and engines that convert STL/mesh data into STEP or editable
B-rep solids, plus the algorithms they use for segmentation, fitting, merging
and browser/Wasm performance.

### Direct converters

| Project | Approach | What to learn |
|---|---|---|
| [BlinkingSun/stl2step](https://github.com/BlinkingSun/stl2step) | C++/OCCT, MIT; faceted B-rep + analytic recovery; browser Wasm | A tessellated arc is evidence, not noise. Group strips first, rebuild the 2D profile, then make faces analytic. |
| [tommasobbianchi/mesh2step](https://github.com/tommasobbianchi/mesh2step) | Python/OCP, MIT; faceted B-rep with shared topology | Never build one face per triangle and sew afterwards. Share vertices/edges during construction. |
| [d0pawlus/SurfaceCraft](https://github.com/d0pawlus/SurfaceCraft) | Rust, MIT/Apache-2.0; scan-to-CAD, parallel segmentation, BVH/kd-tree, NURBS, Wasm threads | Best permissive architectural reference: batch merge, refused-pair cache, parallel seeds, bucketed weld, guarded decimation. |
| [h0witzer/Untessellator](https://github.com/h0witzer/Untessellator) | JS/OCCT Wasm, MIT; repair → face groups → fit → knit | Browser group→fit→knit architecture; its own docs warn large meshes take minutes. |
| [boromyr/STL2STEP](https://github.com/boromyr/STL2STEP) | Python/OCP, MIT; local refit edits | Fail-closed local edits: keep the solid closed/valid and volume/area consistent after each merge. |
| [David-Feldt/breptile](https://github.com/David-Feldt/breptile) | Python, MIT; analytic surfaces with verification | Every fit verified; fallbacks reported instead of hidden. |
| [clucraft/resurface](https://github.com/clucraft/resurface) | TypeScript/OCCT Wasm, no license | Product performance reference only; no code copying. |
| [ghadinehme/CADFit](https://github.com/ghadinehme/CADFit) | Python, CC BY-NC 4.0 | Residual/IoU refinement idea only; non-commercial license. |
| [slugdev/stltostp](https://github.com/slugdev/stltostp) | C++, BSD-4-Clause; direct faceted STEP writer | Fast faceted fallback; the advertising clause is AGPL-incompatible, so inspiration only. |

### Engines and libraries

| Project | License | Lesson |
|---|---|---|
| [ogeom-rs](https://github.com/gilbertorconde/ogeom-rs) | LGPL-2.1 | Current kernel. It already has a deterministic parallel pool and the region merge/split/widen pipeline. |
| [solidcore](https://github.com/tangency-labs/solidcore) | Apache-2.0 | Alternative Rust B-rep kernel; useful architecture comparison. |
| [truck](https://github.com/ricosjp/truck) | Apache-2.0 | Rust CAD kernel; API/architecture comparison. |
| [OCCT](https://github.com/Open-Cascade-SAS/OCCT) | LGPL-2.1 | Reference kernel; one-face-per-triangle + sewing is the dense-mesh anti-pattern. |
| [Manifold](https://github.com/elalish/manifold) | Apache-2.0 | Fast mesh booleans/repair; not a B-rep kernel. |
| [meshoptimizer](https://github.com/zeux/meshoptimizer) | MIT | Weld/simplify primitives; coarse-proxy recognition was already measured NO-GO here. |
| [CGAL](https://github.com/CGAL/cgal) / [Open3D](https://github.com/isl-org/Open3D) | GPL/LGPL / MIT | RANSAC/region-growing references; too heavy for the browser. |
| [STEPcode](https://github.com/stepcode/stepcode) | LGPL-2.1 | STEP parsing/generation; not a recognition engine. |

## Follow-up survey — planar mechanical parts, 2026-12-12

| Primary source | Relevant technique | Decision for the Rust/WASM engine |
|---|---|---|
| [SolidOut / stl2step 1.11.0 release](https://github.com/BlinkingSun/stl2step/releases/tag/v1.11.0), [conversion pipeline](https://github.com/BlinkingSun/stl2step/blob/main/README.md) | Merge coplanar facets. The latest published TrueForm release also certifies chamfered bores against junction rims and recovers drafted walls. | Use the planar idea first. Junction-rim certification is a separate candidate for the existing curved-feature paths. |
| [OCCT 8.0.2 same-domain unification](https://occt3d.com/dev/doc/refman/html/class_shape_upgrade___unify_same_domain.html), [mesh2step](https://github.com/tommasobbianchi/mesh2step/blob/main/README.md) | Merge adjacent faces on coincident surfaces with angular and linear tolerances. | Use ogeom's existing coplanar merge directly on the mesh, before constructing a faceted STEP. This avoids building a B-rep face per triangle before unifying. |
| [SurfaceCraft 0.4.0](https://github.com/d0pawlus/SurfaceCraft/releases/tag/v0.4.0), [Untessellator](https://github.com/h0witzer/Untessellator/blob/main/README.md) | Segment, fit, then join patches. SurfaceCraft also refits patch boundaries for organic scans. | Keep this direction for scan and freeform work. The planar optimization stays independent of a new segmentation pipeline. |
| [CGAL 6.2.1 mesh simplification](https://doc.cgal.org/latest/Surface_mesh_simplification/index.html), [meshoptimizer](https://github.com/zeux/meshoptimizer/blob/master/README.md#simplification) | Budgeted edge collapse and topology constraints reduce the triangle count. | Keep the existing guarded error-budget route for curved or ambiguous inputs. This branch targets cases where plane recovery can bypass triangle simplification altogether. |

The native kernel profile on the 602,560-triangle two-hole plate reconstructed
14 planar faces in 0.88 s in the build stage using ogeom with curved
recognition disabled. The candidate route first checks support planes, then
verifies shell count, handles, volume and the existing fidelity judge.
Measured timings compare the base and branch versions of this project. See
the planar reconstruction result in [PERF.md](PERF.md).

## Prioritized ideas

| # | Idea | Target | Expected impact | Risk | Fits current code |
|---|---|---|---|---|---|
| 1 | **Blend-first gate** | Bracket | 55 s → ~15 s | Low–medium | Implemented as a first measured gate |
| 2 | **ogeom browser thread pool** | All | 2.7–3.5× on parallel stages | Medium–high | Designed for it; needs Wasm threads + COOP/COEP |
| 3 | **Freeform revolution fast path** | Wavy | 116 s → <30 s | Medium | Extend `shapes/revolution.rs` with a fitted B-spline profile |
| 4 | **Remove O(R·N) merge/split passes** | Scan | 5–30× on serial scan path | Low–medium | Patch ogeom merge/split with union-find, per-region lists, refused cache |
| 5 | **Scan face-count control** | Scan | 2–10× fewer faces | Medium | Noise-aware coplanar/crease, batch merge, face budget |
| 6 | **Avoid full re-segmentation on widening** | Scan/wavy | 2–3× if widening triggers | Medium | Cache the first pass, re-segment only pressing regions |
| 7 | **Frontier/incremental growth** | Scan/wavy | 2–10× on large-region find | Medium | Frontier queue + incremental normals; keep deterministic order |
| 8 | **Two-stage fit + merge pre-test/cache** | All | 1.3–2× | Low–medium | Sample-first verification, same-surface pre-test, refused cache |
| 9 | **Analytic blend reconstruction** | Bracket | 20–40% beyond blend-first | High | Use ogeom rounds/tangency, rolling-ball support faces |
| 10 | **SIMD128 + time-budgeted fallback** | All | 1.1–1.5× / SLA guarantee | Low / quality | `+simd128`, `Canceller`/deadline, faceted fallback |

## Evidence behind the top ideas

### 1. Blend-first (implemented)

The browser bracket was 55.4 s: 40.4 s general recognition + 12.8 s blend
candidate. The general result has 487 faces; the blend candidate has the
correct 44. The first gate now runs the blend candidate before general
recognition and accepts it only after the same judge and a 100-face ceiling.
Measured result: **14.4–14.8 s**, `recognize_ms = 0`, `method = blend`, 44
faces, judge passing. The current gate is a measured triangle-count/fill
proxy; it should be refined with a dihedral/small-strip signature.

### 2. Browser thread pool

`ogeom-core::parallel` already has a deterministic `Pool`/`map_ordered` API,
and `ogeom-recon` already fits seed batches and checks faces through it. The
browser never installs a pool, so Wasm runs single-threaded. Native
measurements from the survey: wavy `find` 13.56 s → 3.88 s (3.5×); bracket
`find` 2.18 s → 0.52 s (4.2×), build 27.27 s → 8.55 s (3.2×). Browser threads
need `SharedArrayBuffer` and COOP/COEP; GitHub Pages cannot set headers, so a
service worker shim or a host with headers is required. Keep a single-thread
bundle as fallback.

### 3. Wavy freeform revolution

The wavy is a freeform surface of revolution, but `shapes/revolution.rs` only
accepts straight meridian segments, so it falls into general recognition.
Extend it to fit a cubic B-spline profile `r(z)` and verify every vertex and
the volume. `shapes/loft.rs` already fits a closed cubic B-spline profile, so
the machinery exists. This is the structural wavy fix; the thread pool alone
will not get wavy under 60 s.

### 4. Scan scaling

The 4k scan proxy already yields 3,946 faces. The likely 382k costs are
thousands of faces, per-face construction/checks, and global O(R·N)
merge/split passes — not raw triangle count. `merge_same_surface` scans all
triangles per merge and remaps all labels; `split_disconnected` allocates a
full triangle array per curved region. Add counters first, then union-find,
per-region lists, epoch-stamped visited arrays and a refused-pair cache.
SurfaceCraft’s batch merge/refused cache is the reference.

## Suggested order

1. Finish M1: add counters (`regions_find_ms`, `regions_build_ms`,
   `segment_calls`, `merge_iterations`, `split_allocations`, `faces`) and
   measure the real 382k scan. The owner’s scan file is not in the repository.
2. Blend-first is done; refine the gate with a dihedral/small-strip signature.
3. Prototype the browser thread pool behind a flag, with a single-thread
   fallback; measure on bracket, wavy and scan.
4. Implement the freeform revolution fast path for wavy.
5. Fix scan merge/split scaling and add face-count control.
6. Only then test SIMD/lazy loading and new design-intent features.

## Licensing notes

- MIT/Apache-2.0/BSD-3-Clause projects can be adapted with attribution.
- LGPL-2.1 (`ogeom`, OCCT) can be linked; modifications to LGPL code should
  stay LGPL. Prefer upstreaming kernel changes.
- BSD-4-Clause (`stltostp`) is AGPL-incompatible; ideas only.
- CC BY-NC (`CADFit`) and unlicensed projects are ideas/reference only.

## Sources

- BlinkingSun/stl2step: https://github.com/BlinkingSun/stl2step
- tommasobbianchi/mesh2step: https://github.com/tommasobbianchi/mesh2step
- SurfaceCraft: https://github.com/d0pawlus/SurfaceCraft
- Untessellator: https://github.com/h0witzer/Untessellator
- Refit: https://github.com/boromyr/STL2STEP
- breptile: https://github.com/David-Feldt/breptile
- resurface: https://github.com/clucraft/resurface
- ogeom: https://github.com/gilbertorconde/ogeom-rs
- Efficient RANSAC: https://doi.org/10.1111/j.1467-8659.2007.01016.x
- Hierarchical face clustering: https://doi.org/10.1145/364338.364345
- Variational Shape Approximation: https://doi.org/10.1145/1015706.1015817
- Rolling-ball blend recovery: https://doi.org/10.1016/S0167-8396(99)00043-6
- Wasm SIMD support: https://caniuse.com/wasm-simd
- wasm-bindgen-rayon: https://github.com/RReverser/wasm-bindgen-rayon
- wasm_thread: https://github.com/chemicstry/wasm_thread
- coi-serviceworker: https://github.com/gzuidhof/coi-serviceworker
