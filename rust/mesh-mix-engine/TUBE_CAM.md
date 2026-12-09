# Phase 4: swept-fillet detectors (`cad_tube_fillet`, `cad_cam_fillet`)

Date: 2026-12-08. Worktrees: `phase5-tube-cam`, then `web/wasm-mvp`.
New code:

- `src/shapes/tube.rs` — the plate/boss/bore/joint detector and its tests.
- `src/shapes/cam.rs` — the rounded-top prism detector and its tests.
- `tests/tube_cam.rs` — the test target that supplied the `shapes` parent
  while `tube.rs` was being developed; it can be removed now that the module
  is registered.

`src/shapes/mod.rs` registers both modules and calls
`cam::detect(mesh, tol)` and `tube::detect(mesh, tol)` before the general
path.

## Verdict

| Fixture | Generic detector? | Result |
|---|---|---|
| `cad_tube_fillet` | **Yes — GO** | 13 faces, 9,728.053 mm³, OCP valid, both judges pass, 0.8 s |
| `cad_cam_fillet` | **Yes — GO** | 4 faces, 7,559.523 mm³, OCP valid, both judges pass, 4.9 s native / 8.8 s browser |

Both are exact constructions from the mesh, not sampled approximations.

## Tube

### Measured parameters against the fixture

All values are read from the STL alone. The mesh has 5,760 triangles and
2,880 welded vertices. There is no fixture dimension in the code; the
constants are length shares, right-angle slack, circle/edge counts and a
2048-sample spine used for verification.

| Quantity | Native / known | Extracted | Error |
|---|---:|---:|---:|
| Plate width × depth × thickness | 50 × 50 × 3 | 50.000000 × 49.999998 × 2.99999996 | < 3e-6 mm |
| Plate top normal | `(0, -sin 25°, cos 25°)` | `(5.2e-11, -0.42261827, 0.90630778)` | 25.0000° |
| Boss radius | 6 | 6.000000 | < 1e-9 |
| Bore radius | 4 | 4.000000 | < 1e-9 |
| Boss axial span | 40 (z −20…20) | 40.000000 | < 1e-9 |
| Joint radius | 2 | **1.997363** | −0.132% |

The joint radius is the one fitted value with a visible error. It comes
from the lowest tangent circle of the boss band:
`h(φ) = r (1 − sin α cos φ)`, and the smallest `h / (1 − sin α cos φ)` over
the boss vertices is the radius, up to the last tessellation row just below
tangency. The two joints agree within the tolerance, and the plate's inner
rim is an independent cross-check.

### Built result

- **13 faces** (8 plane, 3 cylinder, 2 B-spline); native has 16.
- Volume **9,728.053303 mm³**: +0.0039% against native STEP 9,727.674 and
  −0.0030% against the mesh 9,728.343. OCP reads 9,728.051604 mm³.
- Rust judge: `ok: true`, `fit_ok: true`, p99 0.006449, p999 0.0135,
  max 0.02334, wrong_way 0.
- Native judge: `ok: true`, p99 0.006325, max 0.01991, within 1.0,
  wrong_way 0.
- Geometry time **0.8 s** including STL read and STEP write.

### How it is built

The detector:

1. finds the plate's two large parallel faces and their rectangular rims;
2. reads the boss and bore from the two annular end faces (both rims are
   circles);
3. recovers the rolling-ball radius of each joint from the cylinder band's
   lowest tangent circle;
4. checks every mesh vertex against the plate box, the boss cylinder, the
   bore and the two joint tori;
5. builds the box/cylinder/bore with the public `ogeom` builders, fuses and
   cuts, and rounds both joints with `fillet_faces`.

A plain plate, a plate with a hole but no boss, a rounded plate edge or two
different joint radii fail a check and return `None`.

## Cam

### Measured parameters against the fixture

The native part is a periodic B-spline cam outline extruded 10 mm, with the
top rim rounded at r 1.5. Native: 82 faces (2 plane, 6 cylinder,
74 B-spline). The Rust fast path:

- Bottom cap: z = 0, 98 triangles, area 761.630602 mm², one 100-vertex
  boundary loop.
- Top cap: z = 10, 96 triangles, area 607.044287 mm², one 98-vertex inset
  loop.
- Side wall: vertical, with its highest mesh row at z = 8.5.
- Top-rim inset distance: median **1.495919 mm** (the 100-gon chord sagitta
  accounts for the 0.004 mm below 1.5).

The radius is taken from the **top-rim inset**, not from the last wall row:
on a concave part of the profile the fillet can come back near the wall
higher up, so `height − wall_top` is only a lower bound. The wall row is
still checked to reach the tangent circle.

### Built result

- **4 faces** (2 plane, 2 B-spline); previously 3,779 faces on the general
  path and 82 native.
- Volume **7,559.523 mm³**: −0.11% against native 7,568.0 and −0.074%
  against the mesh 7,565.1.
- Rust judge: `ok: true`, `fit_ok: true`, p99 0.014024, p999 0.016498,
  max 0.018678, wrong_way 0.
- Native judge: `ok: true`, p99 0.013378, max 0.017911, within 1.0,
  wrong_way 0.
- OCP: one valid solid, 4 faces (2 plane, 2 B-spline), 6 edges.
- Time **4.9 s** native (`mm-convert`), **8.8 s** in the browser; the
  previous native baseline was 289 s. The swept pipe is built at 5e-4
  tolerance; 1e-4 costs about 4 s more and 1e-3 leaves the shell unclosed.

### How it is built

1. Group the mesh facets into coplanar patches with no area floor on the
   caps (the cam's bottom cap has many tiny slivers), take the largest as
   the bottom cap, and the parallel anti-normal patch as the top.
2. Walk both boundary loops, fit the bottom loop with a periodic B-spline,
   and measure the vertical wall and the top-rim inset.
3. Build the bottom plane, the vertical wall (restated as a NURBS patch),
   the top inset plane, and the quarter-round band by sweeping the wedge
   profile along the rim's inward offset spine with
   `make_pipe_shell_law`.
4. Turn the swept arc face's surface over (keeping its boundary wires) so
   it faces out, sew the four faces, and turn any face the sewing picked
   inward back over on its surface.
5. Verify every mesh vertex against the bottom plane, top plane, wall curve
   and spine tube before accepting.

A sharp prism, a plain plate, a top cap that is not the profile inset by one
radius, or a side that is not vertical returns `None`.

### OpenCASCADE volume caveat

The STEP's adaptive volume rule (the one the native pipeline uses) reads
**7,559.442 mm³**, matching the built solid. OpenCASCADE's default fixed-order
`BRepGProp.VolumeProperties` rule reads **7,330.346 mm³** on the periodic
B-spline caps. This is the same reader limitation seen on the bevel gear's
annular spline caps and does not affect either judge, OCP validity or the
native pipeline.

## Integration and tests

Both modules are registered in `src/shapes/mod.rs` and run before the general
path. `cargo test --release` covers:

- `tube.rs`: the fixture family, a different synthetic plate/boss/bore/joint,
  rejection of sharp joints and a plain box.
- `cam.rs`: a rounded cylinder accepted with 4 faces and volume within 0.5%
  of the mesh, and a sharp cylinder rejected.

The earlier exact-surface research (open `fillet_sheet_edges`, chart-target
failures in `fillet_faces`, the unsupported closed `make_sweep_surface` and
the sampled 35-face loft) is recorded in `SWEEP.md`. The production cam uses
the closed pipe shell plus a manual four-face assembly, which avoids those
blockers without approximating the fillet.
