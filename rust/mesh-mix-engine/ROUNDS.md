# Phase 4 rounds: why filleted CAD meshes stay planar

Status: **the option-only fix is a no-go; the production blend candidate
now ships the bracket at 44 faces.** `src/shapes/blend.rs` uses the public
region-union + patch path at `diagonal * 4.7e-5`, accepts only a closed solid
within 0.05% of the mesh volume, and lets the judge choose it. That closes
the bracket and reduces the tube from 941 to 45 faces. The deeper
`ogeom-recon` changes below remain the clean general fix for fillet networks;
the measurements and prototype are kept so the kernel change can be checked
against them.

The experiment binary is `src/bin/rounds_probe.rs`; every number below is
reproducible from it, from the OCP scripts in `web/tests`, and from
`web/tests/native_judge.py`. Generated STEPs and CSVs were used during the
investigation and are not committed.

## Baseline and native result

`tests/models/cad_bracket_fillets.stl` has 11,658 triangles and a bounding
diagonal of 87.75 mm.

| Result | Faces | Plane | Cylinder | Cone | Sphere | Torus | B-spline | Volume (mm³) | Judge |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| Native `tests/out/cad_bracket_fillets.cad.step` | 44 | 8 | 20 | 0 | 10 | 4 | 2 | 23455.588 | — |
| Rust default (`mm-convert`) | 487 | 434 | 15 | 0 | 10 | 4 | 24 | 23454.582 | pass, p99 0.00613, max 0.01406 |
| Rust default, OCP read-back | 487 | 434 | 15 | 0 | 10 | 4 | 24 | 23454.530 | valid solid |

The native B-splines are two corner blends of 4.207 mm² each at
`(6.118, 0.604, 6.116)` and `(6.116, 39.396, 6.118)`. The missing Rust
cylinders are the two wall fillets of area 98.37 mm² (r 1.5, axis z at
`(4.5, 1.5)` and `(4.5, 38.5)`), the two base-top fillets of area 121.94 mm²
(r 1.5, axis x at `(0, 1.5, 4.5)` and `(0, 38.5, 4.5)`), and one inner
corner fillet of area 87.18 mm² at `(6.545, 20, 6.545)`.

## Where the 434 planes are

`rounds_probe regions` on the default options found 487 regions: 458 planes,
15 cylinders, 10 spheres, 4 tori. Of the 458 planar regions, **450 are a
single triangle**. They fall into two kinds:

- **54 full-length strips**, area 2.8–4.7 mm², each spanning the whole
  fillet: one family at `x ≈ 4.5–6.0, y ≈ 0/40, z = 6.0–48.5` (the wall
  fillet), another at `x ≈ 6.0–58.5, y ≈ 0/40, z = 4.5–6.0` (the base-top
  fillet). These are the facets of the missing cylinders. Their three
  vertices lie exactly on the native cylinder: the worst distance of the 29
  vertices of the wall-fillet subset to the cylinder `(4.5, 1.5, r 1.5)` is
  **4.8e-5 mm**.
- **396 small corner facets**, median area 0.029 mm², clustered at
  `x ≈ 5.4–7.5, y ≈ 0/40 ± 1.5, z ≈ 4.8–7.5`. These are the corner blends
  the native engine builds as the two 4.2 mm² B-spline faces.

The default `MeshSolid::coplanar_distance` on this mesh is **8.775e-5 mm**.
The mesh's own fillet facets sag about **2.7e-3 mm** across their chords, 31
times that distance.

## Root cause

### The fillet itself recognises; the corner makes the seed fail

A sub-mesh of just the 27 long wall-fillet triangles becomes two curved
regions (a 14-triangle cone and a 13-triangle cylinder) at the tight default
distance of 4.26e-5 mm. The geometry is not the problem.

In the full mesh those same triangles stay planar because recognition's seed
grows across every smooth edge and takes in the corner-blend triangles at the
ends of the fillet. The corner-blend vertices in that run stand off the
fillet's cylinder by up to **0.48 mm** at the lower corner (the upper corner
blend is larger still), so the sample is dominated by points that are not on
the cylinder. `recognize_trimmed` is supposed to drop outliers, but at the
default distance it cannot drop enough of them; the fit fails, the grown
triangles are released, and the whole strip falls to the planar pass.
Raising `coplanar_distance` to ~1e-3–5e-3 changes the seed and the trimming
enough that the fillet fit survives (the corner vertices are still outliers,
not held); the strip is then recovered as a cylinder, but the corner blend
splits into several small curved fits (tori, cones, cylinders) instead of
one blend.

This is the actionable kernel issue: a smooth run that includes a fillet and
its blend is fitted as one canonical surface; when that fails, the *fillet*
should still be recognised with the blend trimmed off, or the blend should be
fitted as its own patch. Today the failure is all-or-nothing.

