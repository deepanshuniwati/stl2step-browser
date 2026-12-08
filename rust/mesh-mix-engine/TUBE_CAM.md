# Phase 4: swept-fillet detectors (`cad_tube_fillet`, `cad_cam_fillet`)

Date: 2026-12-08. Worktree: `phase5-tube-cam`. New code:

- `src/shapes/tube.rs` — the detector and its unit tests.
- `tests/tube_cam.rs` — a small test target that supplies the `shapes`
  parent (`wrap`, `ShapeKind`) while `src/shapes/mod.rs` is untouched.

`src/shapes/mod.rs` and `src/lib.rs` were not edited. Nothing is wired into
`try_build` yet; integration needs one `mod tube;` line and one
`tube::detect(mesh, tol)` call.

## Verdict

| Fixture | Generic detector? | Result |
|---|---|---|
| `cad_tube_fillet` | **Yes — GO** | 13 faces, 9728.053 mm³, OCP valid, both judges pass, 0.8 s |
| `cad_cam_fillet` | **No exact detector — NO-GO** | Exact swept fillet still has no public-API/STEP form; the 35-face section loft remains an approximation and was not shipped |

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
`h(φ) = r (1 − sin α cos φ)`, and the smallest `h / (…)` over the boss
vertices is the radius. The first tessellation row on the fillet just below
tangency is ~0.0026 mm under the true circle (the surface is tangent there,
so its radius is still 6 to within a micron), which pulls the estimate down.
Building with 1.997363 instead of 2.0 changes the volume by 0.24 mm³ and
leaves both judges passing; the error is recorded rather than hidden.

### Built result

| Check | Result |
|---|---|
| Faces | **13** (8 plane, 3 cylinder, 2 B-spline); native 16 |
| Volume (Rust) | **9728.053303 mm³** |
| Native STEP volume | 9727.674 mm³ (+0.0039%) |
| Mesh volume | 9728.343102 mm³ (−0.0030%) |
| OCP read-back | 1 solid, 13 faces, **9728.051604 mm³**, `is_valid` true |
| OCP spans | (50.0, 46.583243, 40.0) |
| Rust judge | `ok: true`, `fit_ok: true`, p99 0.006113, p999 0.013517, max 0.023344, wrong_way 0, within 1.0 |
| Native judge | `ok: true`, p99 0.006325, max 0.019906, within 1.0, wrong_way 0 |
| Geometry time | **795 ms** including STL read and STEP write (general Rust path 35.5 s; native 190.1 s) |

Artifacts (gitignored): `output/playwright/probe-tube-generic.step`,
`tube-generic-ocp.log`, `tube-generic-judge-rust.json`,
`tube-generic-judge-native.json`.

### How the detector reads the mesh

1. **Plane patches.** Triangles are grouped into coplanar patches, largest
   first. Measurement of every face comes from the group's own facets.
2. **Boss, bore and ends.** Patches with exactly two boundary loops whose
   least-squares circle fits have a small residual are annular end faces.
   The two such faces farthest apart give the axis, the axial span, the boss
   radius (outer circle) and the bore radius (inner circle). Concentricity of
   the two rims and equal radii at both ends are required.
3. **Plate.** The largest pair of opposite-normal patches that have one
   rectangular outer rim and one inner rim gives the two plate faces. The
   rim's four corners give the in-plane frame and width/depth; the plane
   offset difference gives the thickness. The far rectangle must be the near
   one translated by exactly the thickness, so a wedge is rejected.
4. **Joint radius.** On each plate face the boss vertices above the face
   satisfy `h ≥ r (1 − sin α cos φ)` with equality on the tangent circle;
   the least ratio is the radius. The two sides must agree within 2%.
5. **Independent rims check.** The plate's inner rim is the joint's contact
   curve; its half-width across the untilted direction is exactly the boss
   radius plus the joint radius, checked for both faces.
6. **Whole-mesh verification.** Every used vertex must lie on the plate box,
   the boss cylinder, the bore, an end annulus, or the ball's spine within
   `radius`. A separate band test rejects sharp or chamfered joints: at least
   four vertices must sit strictly between the plate contact and the boss
   contact, away from both surfaces, on each side.
7. **Build.** Public `make_box` + `make_cylinder` + `fuse` + `cut_seated`
   (with fuzzy and exact fallbacks) + `fillet_faces` on the two outer joints,
   sewn back together with the seven remaining faces. The result must be one
   closed shell, 3–64 faces, with positive volume within 1% of the mesh.

No world axis is assumed. The fixture is axis-aligned only because its boss
is; the detector found that axis from the end annuli. The synthetic test uses
a 38° plate, 32 × 22 × 2.2, r5 boss, r2.2 bore, r1.1 joint and a 26 mm boss,
none of which appear in the code.

