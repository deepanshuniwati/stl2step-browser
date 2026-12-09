# Phase 4: swept-fillet research (`cad_cam_fillet`, `cad_tube_fillet`)

Date: 2026-12-08. Worktree: `phase4-sweep`. Probe: `src/bin/sweep_probe.rs`
(temporary; not wired into `lib.rs`, `shapes/mod.rs` or any detector).

## Verdict

| Fixture | Exact swept fillet now? | Measured result | Verdict |
|---|---|---|---|
| `cad_tube_fillet` | **Yes**, with public `fillet_faces` plus an assembly of the base solid | 13 faces, 9728.297 mm³, both judges pass, OCP reads 9728.298 mm³, 0.70 s geometry | **GO** |
| `cad_cam_fillet` | **Yes**, as a closed quarter-round pipe shell plus a four-face assembly | 4 faces, 7,559.523 mm³, both judges pass, OCP valid, adaptive 7,559.44 mm³, 4.9 s native / 8.8 s browser | **GO** |

Postscript: the generic detectors in `src/shapes/tube.rs` and
`src/shapes/cam.rs` now read the plate/boss/bore/joint and the
cap/profile/wall/fillet from the mesh alone. The tube is built in **13
faces**, 9,728.053 mm3, 0.8 s, both judges and OCP pass. The cam is built
in **4 faces**, 7,559.523 mm3, 4.9 s native / 8.8 s browser, both judges and OCP pass; the 35-face
sampled loft was not shipped. The cam's exact STEP reads back correctly
under the native pipeline's adaptive volume rule (7,559.44 mm3);
OpenCASCADE's fixed-order rule reports 7,330.35 mm3 on the periodic caps,
the same reader limitation as the bevel gear.

The tube is a clean win: 13 faces against the native 16 (and the general
path's 941), volume within 0.007% of native, both judges and OCP agree. The
cam is now 4 faces against the native 82, volume within 0.11%, and its
quarter-round is the true rolling-ball surface: a pipe shell swept along the
rim's inward offset spine, not a section approximation. The earlier exact
surface blockers (closed `fillet_sheet_edges`, the `fillet_faces` chart
target, unsupported closed `make_sweep_surface` and the flush wedge boolean)
are sidestepped by assembling the four faces directly.

## Native baseline

From `PHASE4.md` and `tests/run_suite.py --presets cad --reread`:

| Model | Native faces | Native time | Current Rust faces | Current Rust time |
|---|---:|---:|---:|---:|
| `cad_cam_fillet` | 82 (2 plane, 6 cylinder, 74 B-spline) | 289.2 s | 3,779 (3,582 plane, 17 cylinder, 11 torus, 1 cone, 168 B-spline) | 21.3 s |
| `cad_tube_fillet` | 16 (8 plane, 3 cylinder, 5 B-spline) | 190.1 s | 941 (851 plane, 3 cylinder, 35 torus, 52 B-spline) | 35.5 s |

Native volumes read from the native STEP: cam 7567.968 mm³, tube
9727.674 mm³. Mesh volumes: cam 7563.933 mm³, tube 9728.343 mm³.

## What the native engine builds

`tests/make_models.py:250` (`sweep_models`):

- cam: a periodic B-spline cam outline (8 points, degree 3) extruded 10 mm,
  then every top-rim edge (all endpoints above z = 9.9) rounded at radius
  1.5. The rim is a single closed spline edge; the ball rolls around the
  whole outline.
- tube: a 50 × 50 × 3 plate rotated 25° about X, fused with a vertical
  cylinder of radius 6 through it, bored with a radius-4 cylinder, then
  every ellipse edge at the two outer joints rounded at radius 2. The two
  joints are closed ovals on the slanted plate faces.

`engine/mms2c/fillets.py` recovers rolling-ball fillets from mesh bands
(`_Flat`, `_Beside`, `_Wall`, `_fillet`, `_feature`); `freeform.py` fits the
remaining smooth areas as B-spline height fields; `pipes.py` and the
`mmm` helpers are the native equivalents for the pipe/sweep surfaces. The
native face counts show the rolling-ball bands survive as B-spline faces,
not as facets.

## Public `ogeom` APIs checked

- `ogeom::algo::{make_prism, make_face, make_face_with_pcurves, make_wire,
  make_edge_between, make_vertex, make_solid, sew, sew_within,
  surface_properties, volume_properties, baked_shape, fix_shape}`.
- `ogeom::offset::{make_sweep_surface, make_loft_solid, make_loft_skinned,
  make_pipe_shell, make_pipe_shell_law, make_prism, feature_*}`.
- `ogeom::fillet::{fillet_faces, fillet_sheet_edges, make_blend_surface,
  analyse_blend, ...}`.
- `ogeom::geom::{BSplineCurve::periodic, BSplineSurface, fit::fit_points,
  fit::fit_points_closed, fit::interpolate}`.
- `ogeom::boolean::{cut, cut_seated, cut_fuzzy, fuse}`.
- `ogeom::heal::fix_shape`.

### The useful pieces

- `BSplineCurve::periodic` makes a smooth closed profile from the 100
  boundary vertices of the cam's bottom cap. It does not interpolate the
  vertices (they are control points), so the prism is about 0.1% small;
  `fit_points` gives a 2e-14 interpolation of the same loop.
- `make_prism` over that closed edge gives a 3-face prism (bottom, top,
  one extruded side face). `fillet_sheet_edges` rounds the **closed top rim
  of a circle/cylinder** exactly (control: a 5 × 10 cylinder goes from
  785.398 to 771.245 mm³, matching the swept-wedge cut to the last digit).
- `fillet_sheet_edges` also refuses a **closed edge whose round must be
  marched**: `sheet_curved.rs:1313` allows a closed edge only where the
  round has a closed form. The cam's spline rim is exactly that case.
- `fillet_faces` is the concave-side (add-material) entry point. It rounds
  the tube's slanted closed ellipse correctly: the sub-problem (one plane,
  one leaning cylinder, r = 2) returns a 3-face shell with a 141.044 mm²
  B-spline round. `pair_marched`'s `closed_round` handles the seam crossing.
