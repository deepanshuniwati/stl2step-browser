# Phase 3: native-quality judge and candidate fallback

Phase 3 ports the native engine's quality gate, not a new converter. The
browser now measures its result against the mesh before saving it, reports
the verdict, and falls back to exact facets when the CAD result fails.

The native reference is `engine/mmm/fidelity.py` (`compare` and `judge`) and
`engine/mmm/pipeline.py` (the candidate loop). Neither Python module is used
by the browser at runtime; the Rust/WASM engine replaces them.

## What was ported

| Native Python | Rust/WASM |
|---|---|
| `fidelity.compare` | `src/fidelity.rs`, `compare` |
| `fidelity.judge` and `Verdict` | `src/fidelity.rs`, `judge` and `Verdict` |
| `Surface.nearest` / `point_triangle_distance` | `ogeom::mesh::Bvh` exact triangle queries |
| `exact_distances` over OCP faces | `ogeom::algo::PointDistance` for mesh points over the limit |
| `tessellate` and `_Faces.project` | `triangulate_with_faces` plus exact sampling in each face's `(u, v)` |
| `cKDTree` queries | `ogeom::mesh::Bvh` |
| `mesh_deflection`, `local_deflection` | Rust edge/dihedral and sagitta pass |
| `mesh_noise` quadric fit | Rust local quadric fit in a PCA frame |
| `thin_share`, `mesh_kind` | Rust triangle-height and noise pass |
| `Verdict._certainty`, recheck | Ported; the finer pass uses three times the points and a finer shape mesh |
| `pipeline` alternative method | `lib.rs` tries the exact faceted build when the CAD verdict fails |

The shape is not judged from an OCP mesh. Every face's triangles keep their
surface parameters; samples are drawn in that parameter space and evaluated
on the exact surface. This matters for a revolution whose profile is curved:
a coarse chord triangle can stand 1.5 mm off the surface even though its
corners are on it, and sampling the triangle's 3D interior would report a
false gap. The wavy wall exposed exactly that bug in the first port.

A mesh point over the limit is measured again with `PointDistance` on the
trimmed faces, capped at 2,000 points, as the native judge does. That keeps
the common path on the BVH and still measures a real notch exactly.

The dense-box path is a special case: when every vertex is on the bounding
box and every triangle is axial, the mesh is the box's boundary, so the
judge reports the exact zero-distance verdict and skips a million-point
sample. The 1,000,000-triangle block's judge costs about 0.12 s natively.

## Judge parity

Both judges read the same STL and STEP. The native script is
`web/tests/native_judge.py`; the comparison is `web/tests/parity_judge.py`.

| Case | Native p99 / max (mm) | Rust p99 / max (mm) | Kind | Native | Rust |
|---|---|---|---:|---:|---:|
| box | 7.4e-15 / 1.4e-14 | 7.2e-15 / 1.2e-14 | clean | 3.3 s | 0.11 s |
| cylinder | 0.000624 / 0.01205 | 0.000624 / 0.01205 | clean | 4.3 s | 0.04 s |
| sphere, 327,680 triangles | 0.000304 / 0.000847 | 0.000284 / 0.000448 | clean | 14.0 s | 1.42 s |
| wavy revolution, 50,820 triangles | 0.00589 / 0.00836 | 0.00607 / 0.00723 | clean | 9.1 s | 3.82 s |
| stepped revolution | 0.00261 / 0.01243 | 0.00261 / 0.01243 | clean | 3.8 s | 0.04 s |
| flanged bushing | 0.00447 / 0.01207 | 0.00447 / 0.00761 | clean | 4.5 s | 0.05 s |
| plate with holes | 0.00844 / 0.02291 | 0.00781 / 0.00999 | clean | 4.7 s | 0.06 s |
| coarse plate | 0.05807 / 0.13375 | 0.06091 / 0.13403 | coarse | 4.1 s | 0.04 s |

Every case agreed on `ok`, `within`, `within2`, `mesh_kind`, `certainty` and
the recheck decision. `local_max` differs on some cases (for example 0.371
versus 0.495 on the cylinder) because the Rust pass does not yet port the
native `_bend_continues` filter. It is below the 3.5 uncertainty limit on
all cases above and did not change a verdict.

A box with a 0.6 mm bump on one face makes both judges mark the result poor
and name the same 100 mm² planar face at 0.60 mm off the mesh. The face
report agrees on `kind`, `area`, `distance` and the number of far points
(1,744 native / 1,723 Rust).

## Browser acceptance

`web/tests/browser-judge.js` converts a block, a flanged bushing and the
coarse plate in Chrome and requires `judge.ok`, the expected `mesh_kind` and
at least 99% of the surface within twice the tolerance:

- block: 100% within 0.053 mm;
- flanged bushing: 100% within 0.049 mm;
- coarse plate: 100% within 0.093 mm, `mesh_kind: coarse`.

`web/tests/browser-judge-wavy.js` converts the 50,820-triangle wavy wall:

- 100% within 0.034 mm, largest gap 0.007 mm, `mesh_kind: clean`;
- 106–116 s total, of which 9.2–10.1 s is the judge (native judge: 9.1 s);
- the STEP reads back in OCP as one valid solid with four faces and
  3,473.059533 mm³.

The 1,000,000-triangle block takes 5.4–6.0 s in the browser against 4.98 s
before the judge (5.44 s in the final run); 0.12 s of that is the judge and
the rest is variance.

## Report fields

The conversion JSON now carries:

```json
"judge": {
  "fit_ok": true,
  "ok": true,
  "face_poor": false,
  "face_off": null,
  "tolerance": 0.016985,
  "within": 1.0,
  "within2": 1.0,
  "p99": 0.00607,
  "p999": 0.00659,
  "max": 0.00723,
  "worst": [-1.609, -8.342, 10.500],
  "wrong_way": 0.0,
  "wrong_way_shape": 0.0,
  "wrong_way_points": 0.00345,
  "mesh_kind": "clean",
  "certainty": 1.0,
  "local_max": 0.426,
  "rechecked": false,
  "empty": false,
  "unknown": false,
  "score": -0.454,
  "summary": "100.0% of the surface is within 0.03 mm of the mesh; largest gap 0.007 mm"
},
"method": "cad",
"fallback": null
```

`method` is `"cad"` or `"faceted"`; `fallback` is `"faceted"` when the exact
faceted build replaced a failed CAD result. The UI appends `File checked:
…% … mm` when the verdict passes and `Warning: …` when it does not.

## Per-face faults

`face_off` is ported for the faces the judge samples. A far point is let off
only when its nearest mesh triangle is a chord of that face: all three mesh
corners lie within 0.002 mm of the face's own surface. A 0.6 mm bump on a
flat box face has corners off the face, so it is still a fault.

`web/tests/make_face_fault.py` builds that fixture. On the plain box mesh the
native and Rust judges both mark it poor and name the same 100 mm² planar
top face at 0.60 mm off the mesh; `parity_judge.py` passes the face fields.
The UI warns with the face words instead of saying `File checked`.

## Two versions

The browser's exact faceted build is the valid fallback: when it builds it
follows the mesh by construction, so it passes the judge and replaces the
failed CAD result. If it cannot be built there is no second STEP to offer.
The native two-version selector is therefore not exposed; the report says
`"method": "faceted"` and `"fallback": "faceted"` for that case.

## Limits

- The first candidate is always CAD. The browser has no `Smooth` candidate
  yet; `preset`, `quality` and `tolerance` are not exposed in the UI.
- Scan classification is verified on a noisy sphere against the clean
  sphere's STEP: both judges choose `mesh_kind: scan`, recheck, and pass,
  with p99 0.1018 vs 0.0997 mm. A full 382k-triangle scan conversion is still
  too slow: `mm-convert` on `scan_plate_noisy.stl` did not finish in 30
  minutes and was stopped. That is recognition speed, not the judge.
- The noise/deflection filters are close but not identical to native
  (`_bend_continues`, `designed_flats` and the full local deflection are
  simplified). The coarse-plate and wavy cases are within 0.003 mm at p99.
- The 1M-box shortcut assumes every vertex is on the bounding box and every
  triangle is axial; a mesh failing either test takes the full judge.
- The chord test uses the nearest mesh triangle and its three corners, not
  the native test's box of all nearby chord triangles.

## Reproduce

```powershell
cargo build --release --manifest-path rust/mesh-mix-engine/Cargo.toml
python web/tests/make_face_fault.py
python web/tests/make_noisy_scan.py tests/models/cad_sphere.stl output/playwright/scan-noisy-sphere.stl
python web/tests/parity_judge.py `
  output/playwright/box-primitive.stl output/playwright/face-fault.step `
  output/playwright/scan-noisy-sphere.stl output/playwright/cad_sphere.step `
  output/playwright/wavy.stl output/playwright/rust-wavy.step `
  tests/models/cad_plate_holes_coarse.stl output/playwright/rust-cad_plate_holes_coarse.step

npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-rust open http://127.0.0.1:8765/web/ --browser=chrome
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-rust run-code --filename web/tests/browser-judge.js
npx.cmd --yes --package @playwright/cli@0.1.25 playwright-cli -s=mesh-mix-rust run-code --filename web/tests/browser-judge-wavy.js
```

`native_judge.py` is the reference; `parity_judge.py` exits non-zero when a
verdict field disagrees beyond its stated bounds.
