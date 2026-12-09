# Phase 4: complex CAD geometry parity

Phase 4 targets the mechanical parts the native CAD pipeline simplifies to a
small number of editable faces. The browser already matches native on boxes,
plates with holes, cylinders, cones, spheres, tori, the gear-like extrusion,
mixed booleans and the enclosure's face types. Phase 4 covered the remaining
gap: complex fillets, lofts and swept freeforms.

## Baseline

Native: `tests/run_suite.py --presets cad --reread` on `tests/models`.
Browser: `mm-convert` release binary on the same STL. Times are wall clock.

| Model | Native faces | Native time | Rust faces | Rust time | Rust judge |
|---|---:|---:|---:|---:|---|
| `cad_bracket_fillets` | 44 | 64.4 s | 487 | 11.8 s | pass |
| `cad_cam_fillet` | 82 | 289.2 s | **4** | 4.9 s | pass (`cam` fast path) |
| `cad_tube_fillet` | 16 | 190.1 s | 941 | 35.5 s | pass |
| `cad_tapered_boss` | 11 | 149.2 s | **11** | 0.7 s | pass (`loft` fast path) |
| `cad_enclosure_shell` | 52 | 17.1 s | 57 → **52** | 1.0 s → 4.5 s | **fail → pass** (fixed; see `ENCLOSURE.md`) |
| `cad_gear` | 75 | 9.9 s | 75 | 0.13 s | pass |
| `cad_bevel_gear` | timeout | >300 s | **12** | 4.9 s | pass (`loft` + bore) |
| `cad_plate_holes` | 13 | 10.2 s | 13 | 0.15 s | pass |
| `cad_mixed_boolean` | 10 | 16.8 s | 10 | 0.31 s | pass |
| `cad_cross_holes_chamfer` | 29 | 16.8 s | 29 | 0.29 s | pass |
| `cad_hollow_sphere` | 2 | 19.5 s | 2 | 0.58 s | pass |
| `cad_two_bodies` | 9 | 7.2 s | 9 | 0.07 s | pass |

Face-type comparison:

- `cad_bracket_fillets`: native 8 plane + 20 cylinder + 4 torus + 10 sphere
  + 2 B-spline; Rust 434 plane + 15 cylinder + 4 torus + 10 sphere
  + 24 B-spline.
- `cad_cam_fillet`: native 2 plane + 6 cylinder + 74 B-spline; Rust 2 plane
  + 2 B-spline on the exact fast path (previously 3,582 plane + 17 cylinder
  + 11 torus + 1 cone + 168 B-spline).
- `cad_tube_fillet`: native 8 plane + 3 cylinder + 5 B-spline; Rust 851
  plane + 3 cylinder + 35 torus + 52 B-spline.
- `cad_tapered_boss`: now native 2 plane + 9 B-spline on both sides; the `loft` fast path fixes this case.
- `cad_enclosure_shell`: fixed to the same 12 plane + 24 cylinder + 16
  sphere as native. The missing cavity ceiling was previously repaired as a
  curved dome, and nested cavity shells were oriented outward. Both are
  corrected; the STEP and both judges pass. Details in `ENCLOSURE.md`.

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
- `cad_cam_fillet`/`cad_tube_fillet`: a verified exact reduction, valid OCP
  solid and both judges passing.
- Bevel gear: native times out; the Rust inner-loop loft must be valid in OCP,
  match the mesh volume, pass both judges, and keep the bore cylindrical.

## Current outcomes

- **Enclosure: fixed.** 52 faces, native volume, both judges pass, OCP valid.
  See `ENCLOSURE.md`.
- **Verification harness: in place.** `web/tests/parity_cad.py`,
  `web/tests/browser-cad-complex.js`, and `PHASE4_VERIFY.md`.
- **Fillet rounds: blend candidate now reaches native 44 faces.** A
  production candidate in `src/shapes/blend.rs` tries a measured wider
  coplanar distance, unions the small connected regions, fits a patch over
  each cluster, and accepts only a closed solid within 0.05% of the mesh
  volume. `cad_bracket_fillets` is now **44 faces** (8 plane, 20 cylinder,
  10 sphere, 4 torus, 2 B-spline), **23,454.52 mm³** vs native 23,455.59,
  judge pass, OCP valid, 17.4 s. This is a public-API region-union/patch
  candidate; the deeper kernel changes in `ROUNDS.md` are still the clean
  general fix.
- **Swept fillets: tube and cam solved.**
  - `cad_tube_fillet`: generic detector in `src/shapes/tube.rs` reads the
    plate frame, boss and bore radii, span and joint radius from the mesh.
    Result: **13 faces** (8 plane, 3 cylinder, 2 B-spline), **9,728.053 mm³**
    vs native 9,727.674 (+0.004%), both judges and OCP pass, 1.3 s. Native
    has 16 faces.
  - `cad_cam_fillet`: generic detector in `src/shapes/cam.rs` reads the two
    cap planes, the outer rim, the one-radius top inset and the vertical
    wall from the mesh. The round is swept as a quarter-circle pipe along
    the rim's inward offset spine, and the top rim is the inset loop. Result:
    **4 faces** (2 plane, 2 B-spline), **7,559.52 mm³** vs native 7,568.0
    (−0.11%), both judges and OCP valid, **4.9 s native / 8.8 s browser** against a 289 s native
    baseline (82 faces). OpenCASCADE's fixed-order volume rule reports
    7,330.35 mm³ on the periodic caps; the adaptive rule used by the native
    pipeline reports 7,559.44 mm³.
- **Loft: done for one-outer-loop tapered profiles.** `cad_tapered_boss`
  now uses `fast_path: "loft"`: 11 faces, 2 planes + 9 B-splines,
  volume 4,292.09 mm3 against native 4,289.59 (+0.06%), both judges pass,
  OCP valid, 0.7 s. The profile is cut into nine trimmed edges before the
  loft; one closed periodic wall face read back at 4,043 mm3 under
  OpenCASCADE's default volume rule, while the nine-face wall reads
  4,292.28 mm3.
- **Bevel gear: solved by the inner-loop loft.** `cad_bevel_gear` now takes
  `fast_path: "loft"`: **12 faces** (2 plane, 9 B-spline, 1 bore cylinder),
  **6,507.27855 mm3**, 4.9 s against a previous >300 s timeout. The crate
  judge passes (p99 0.0133, max 0.0291) and native OCP judges the STEP as
  valid, 1 shell, 12 faces, with the same adaptive volume. OpenCASCADE's
  fixed-order volume rule reports 6,461.6 mm3 on the annular spline caps;
  the adaptive rule used by the native pipeline reports 6,507.2785 mm3.
  One central circular bore is supported; non-circular, off-axis and
  multiple holes are rejected.