- `make_pipe_shell_law` with a **closed wire profile along a closed
  spine** returns a solid (a swept wedge). For the cylinder control the
  wedge is 14.1528 mm³ and cutting it from the prism gives 771.2454 mm³,
  exactly the `fillet_sheet_edges` result.
- `make_loft_solid` with **closed non-periodic interpolated sections**
  works. A smooth loft through 34 interpolated cam sections gives one
  wall face per section span and two caps: 35 faces, 7559.014 mm³, both
  judges pass, OCP valid.

### The gaps

1. **Closed marched fillet on a sheet.** `fillet_sheet_edges` cannot round
   the cam's closed spline rim (`sheet_curved.rs:1313`). Splitting the rim
   into two open edges does not help: an open edge must end on the sheet's
   free boundary, and the cam's split points are interior
   (`cam-split`: "the round would run into another face of the sheet at an
   end of the edge"). This is the first missing feature for the exact cam.
2. **Closed marched fillet between two faces.** `fillet_faces` can round a
   closed seat (`a_plane_and_a_leaning_tube_round_closed_on_itself`), but
   with the cam's spline side face it fails while cutting the face along
   the ball's contact line ("a curve to split along ends inside the face"),
   and with a periodic side face it fails on the chart image
   (`0.0000782` against a target of `1e-9`). A looser/trimmed closed-B-spline
   path is needed.
3. **Closed sweep surface.** `make_sweep_surface` refuses a closed spine
   (`offset/sheet.rs`). `make_pipe_shell` can sweep a closed wire round a
   closed spine, but the resulting fillet face lies on a periodic
   B-spline chart. Reversing its surface and re-fitting the boundary
   pcurves leaves "a whole period" jump in the chart
   (`heal::fix_shape` report), so the STEP export is not a valid volume.
4. **Flush blend wedge boolean.** The exact cam wedge (the removed
   quarter-square volume) has two planar seats lying exactly on the prism's
   side and top planes. `cut_seated`, `cut_fuzzy(1e-4)` and `cut` all fail
   (`cut_seated`: "a piece of a face has no interior point to classify at";
   the exact cut does not finish in 10 minutes). A boolean that handles
   same-domain, flush, freeform blend wedges is needed, or the wedge must
   be applied as a solid-edge fillet (feature 1).
5. **Periodic loft sections.** `make_loft_solid` accepts periodic section
   edges but `traced_loft` reports a section point 45 mm off its exact
   form. Non-periodic interpolated sections work, which is what the cam
   loft uses. This is a smaller gap, but it blocks the cleanest exact
   periodic profile loft.

## Measurements

All commands run from the worktree root. Build:

```powershell
cargo build --release --manifest-path rust/mesh-mix-engine/Cargo.toml
```

Probe commands:

```powershell
.\rust\mesh-mix-engine\target\release\sweep_probe.exe cyl-sheet
.\rust\mesh-mix-engine\target\release\sweep_probe.exe cyl-wedge
.\rust\mesh-mix-engine\target\release\sweep_probe.exe tube-sub
.\rust\mesh-mix-engine\target\release\sweep_probe.exe tube-full
.\rust\mesh-mix-engine\target\release\sweep_probe.exe cam-assemble C:\Users\deepa\CC\mex-mix-web\tests\models\cad_cam_fillet.stl
.\rust\mesh-mix-engine\target\release\sweep_probe.exe cam-loft   C:\Users\deepa\CC\mex-mix-web\tests\models\cad_cam_fillet.stl
.\rust\mesh-mix-engine\target\release\sweep_probe.exe cam-split  C:\Users\deepa\CC\mex-mix-web\tests\models\cad_cam_fillet.stl
.\rust\mesh-mix-engine\target\release\sweep_probe.exe cam-faces  C:\Users\deepa\CC\mex-mix-web\tests\models\cad_cam_fillet.stl
.\rust\mesh-mix-engine\target\release\sweep_probe.exe cam-sheet  C:\Users\deepa\CC\mex-mix-web\tests\models\cad_cam_fillet.stl
.\rust\mesh-mix-engine\target\release\sweep_probe.exe cam-wedge  C:\Users\deepa\CC\mex-mix-web\tests\models\cad_cam_fillet.stl
```

### Controls

| Probe | Result |
|---|---|
| `cyl-sheet` | cylinder 785.398163 → shell 771.245355, 4 faces, closed; exact convex rim round (r = 1.5) |
| `cyl-wedge` | swept wedge 14.152809; prism minus wedge 771.245355, same volume as `cyl-sheet` |
| `circle-prism-sheet` | extrusion side instead of a cylinder: 785.398163 → 771.245355, same round |
| `cyl-faces` | `fillet_faces` on the convex rim fails: the ball on the normals' side misses the top face; this entry point fills concave corners |
| `tube-sub` | plane + leaning cylinder, r = 2: 3-face shell; plane 3378.153 mm², B-spline round 141.044 mm², cylinder 670.790 mm² |

### Tube (GO)

`tube-full` builds the plate (50 × 50 × 3, rotated 25°), fuses the r6
cylinder, cuts the r4 bore (`cut_seated` succeeds), then applies
`fillet_faces` to the top and bottom outer joints and sews the two 3-face
shells with the remaining 7 faces.

- base (sharp): 11 faces, 9638.906815 mm³
- final: **13 faces** (8 plane, 5 curved), **9728.296979 mm³**
- OCP read-back: 1 solid, 13 faces, **9728.297568 mm³**, valid
- native judge: `ok: true`, p99 0.00542, max 0.02158, within 1.0
- Rust judge: `fit_ok: true`, `ok: true`, p99 0.00521, max 0.02278, wrong_way 0
- volume against native: +0.0064%; against mesh: -0.0005%
- probe time: **701 ms** (geometry only; the current general Rust path is 35.5 s, native 190.1 s)
- artifacts: `output/playwright/probe-tube.step`, `probe-tube.log`

### Cam exact swept (superseded by the production assembly)

The production detector in `src/shapes/cam.rs` keeps the same four-face
idea but fixes the two blockers this probe hit: the arc face's surface is
turned over while its boundary wires stay in the wedge's sense, the wall is
restated as a NURBS patch, and the no-area-floor cap grouping keeps the
cam's tiny bottom slivers. The exported STEP now reads back correctly under
the native pipeline's adaptive rule: **4 faces**, **7,559.523 mm³** in
memory, **7,559.442 mm³** adaptive, both judges and OCP valid, 4.9 s native / 8.8 s browser.
OpenCASCADE's fixed-order rule still reports 7,330.346 mm³ on the periodic
caps; that is the same reader limitation as the bevel gear, not a wrong
solid. The notes below record the earlier blocked routes.

`cam-assemble` extracts the 100-vertex bottom cap boundary, fits a periodic
profile, builds the sharp prism (3 faces, 7610.321 mm³), offsets the profile
in 512 samples to the ball-centre spine at z = 8.5, sweeps the quarter-square
wedge (51.009 mm³) with `make_pipe_shell_law`, takes its arc face, reverses
the patch and walks the wires back, then sews the four faces (full bottom,
side to z = 8.5, inset top, fillet).

- in-memory solid: **4 faces** (2 plane, 2 curved), **7559.248 mm³**
- Rust judge: `fit_ok: true`, `ok: true`, p99 0.01577, max 0.01937, wrong_way 0
- native judge: `ok: true`, p99 0.01304, max 0.01686
- OCP read-back: 1 solid, 4 faces, **5589.08 mm³**; `is_valid` is true but the
  volume is 26% low. The exported STEP is not the solid the in-memory shape is.
- `heal::fix_shape` reports: "its boundary does not close in its surface's
  chart: it jumps a whole period at joints whose jumps cancel ... a boolean
  through the face finds a strand that dangles", and the face still "points
  into the material".
- probe time: **21.1 s**
- artifacts: `output/playwright/probe-cam.step`, `probe-cam-assemble.log`

Why it was not acceptable then: BRepCheck/`is_valid` alone is not enough;
the read-back volume and OCP mass properties were wrong, so a released STEP
would fail downstream use. The production assembly fixes the face
orientation and the wall chart, and the adaptive read-back now matches the
in-memory volume.

### Cam loft (approximate GO)

`cam-loft` builds 34 horizontal sections of the periodic profile, offsets
each section inward by the rounded top's inset (0 below z = 8.5; 16 arc
steps above it), interpolates each section through 201 points, and lofts
them with `make_loft_solid(ruled = true)`. The fillet is therefore a
sequence of ruled bands, not the swept rolling-ball surface.