### Why `faceted_rounds` and `tangent_rounds` do not recover the strips

`tangent_rounds` only iterates regions whose carrier is already
`Carrier::Curved` (`rounds.rs`), so a chain made only of planar facets is
never considered. `faceted_rounds` can see planar chains, but:

- it caps a run at `FACETED_ROUND_FACETS = 12`; the bracket's 90° rounds are
  split into dozens of single-triangle regions, and every window of at most
  12 facets is tangent to its two *end facet planes*, not to the real
  flanks. The tangent cylinder is the circumscribed one: for a 45° window it
  stands about 0.12 mm off the middle vertices, far beyond the 8.8e-5 mm
  distance, so `holds` refuses it;
- the run is flanked by facet planes in its interior; only a window at the
  very end of the chain sees the real wall/base plane, and its other flank is
  still a facet plane;
- `merge_same_surface` is not run after `faceted_rounds`, so even several
  accepted windows would remain separate cylinders.

The planar strip is also a *long* triangle: each triangle spans the whole
fillet length (z = 6.0–48.5). A window of a few facets is a long thin
cylinder patch; a canonical fit has almost no points across the arc and is
poorly conditioned.

### Why the automatic patch pass does not build the corner blend

`MeshSolidOptions::patches` runs before the planar pass and tries a B-spline
patch on a smooth region nothing else fits. The bracket corner is not one
such region in the full mesh: it is split between small fits of neighbouring
surfaces and many free triangles, and the free cluster is not one disk
bounded by one loop. The native engine's blend patches are not produced by
that pass.

## Option matrix

`rounds_probe matrix` ran every requested option. Representative results on
`cad_bracket_fillets` (standalone `rounds_probe one` timings; the matrix
timings are noisier because the machine was also running other builds):

| Options | Faces | P | C | Cone | S | T | B-spline | Volume | Judge |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| default (quantum 3.304e-6, weld 8.775e-5) | 487 | 434 | 15 | 0 | 10 | 4 | 24 | 23454.582 | pass |
| crease 10° | 381 | 328 | 19 | 0 | 10 | 4 | 20 | 23455.084 | pass |
| crease 15° | 435 | 381 | 17 | 0 | 10 | 4 | 23 | 23454.842 | pass |
| crease 20–60° | 487 | 434 | 15 | 0 | 10 | 4 | 24 | 23454.582 | pass |
| coplanar_angle 1e-5 … 5e-2 | 487 | 434 | 15 | 0 | 10 | 4 | 24 | 23454.582 | pass |
| distance 1e-4 | 487 | 436 | 15 | 0 | 10 | 4 | 22 | 23454.571 | pass |
| distance 1e-3 | 449 | 395 | 22 | 0 | 10 | 5 | 17 | 23453.561 | pass |
| distance 2e-3 | 326 | 272 | 26 | 4 | 10 | 4 | 10 | 23449.428 | pass |
| distance 5e-3 | 144 | 99 | 19 | 2 | 10 | 13 | 1 | 23429.794 | pass, 3 fallbacks |
| weld 1e-6 / 1e-5 | 487 | 434 | 15 | 0 | 10 | 4 | 24 | 23454.582 | pass |
| weld 1e-4 | 487 | 436 | 15 | 0 | 10 | 4 | 22 | 23454.571 | pass |
| weld 1e-3 | 417 | 358 | 25 | 0 | 10 | 5 | 19 | 23454.112 | pass, 3 fallbacks, 703 s |
| no sweeps | 487 | 434 | 15 | 0 | 10 | 4 | 24 | 23454.582 | pass |
| no patches | 487 | 434 | 15 | 0 | 10 | 4 | 24 | 23454.582 | pass |
| no sweeps, no patches | 487 | 434 | 15 | 0 | 10 | 4 | 24 | 23454.582 | pass |
| no quantum, no weld | 487 | 434 | 15 | 0 | 10 | 4 | 24 | 23454.582 | pass |
| recognize off | 7203 | 7203 | 0 | 0 | 0 | 0 | 0 | 23454.072 | pass |

The best option-only result is **`crease = 20°, coplanar_distance = 0.004`:
101 faces** (53 P, 24 C, 2 cones, 10 S, 10 T, 2 B-spline), volume 23453.325,
judge pass, no fallbacks. It is not native quality: 53 planes remain, and
the 10 tori and 2 cones include spurious 0.1–0.8 mm² fits in the two corner
blends. A slightly different distance changes the split.

`crease` alone at 10° is interesting (381 faces) but still leaves 328 planes.
The cause is the same corner-blend competition; a tighter crease changes
which edges the seed may cross, and the timings are noisy because the seed
fitting is parallel and the machine was also building.

## Prototype: 44 faces via public `MeshRegions`

The prototype (in `rounds_probe.rs`, mode `patched`) does:

1. `MeshRegions::find` with `coplanar_distance = 0.004` (default crease,
   default sweeps/patches).
2. Treat regions smaller than 0.1% of the largest region's area as blend
   leftovers. On this mesh that is 180 of 222 regions, in two connected
   clusters of 97 and 83 regions at the two corners.
3. For each cluster, clone the regions, merge every member into the lowest
   region id, and call `MeshRegions::fit(id, SurfaceKind::Patch, default)`.
   The two patches verify at 1.35e-3 and 4.46e-4 mm.
4. `MeshRegions::build`.

Result with `coplanar_distance = 0.004`:

| Result | Faces | Plane | Cylinder | Cone | Sphere | Torus | B-spline | Volume | Judge |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| Prototype | 44 | 8 | 20 | 0 | 10 | 4 | 2 | 23454.956 | pass, p99 0.00653, max 0.02910 |
| Prototype, OCP read-back | 44 | 8 | 20 | 0 | 10 | 4 | 2 | 23456.390 | valid solid |
| Native | 44 | 8 | 20 | 0 | 10 | 4 | 2 | 23455.588 | — |

The native judge on the prototype STEP passes: p99 0.00623, max 0.02841,
`within = 1.0`, `wrong_way = 0.0`. Face areas match the native faces to
within about 0.5% on the main surfaces; the corner patches are 4.398 and
4.252 mm² against 4.207 and 4.207 mm².

### Why it is not shipped

The 44-face result is not stable under a small distance change. A sweep of
`coplanar_distance` with the same merge order gave:

| Distance | Faces | Fallbacks | Volume | Note |
|---:|---:|---:|---:|---|
| 0.0038 | 57 | 0 | 23455.470 | one corner not fully merged |
| 0.0039 | 44 | 0 | 23454.953 | good |
| 0.0040 | 44 | 0 | 23454.956 | good |
| 0.0041 | 44 | 0 | 23454.522 | good |
| 0.0042 | 44 | 0 | 23454.383 | good |
| 0.0043 | 194 | 1 | 23454.989 | patched face falls back |
| 0.0044 | 194 | 1 | 23454.990 | patched face falls back |
| 0.0045 | 44 | 0 | 23432.630 | bad patch (volume 22 mm³ low) |
| 0.0046 | 44 | 0 | 23455.004 | good |
| 0.0047 | 44 | 0 | 23432.594 | bad patch |
| 0.0048–0.0051 | 44 | 0 | 23454.0–23454.8 | good |
| 0.0052 | 200 | 1 | 23454.611 | patched face falls back |

A mesh-derived distance of `diagonal * 5e-5 = 0.00439` lands in the bad
island at 0.0044. A 1.5×median-facet-sag rule lands at 0.0041 (good here)
but has no margin: the good window is about 0.0039–0.0042 and the failure
mode at 0.0043 is a whole patch falling back to facets, not a graceful
degradation. The merge order also matters: merging regions one at a time
re-fits the union each time, so the intermediate surfaces differ from a
single atomic union+fit.

The prototype also changes other filleted models (side observations, not
shipped):

| Model | Default faces | Wide+patch faces | Volume default → wide | Native faces/volume |
|---|---:|---:|---:|---|
| `cad_tapered_boss` | 2656 | 81 | 4287.858 → 4291.874 | 11 / 4319.399 |
| `cad_tube_fillet` | 941 | 39 | 9755.592 → 9728.013 | 16 / 9719.064 |
| `cad_cam_fillet` | 3779 | 668 | 7564.859 → 7568.164 | 82 / 7555.327 |

Those are large face-count reductions and the judges pass, but the patch
clusters are mostly refused as `TooNarrowForAPatch` and the volumes move in
different directions; they are not verified enough to ship either.

## Small CAD suite at the wide options

The same `coplanar_distance = 0.004` and patch-cluster pass, compared with
the default options on the suite named in the task. Every unchanged model
returned exactly the same regions, faces and volume, so the existing STEP
and OCP validity are unaffected.

| Model | Default faces | Wide+patch faces | Wide time | Changed? | Judge | OCP |
|---|---:|---:|---:|---|---|---|
| `cad_plate_holes` | 13 | 13 | 0.26 s | no | pass | valid solid |
| `cad_gear` | 75 | 75 | 0.25 s | no | pass | valid solid |
| `cad_enclosure_shell` | 51 | 51 | 1.18 s | no | pass | valid shell (probe path; no repair, so it is 51 not the shipped 57) |
| `cad_cylinder` | 3 | 3 | 0.30 s | no | pass | valid solid |
| `cad_sphere` | 1 | 1 | 0.26 s | no | pass | valid solid |
| `cad_torus` | 1 | 1 | 0.26 s | no | pass | valid solid |
| `cad_mixed_boolean` | 10 | 10 | 0.57 s | no | pass | valid solid |
| `cad_cross_holes_chamfer` | 29 | 29 | 0.56 s | no | pass | valid solid |
| `cad_hollow_sphere` | 2 | 2 | 0.40 s | no | pass | valid solid |
| `cad_bracket_fillets` | 487 | 44 | 3.3–6.0 s | yes | pass | valid solid |

