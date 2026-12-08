# Phase 4: the shelled enclosure

The shelled enclosure (`tests/models/cad_enclosure_shell.stl`) came out of the
Rust engine with 57 faces (17 planes, 24 cylinders, 16 spheres) against the
native part's 52 (12 planes, 24 cylinders, 16 spheres). The written STEP was
valid, but the native judge named a 277.5 mm² plane 0.60 mm off the mesh, and
the engine's own in-memory judge reported `wrong_way` 0.458.

## What was wrong

None of the three problems was in the STEP writer. OpenCASCADE read the old
file's tilted planes with the same areas and placements the in-memory shape
had; the extra planes existed before writing.

1. **The repair filled a missing plane with a curved patch.** The STL's inner
   ceiling is absent: a temporary print of the rims showed a four-edge rim at
   z = 23 spanning the cavity (x 4..56, y 4..36). `fill_holes` treated a
   four-edge rim as a small hole and used `Fairing::Curved` with refinement.
   The patch domed upward to about z = 23.4, and recognition fitted it as six
   slightly tilted planes of about 277.5 mm² each. They replaced the native
   part's one 1664 mm² plane at z = 23: 12 − 1 + 6 = 17 planes, five extra.
   The native engine's `fill_small_holes` fills the rim with a centroid fan,
   which stays in the rim's plane.

2. **The repair oriented every closed shell outward.** The STL is already
   wound correctly: the outer shell's signed volume is +58,354 and the
   cavity's is −41,955. `repair::orient` forced every closed piece positive,
   flipping the 1,708 cavity triangles. The judge then compared the shape's
   inward-facing cavity with an outward-facing mesh and counted 45.8% of the
   area as wrong way. The native `organise_bodies` keeps an outer shell
   positive and a cavity negative.

3. **`judge.exe` judged the raw open STL.** It welded but did not orient, and
   it did not repair, while the native judge's `load_and_prepare` fills the
   missing ceiling. The raw mesh therefore has no surface at z = 23, so the
   same 277.5 mm² face measured 1.94 mm (to the top plane at z = 25) instead
   of the native judge's 0.60 mm (to the filled ceiling at z = 23).

## What changed

- `repair::fill_holes` tests whether a rim's vertices lie on one plane (within
  the weld distance or 1e-4 of the rim's span). A planar rim is a missing
  face, so it is filled with `Fill { fairing: Flat, refine: false }`: two
  triangles on the rim's own corners, no invented dome and no new vertices.
  Non-planar holes keep the existing curved fill; the large-opening fallback
  is unchanged.
- `repair::orient` now groups closed pieces, measures their signed volumes
  and bounding boxes, and applies the native rule: a shell inside another
  wound the opposite way is a cavity. Outermost shells become positive and
  cavities negative; the stored orientation decides which is which, as in
  `organise_bodies`. Open pieces are left alone.
- `fidelity::weld_mesh` calls `repair::orient` after welding, so the judge's
  distance and normal sampling sees the same orientation the native judge
  does. This is what makes `wrong_way` honest for hollow parts.
- `judge.exe` runs the repair pipeline when the STL is open, as the converter
  does before recognition and as `native_judge.py` does. Open STLs are no
  longer measured against a shape built from their repaired form.
- `MeshSolidOptions` needed no tuning: the extra planes were created by the
  repair, not by region recognition.

## Results

| Check | Before | After |
|---|---|---|
| Engine faces | 57 (17 plane, 24 cylinder, 16 sphere) | 52 (12 plane, 24 cylinder, 16 sphere) |
| Engine volume | 15,963.15 mm³ | 16,410.1825 mm³ (native 16,410.1829) |
| In-memory judge | p99 0.0107, max 0.0214, wrong_way 0.458, poor | p99 0.0108, max 0.0210, wrong_way 0, pass |
| `judge.exe` on the STEP | p99 0.1139, max 1.94, face_poor | p99 0.0108, max 0.0208, no poor face |
| Native judge on the STEP | within 0.907, max 0.604, face_poor | within 1.0, max 0.0216, no poor face |
| OpenCASCADE read-back | valid, 57 faces, 5 extra planes | valid, 52 faces, 1 solid, 16,410.1825 mm³ |

The native judge names no face after the fix. OpenCASCADE's face types,
areas, placements and volume now match the native STEP for the same STL.

## Tests

- `repair::tests::fills_a_large_planar_opening_flat` removes both triangles of
  the block's top and requires a closed, unrefined four-edge patch on the
  original vertices.
- `repair::tests::keeps_a_cavity_facing_into_the_cavity` builds a hollow box
  (outer +, inner −) and requires `orient` to leave it untouched;
  `turns_an_inside_out_solid_outward` covers the single-shell case.
- `fidelity::tests::a_hollow_box_is_judged_with_its_cavity_inward` recognises
  a hollow box mesh and requires the judge to pass with `wrong_way` 0.
- `web/tests/verify_enclosure.py` converts the enclosure, reads the STEP in
  OpenCASCADE (one valid solid, exactly 12/24/16 faces, native volume) and
  runs `native_judge.py` (ok, 100% within tolerance, no poor face).

All other CAD models (`cad_bracket_fillets`, `cad_gear`, `cad_plate_holes`,
`cad_cylinder`, `cad_sphere`, `cad_torus`, `cad_mixed_boolean`, `cad_cone`,
`cad_cross_holes_chamfer`, `cad_hollow_sphere`, `cad_two_bodies`) still write
one valid solid (two for `cad_two_bodies`) with the same face counts as
before, and their in-memory judges pass. The enclosure is the only model here
that is open and needed repair.

## Limits

- `cad_bracket_fillets` still comes out with 487 faces against the native
  part's 44 (24 fitted B-splines). That is the general recognition difference
  already present before this phase and is not changed here.
- The hollow-sphere judge is still coarser than native (`within` 0.37 against
  1.0) because the Rust mesh-deflection estimate is lower than the native
  one; it is a pre-existing judge difference on that coarse sphere, not an
  orientation or repair effect.