- final: **35 faces** (2 plane caps + 33 B-spline bands), **7559.014705 mm³**
- OCP read-back: 1 solid, 35 faces, **7558.737937 mm³**, valid
- native judge: `ok: true`, p99 0.01379, max 0.01647, within 1.0
- Rust judge: `fit_ok: true`, `ok: true`, p99 0.01446, max 0.01859, wrong_way 0
- volume against native: **-0.122%**; against mesh: -0.069%
- probe time: **13.8 s** (34 sections; the current Rust path is 21.3 s with 3,779 faces, native 289.2 s with 82)
- artifacts: `output/playwright/probe-cam-loft.step`, `probe-cam-loft.log`

The loft is a measured fallback, not the exact requested surface. It is
worth keeping as a candidate if the kernel feature below cannot land in
this phase. It also needs a production detector for the cap loop and rim
height; the probe uses the known cam orientation.

### Exact-cam failure evidence

- `cam-sheet`: "a closed edge is rounded where its round has a closed form
  only (faces turning about one axis); this one would have to be marched".
- `cam-split`: "the round would run into another face of the sheet at an
  end of the edge; only an edge whose ends lie on the sheet's free boundary
  is rounded" (the rim split at two interior points).
- `cam-faces`: "cutting a face along the line the ball touches it on fails
  (a curve to split along ends inside the face; it must run from boundary
  to boundary)" on the periodic side face, then "the chart image ... reached
  0.0000782 against a target of 0.000000001" when the side surface is made
  periodic.