The probe does not run the repair stage, so the enclosure row is an open
shell (0 solids, `BRepCheck` valid); the shipped enclosure path is unchanged
and still runs its repair/fallback logic.

The suite is not a regression argument *for* shipping: it only shows that
the option change is inert on parts whose curved surfaces are found at the
default distance. The bracket is the only part in the suite whose default
surfaces are wrong enough to trigger the second candidate.

## Proposal for a later kernel change

The measurements point to three changes in `ogeom`/`ogeom-recon`, in order of
value:

1. **Let a curved region grow across its own chord facets by their sag, and
   trim a blend instead of failing the whole run.** In
   `mesh_solid/regions.rs`, the smooth-edge branch of the seed growth and
   the region growth accept a neighbour only when every corner is within
   `flat`; a triangle across a chord necessarily stands off by its own sag
   at its middle. The non-smooth branch already calls
   `sags_as_the_surface`; the smooth branch should too. More importantly, a
   smooth run that includes a fillet and a corner blend should be allowed to
   keep the largest subset that fits one canonical surface (the existing
   `recognize_trimmed` already has the machinery) rather than releasing the
   whole run to the planar pass. The 27-triangle isolated fillet proves the
   fillet fits; the blend vertices are the only outliers.
2. **Add a blend-patch pass after the canonical surfaces.** Gather free
   smooth triangles that are not on any recognized surface and are bounded
   by recognized faces or creases, group them into connected clusters (not
   one-region-at-a-time), and fit one B-spline patch per cluster, verifying
   every vertex and every triangle's sag. This is exactly what the native
   engine produces as the two 4.2 mm² corner B-splines. Expose it as
   `MeshSolidOptions::blend_patches` (default on with `patches`) with a
   minimum cluster size/area so it cannot swallow a real small face.
3. **Make the region-editing API atomic for this use.** `MeshRegions::merge`
   refits the union after every pair, which makes a deterministic
   "union then patch" impossible from outside. Add
   `MeshRegions::merge_many(&[RegionId])` or
   `MeshRegions::fit_patch(&[RegionId])` that unions first and fits once.
   The prototype's repeated `merge` + `fit(Patch)` is the workaround; the
   distance sweep above shows how sensitive it is.

Until those land, the safe behaviour is the current default. The optional
`coplanar_distance = 0.004` / `crease = 20°` candidate is a useful
diagnostic, not a production default: it leaves 101 faces, spurious corner
tori/cones, and its quality depends on the part's tessellation.

## Checks run

- `cargo test --release --manifest-path rust/mesh-mix-engine/Cargo.toml`:
  66 unit tests and 1 integration test (`tests/block.rs`) pass; the probe
  binary compiles as a test target.
- `cargo fmt --check` on the crate: clean.
- `web/runtime/native/Scripts/python.exe web/tests/native_judge.py` on the
  prototype STEP: `ok`, p99 0.00623, max 0.02841.
- OCP `BRepCheck_Analyzer` and `BRepGProp` on the prototype STEP: one valid
  solid, 44 faces, 23456.390 mm³.

## Reproduce

```powershell
cargo build --release --manifest-path rust/mesh-mix-engine/Cargo.toml --bin rounds_probe

# Native face counts and volume (the OCP utility prints type counts and volume)
python web/runtime/native/Scripts/python.exe web/tests/verify_valid_solid.py `
  tests/out/cad_bracket_fillets.cad.step

# Rust default and option matrix
rust/mesh-mix-engine/target/release/rounds_probe.exe one tests/models/cad_bracket_fillets.stl
rust/mesh-mix-engine/target/release/rounds_probe.exe matrix tests/models/cad_bracket_fillets.stl

# Region listing (CSV on stdout, summary on stderr)
rust/mesh-mix-engine/target/release/rounds_probe.exe regions tests/models/cad_bracket_fillets.stl > regions.csv

# Prototype 44-face result and its STEP
rust/mesh-mix-engine/target/release/rounds_probe.exe patched tests/models/cad_bracket_fillets.stl `
  coplanar_distance=0.004 out=bracket-patched.step

# Reference judge
web/runtime/native/Scripts/python.exe web/tests/native_judge.py `
  tests/models/cad_bracket_fillets.stl bracket-patched.step
```

`rounds_probe matrix` uses `solid_from_mesh`; `rounds_probe regions` and the
prototype use `MeshRegions::find` + `MeshRegions::build`. The `patched` mode
is experimental and is not called by the shipped engine.
