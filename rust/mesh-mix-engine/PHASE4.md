# Phase 4: complex CAD geometry parity

Phase 4 targets the mechanical parts the native CAD pipeline simplifies to a
small number of editable faces. The browser already matches native on boxes,
plates with holes, cylinders, cones, spheres, tori, the gear-like extrusion,
mixed booleans and the enclosure's face types. The remaining gap is complex
fillets, lofts and swept freeforms.

## Baseline

Native: `tests/run_suite.py --presets cad --reread` on `tests/models`.
Browser: `mm-convert` release binary on the same STL. Times are wall clock.

| Model | Native faces | Native time | Rust faces | Rust time | Rust judge |
|---|---:|---:|---:|---:|---|
| `cad_bracket_fillets` | 44 | 64.4 s | 487 | 11.8 s | pass |
| `cad_cam_fillet` | 82 | 289.2 s | 3,779 | 21.3 s | pass |
| `cad_tube_fillet` | 16 | 190.1 s | 941 | 35.5 s | pass |
| `cad_tapered_boss` | 11 | 149.2 s | 2,656 | 1.1 s | pass |
| `cad_enclosure_shell` | 52 | 17.1 s | 57 | 1.0 s | **fail** |
| `cad_gear` | 75 | 9.9 s | 75 | 0.13 s | pass |
| `cad_bevel_gear` | timeout | >300 s | timeout | >90 s | not measured |
| `cad_plate_holes` | 13 | 10.2 s | 13 | 0.15 s | pass |
| `cad_mixed_boolean` | 10 | 16.8 s | 10 | 0.31 s | pass |
| `cad_cross_holes_chamfer` | 29 | 16.8 s | 29 | 0.29 s | pass |
| `cad_hollow_sphere` | 2 | 19.5 s | 2 | 0.58 s | pass |
| `cad_two_bodies` | 9 | 7.2 s | 9 | 0.07 s | pass |

Face-type comparison:

- `cad_bracket_fillets`: native 8 plane + 20 cylinder + 4 torus + 10 sphere
  + 2 B-spline; Rust 434 plane + 15 cylinder + 4 torus + 10 sphere
  + 24 B-spline.
- `cad_cam_fillet`: native 2 plane + 6 cylinder + 74 B-spline; Rust 3,582
  plane + 17 cylinder + 11 torus + 1 cone + 168 B-spline.
- `cad_tube_fillet`: native 8 plane + 3 cylinder + 5 B-spline; Rust 851
  plane + 3 cylinder + 35 torus + 52 B-spline.
- `cad_tapered_boss`: native 2 plane + 9 B-spline; Rust 2,656 plane.
- `cad_enclosure_shell`: native 12 plane + 24 cylinder + 16 sphere; Rust
  17 plane + 24 cylinder + 16 sphere. The exported STEP is also poor:
  native judge on the Rust STEP sees a 277.5 mm² plane 0.60 mm off the mesh,
  `within` 0.907, while the in-memory judge sees 0.0107 p99 and wrong-way
  0.46 (the raw STL winding is not oriented before judging).

## Workstreams

1. **Loft fast path** (`cad_tapered_boss`, `cad_bevel_gear`): extract two
   planar cap loops, fit closed profiles, build a ruled `make_loft_solid`.
   Target native face count and exact volume; reject boxes, extrusions,
   cylinders, cones and arbitrary prisms.
2. **Fillet/round parity** (`cad_bracket_fillets`): determine why
   `tangent_rounds` leaves hundreds of planar strips; tune or add a
   post-recognition round fit without regressing simple parts.
3. **Enclosure round-trip**: reduce 57 to 52 faces and make the written STEP
   pass the native judge; orient the raw STL before judging (wrong-way 0.46
   is a judge input bug).
4. **Swept freeform research** (`cad_cam_fillet`, `cad_tube_fillet`): measure
   whether a profile + fillet/sweep fast path is feasible with public
   `ogeom` builders; produce a go/no-go with a prototype if possible.
5. **Complex verification harness**: compare native/Rust face counts, types,
   volume, judge verdict, OCP read-back and time on the whole CAD suite;
   fail on regressions.

## Acceptance gates

- No regression on the current primitive, sweep, repair and judge suites.
- `cad_tapered_boss` and any accepted loft case: valid OCP solid, volume
  within 1%, judge `fit_ok`, native face count within a small factor.
- `cad_bracket_fillets`: face count materially below 487 and judge/OCP pass;
  target 44.
- `cad_enclosure_shell`: 52 faces preferred, written STEP passes native judge
  and OCP; no wrong-way report.
- `cad_cam_fillet`/`cad_tube_fillet`: either a verified reduction or a
  measured no-go with the public API limits named.
- Bevel gear: both native and Rust time out; record as a known limit unless a
  fast path makes it exact.