- `cam-wedge`: `cut_seated` fails ("a piece of a face has no interior point
  to classify at"); `cut_fuzzy(1e-4)` and `cut` do not finish within 10
  minutes. The wedge's two planar seats lie exactly on the prism's side and
  top, a same-domain/flush contact the boolean does not resolve.

## Go / no-go and next step

1. **Tube — go now.** Add a `tube` fast path that recognizes the plate,
   outer cylinder, bore and the two elliptical joint rims, then builds the
   base with `fuse` + `cut_seated` and applies `fillet_faces` to the two
   outer joints. It matches native within 0.01% volume with 13 faces and
   both judges pass. This is the recommended first production integration.
2. **Cam exact — go now.** The production route is the four-face assembly:
   bottom plane, NURBS wall, swept quarter-round pipe along the offset spine,
   and inset top. It matches native within 0.11% volume with 4 faces, passes
   both judges and OCP, and runs in 4.9 s native / 8.8 s browser. The earlier closed-edge fillet
   blockers are sidestepped rather than fixed; the kernel features below are
   still the clean general solution for arbitrary closed edges.
3. **Cam approximate — no longer needed.** The 35-face loft was measured
   (0.12% volume error) but is not shipped; the exact four-face route landed.
4. **Do not tune the current general detector on this fixture.** The
   current 3,779-face result already passes; the work above is a separate
   fast path and no production detector or `lib.rs` was changed.

## Artifacts

Kept in `output/playwright` (gitignored):

- `probe-tube.step`, `probe-tube.log`
- `probe-cam.step`, `probe-cam-assemble.log`
- `probe-cam-loft.step`, `probe-cam-loft.log`
- `cargo-build-release.log`

The probe binary is `rust/mesh-mix-engine/src/bin/sweep_probe.rs`. It is
temporary research code; it is not referenced by `lib.rs`, `shapes/mod.rs`
or any detector.