### Tests

`cargo test --release` (whole crate) passes: 79 library tests, the block
test, and 3 new tests in `tests/tube_cam.rs`:

- `measures_and_builds_a_generic_plate_and_boss` — builds a filleted tube
  with the dimensions above, measures it, checks every parameter, runs the
  detector, requires 13 faces and volume within 1% of both the exact solid
  and the mesh.
- `rejects_the_same_part_with_sharp_joints` — the same solid without
  fillets must return `None` (the band test, not the radius bound).
- `rejects_a_plain_box`.

## Cam

### Exact swept fillet: measured no-go

The native part is a periodic B-spline cam outline (8 control points,
degree 3) extruded 10 mm, then the top rim rounded at r1.5. Native: 82 faces
(2 plane, 6 cylinder, 74 B-spline). Current Rust: 3,779 faces.

The mesh data needed for a detector is there and was measured:

- Bottom cap: z = 0, 98 triangles, area **761.630602 mm²**, a single
  100-vertex boundary loop (the full profile).
- Top cap: z = 10, 96 triangles, area **607.044287 mm²**, a single
  98-vertex inset loop.
- Side wall: vertical, tessellated in rings at z = 0, 1.0625, …, 8.5. The
  highest wall ring is **z = 8.5**, so `r = 10 − 8.5 = 1.5`, exactly the
  native radius.
- The top loop lies at **1.49539 ± 0.00295 mm** from the bottom boundary
  *polygon*; the missing 0.0046 mm is the chord sagitta of the 100-gon, so
  against a fitted smooth profile it is the expected 1.5 mm inset.

The blocker is not measurement, it is the exact surface:

1. `fillet_sheet_edges` refuses a closed spline rim (`sheet_curved.rs:1313`:
   a closed edge is rounded only where its round has a closed form).
2. `fillet_faces` fails on the cam's spline side while cutting the ball's
   contact line ("a curve to split along ends inside the face"), and on a
   periodic side face "the chart image ... reached 0.0000782 against a target
   of 0.000000001".
3. `make_sweep_surface` refuses a closed spine. `make_pipe_shell` can sweep
   the closed fillet, but its face lies on a periodic chart; the STEP
   read-back is 5,589.08 mm³ against 7,559.25 mm³ in memory (26% low), even
   though BRepCheck says valid.
4. Cutting the swept wedge fails on the flush seats (`cut_seated`: a piece of
   a face has no interior point to classify at; `cut_fuzzy(1e-4)` and `cut`
   do not finish in 10 minutes).

The full evidence is in `SWEEP.md`. The API needed for an exact cam is a
**solid-edge fillet** (round a named closed edge of a solid with the rolling
ball, returning a shell/solid whose fillet face exports to STEP), or a
closed `make_sweep_surface` with a non-periodic chart, or a
`fillet_faces` closed-B-spline trim path with a looser chart target.

### Approximate section loft: measured, not shipped

The probe's sampled-section loft (34 horizontal sections, offset inward by
the rounded top's inset, `make_loft_solid(ruled = true)`) gives 35 faces and
7,559.014705 mm³, OCP valid at 7,558.737937 mm³, both judges pass
(`SWEEP.md`). It is a fallback, not the requested rolling-ball surface: the
fillet is a sequence of ruled bands, volume is −0.12% against native, and it
takes 13.8 s.

It was **not shipped as a detector in this pass**. Extracting the profile
and the rim (the two cap loops, H = 10, r = 1.5) is feasible from the
measurements above, but the result would still be approximate and needs its
own labelled path and acceptance decision. Shipping it as an exact `cam`
detector would overstate what it is. If an approximate fast path is
acceptable, the remaining work is:

- fit the bottom cap loop through its 100 vertices with arc-length
  parameters (the same closed interpolation `shapes/loft.rs` uses; treating
  the vertices as B-spline controls is what makes the probe's prism 0.1%
  small);
- read the wall's top ring (z = 8.5) for r, and verify every wall/fillet
  vertex against `inset(z) = r − sqrt(r² − dz²)`;
- build the 34 sections and keep the result only if OCP and both judges pass,
  reporting it as an approximation.

No cam detector code was added, so `src/shapes/cam.rs` does not exist in this
commit.

## Integration

To wire the accepted tube detector:

1. Add `mod tube;` to `src/shapes/mod.rs`.
2. Call `tube::detect(mesh, tol)` in `try_build`, after the primitive
   detectors (it costs 0.8 s here only when the mesh reaches it) and before
   the general path.
3. Keep `tests/tube_cam.rs` until the module is registered, then move its
   tests into the crate's normal test run or delete the target.
