# Phase 2 feasibility: coarse proxy recognition plus exact refit

Status: experiment complete; recommendation at the end. This work changes no
production conversion code, detectors, UI or library API.

## What was built

`src/bin/proxy.rs` is a native experiment binary. It:

1. reads an STL with `ogeom::io::stl::read_with_quantum` (the reader welds the
   triangle soup, so `simplify` gets a closed, indexed mesh);
2. decimates it with `ogeom::mesh::simplify` at triangle targets, at error
   targets, or with `Target::Verified`;
3. times `solid_from_mesh` on each proxy, with `quantum` from the reader in
   `MeshSolidOptions`, as the engine's recognition call does;
4. times full recognition on the original (`MeshRegions::find` plus
   `MeshRegions::build`, which is what `solid_from_mesh` does) and compares
   region surface kinds, built face surface kinds and `volume_properties`;
5. carries the proxy's region labels back to the original mesh two ways:
   - the public vertex map: `Simplified::result_vertex` then
     `MeshRegions::vertex_of` and the region's welded triangles;
   - the public nearest-triangle map: a `Bvh` over the proxy's welded
     triangles, `Bvh::nearest_many` at the original triangle centres, then
     `MeshRegions::region_of`;
6. refits each proxy region's surface to the original triangle corners with
   the public `ogeom::algo::recognize::recognize_points`, and reports the
   kind it found, the measured worst deviation before and after, and the
   time.

`--widen F` sets the proxy's `coplanar_distance` to `F` times the decimation
error. `--full-only` runs only the original. There is no `--repeat`: the
numbers below are single runs; process CPU time is printed and is the more
stable column on this shared machine.

## Commands

All commands were run from the worktree root on Windows, with
`%USERPROFILE%\.cargo\bin\cargo.exe`.

```powershell
cargo build --release --manifest-path rust/mesh-mix-engine/Cargo.toml

$FIX = 'C:\Users\deepa\CC\mex-mix-web\output\playwright'
$PROXY = '.\rust\mesh-mix-engine\target\release\proxy.exe'

# wavy: full, then the triangle targets in a second process
& $PROXY --targets 20000,50000 "$FIX\wavy.stl"
& $PROXY --targets 20000,30000,40000 --no-full "$FIX\wavy.stl"

# the principled target: decimate only while the error stays at the
# recognition distance (diagonal * 1e-6)
& $PROXY --targets none --error-ratios 1e-6 --no-full "$FIX\wavy.stl"

# 327k sphere: full once; proxies separately to avoid one long process
& $PROXY --full-only "$FIX\sphere-327680.stl"
& $PROXY --targets 20000 --no-full "$FIX\sphere-327680.stl"
& $PROXY --targets 50000,100000 --no-full "$FIX\sphere-327680.stl"

# small CAD fixtures
& $PROXY --targets 200,300,400 "$FIX\revolution-stepped.stl"
& $PROXY --targets 300,600,900 "$FIX\flanged-bushing.stl"
& $PROXY --targets 300,600,900 "$FIX\revolved-variant.stl"
```

Captured output is in `output/playwright/proxy-*.txt` (gitignored).

The `--widen 2` experiment on `wavy.stl` at 20k triangles was stopped after
more than 10 minutes with no output past the `widen` line. It is a failed
attempt, not a measured result; the process was killed and is not used below.

Fixtures (from the main checkout's `output/playwright`, not committed):

| Fixture | Triangles | Positions | Mesh volume | Diagonal |
|---|---:|---:|---:|---:|
| `wavy.stl` | 50,820 | 25,410 | 3470.880940 | 34.66475 |
| `sphere-327680.stl` | 327,680 | 163,842 | 4.188648580 | 3.464102 |
| `revolution-stepped.stl` | 500 | 252 | 1706.194615 | 29.38119 |
| `flanged-bushing.stl` | 1,260 | 630 | 6304.553922 | 49.55022 |
| `revolved-variant.stl` | 1,260 | 630 | 2869.699435 | 38.09916 |

`flanged-bushing.stl` and `revolved-variant.stl` are the multi-feature CAD
fixtures used here (planes plus three cylinders each, with bores and steps).
A `cad_mixed_boolean`-style plate/bracket with holes and fillets was not
present in this checkout, so it was not tested.

## Results

Machine: AMD Ryzen 5 5600X (6 cores/12 threads), 32 GB, Windows 11; one
kernel worker, the browser's case. The machine was shared with other builds.
Wall times moved by tens of percent between runs; the CPU column is process
CPU time and is steadier. On the 500/1,260-triangle fixtures the Windows CPU
tick is 15.625 ms, so their CPU times are coarse and the wall times are quoted
where that matters. `P` = plane, `C` = cylinder, `T` = torus,
`BSpline` = fitted B-spline patch, `Swept` = fitted sweep/revolution.

### wavy.stl

Full recognition uses 4 regions and 4 faces: 2 planes, 1 cylinder and 1
fitted revolution (recognized as `Swept` before the build). It takes 30.16 s
CPU (14.19 s find + 15.97 s build) and gives volume 3473.030668.

| Target | Triangles | Simplify error | Regions | Built faces | Volume | Delta vs full | Solid CPU |
|---|---:|---:|---|---|---:|---:|---:|
| full | 50,820 | — | 4: 2P, 1C, 1Swept | 4: 2P, 1C, 1Rev | 3473.030668 | 0 | 30.16 s |
| 20,000 | 20,000 | 2.399e-3 | 11,668: all P | 11,668: all P | 3471.163565 | -0.054% | 14.08 s |
| 30,000 | 30,000 | 0 | 4: 2P, 1C, 1Swept | 4: 2P, 1C, 1Rev | 3473.030669 | ~0 | 51.28 s |
| 40,000 | 40,000 | 0 | 4: 2P, 1C, 1Swept | 4: 2P, 1C, 1Rev | 3473.030668 | ~0 | 43.22 s |
| 50,000 | 50,000 | 0 | 4: 2P, 1C, 1Swept | 4: 2P, 1C, 1Rev | 3473.030668 | ~0 | 30.06 s |
| `Error 1e-6` | 26,040 | 1.686e-7 | 4: 2P, 1C, 1Swept | 4: 2P, 1C, 1Rev | 3473.030668 | ~0 | 29.81 s |

Simplify cost is separate: 1.47 s CPU at 20k, 1.63 s at 30k, 0.61 s at 40k,
0.09 s at 50k, 0.27 s for `Error 1e-6`. The 30k and 40k wall times were much
worse than their CPU times (83.5 s and 48.7 s) because the machine was busy.

What this says:

- A triangle count that saves recognition time (20k, 2.1x fewer CPU seconds)
  loses **every curved surface**: 11,668 planar faces instead of 4. Volume
  stays close, so volume alone would not catch it.
- A proxy that preserves all four surfaces does **not** save time. 50k is
  indistinguishable from full input (1.6% fewer triangles, same 30 s CPU).
  30k and 40k are *slower* than full recognition despite having 41% and 21%
  fewer triangles.
- `Target::Error` at the original recognition distance (diagonal * 1e-6 =
  3.47e-5) is the only principled proxy tested: it halves the triangles
  (26,040) with worst accepted error 1.69e-7 and preserves all four surfaces
  and the volume. It still costs 29.81 s CPU against 30.16 s for full: no
  speedup.

### sphere-327680.stl

Full recognition is one sphere region, one sphere face, 133.72 s CPU
(131.61 s find + 2.11 s build), volume 4.188790201 (0.0034% above the mesh
volume).

| Target | Triangles | Simplify error | Regions | Built faces | Volume | Delta vs full | Solid CPU |
|---|---:|---:|---|---|---:|---:|---:|
| full | 327,680 | — | 1 sphere | 1 sphere | 4.188790201 | 0 | 133.72 s |
| 20,000 | 20,000 | 4.115e-5 | 19,891: all P | 19,891: all P | 4.184622499 | -0.0995% | 23.27 s |
| 50,000 | 50,000 | 9.652e-6 | 49,525: all P | 49,525: all P | 4.187143241 | -0.0393% | 87.56 s |
| 100,000 | 100,000 | 2.886e-6 | not run (solid: 1 sphere) | 1 sphere | 4.188566721 | -0.0053% | 164.81 s |

Simplify cost is 18.13 s CPU at 20k, 16.02 s at 50k, 8.84 s at 100k. At 100k
the build raised its own coplanar distance to 8.214e-5 and fitted one sphere.
The 100k run's `regions_find`, carry-back and refit stages did not finish
inside the 10-minute cap; the `solid_from_mesh` line above completed and is
the evidence used. Only one run was made for each sphere target.

What this says:

- 20k and 50k are much faster (23 s and 88 s CPU) but produce a closed
  "sphere" made of 19,891 and 49,525 planes. The volume is still within
  0.1%, again showing volume is not a type check.
- 100k recovers the sphere but costs 164.81 s CPU, **more** than the 133.72 s
  full recognition. There is no target that both preserves the type and
  saves time.

### Small CAD fixtures

Full recognition is 5-6 analytic faces in each case. The proxies are small,
so recognition is milliseconds; the proxy runs are slower because they build
tens to hundreds of planar/fallback faces. Wall times are shown where the CPU
tick is too coarse.

`revolution-stepped.stl` (500 triangles, full volume 1709.026400):

| Target | Triangles | Simplify error | Regions | Built faces | Volume | Delta vs full | Solid |
|---|---:|---:|---|---|---:|---:|---:|
| full | 500 | — | 5: 3P, 2C | 5: 3P, 2C | 1709.026400 | 0 | 30.9 ms |
| 200 | 200 | 0.4844 | 45: 44P, 1T | 45: 44P, 1T | 1335.454400 | -21.86% | 313 ms |
| 300 | 300 | 0.1717 | 7: 5P, 2T | 5: 3P, 2T | 1142.657247 | -33.14% | 391 ms |
| 400 | 400 | 0.07978 | 55: 53P, 1C, 1T | 76: 75P, 1C | 1706.289998 | -0.16% | 306 ms |

`flanged-bushing.stl` (1,260 triangles, full volume 6308.318061):

| Target | Triangles | Simplify error | Regions | Built faces | Volume | Delta vs full | Solid |
|---|---:|---:|---|---|---:|---:|---:|
| full | 1,260 | — | 6: 3P, 3C | 6: 3P, 3C | 6308.318061 | 0 | 53.9 ms |
| 300 | 300 | 1.1789 | 55: 52P, 3T | 132: 129P, 1T, 2BSpline | 6013.535979 | -4.67% | 734 ms |
| 600 | 600 | 0.2519 | 77: 75P, 2T | 184: 183P, 1T | 5665.089524 | -10.20% | 616 ms |
| 900 | 900 | 0.08912 | 146: 142P, 2C, 2T | 340: 340P | 6305.554866 | -0.044% | 1.62 s |

`revolved-variant.stl` (1,260 triangles, full volume 2871.412791):

| Target | Triangles | Simplify error | Regions | Built faces | Volume | Delta vs full | Solid |
|---|---:|---:|---|---|---:|---:|---:|
| full | 1,260 | — | 6: 3P, 3C | 6: 3P, 3C | 2871.412791 | 0 | 66.8 ms |
| 300 | 300 | 0.6474 | 109: 108P, 1T | 110: 106P, 2T, 2BSpline | 2635.211129 | -8.23% | 677 ms |
| 600 | 600 | 0.1397 | 156: 153P, 1C, 1T, 1Swept | 282: 279P, 1C, 2BSpline | 2867.166323 | -0.148% | 1.41 s |
| 900 | 900 | 0.05413 | 151: 145P, 3C, 2T, 1Swept | 343: 336P, 3C, 4BSpline | 2868.723254 | -0.094% | 2.80 s |

The `flanged-bushing` 20k target is a useful control: it is above the mesh
size, so `simplify` makes no change, and the proxy gives exactly the full
6 regions, 6 faces, volume 6308.318061 and 0 delta. The harness reproduces
full recognition when the proxy is the input mesh.

Important: the 300-step and 600-flange results are **closed solids** whose
reported `recognition_withdrawn` is `false`, yet their B-rep volumes are 33%
and 10% below the full B-rep. The stepped 300 case replaces two cylinders
with two tori; the flange 600 case replaces three cylinders with planes and a
torus. The kernel's volume fallback did not fire on these builds.

## Carry-back and exact refit

### What the public API provides

| Question | Public `ogeom` answer |
|---|---|
| Original vertex -> proxy vertex | Yes: `Simplified::result_vertex` |
| Proxy vertex -> welded proxy vertex | Yes: `MeshRegions::vertex_of` |
| Proxy region labels and triangles | Yes: `MeshRegions::regions()`, `region_of`, `triangles`, `points` |
| Original triangle -> proxy region directly | No. Either compose the vertex maps (vertex-level), or build a `Bvh` over `regions.triangles()` and query each original triangle centre (triangle-level, what this harness does) |
| Built proxy face -> source region | No. `MeshSolid` has `shape`, `closed`, `coplanar_distance` and `report`; only `report.fallbacks` names a `RegionId`. There is no face-to-region history map |
| Construct `MeshRegions` from an external partition | No. `MeshRegions::find` is the only constructor. `find_as_listed` and `put_surface_unverified` are `test-hooks` only |
| Refit one existing region to a chosen kind | Yes: `MeshRegions::fit(id, SurfaceKind, FitConstraints)`, verified against the region's vertices |
| Bulk merge/import of regions | No. `merge` and `split` are pairwise and refit on every call |
| Refit a surface from original points and normals | Yes: `ogeom::algo::recognize::recognize_points`, returning `Recognized { surface, deviation }` |
| Measure a surface against original vertices | Yes: `Canonical::distance_to` (used for `worst_before`) |
| Independent volume | Yes: `volume_properties` (used for all volumes) |

The vertex map alone was not useful on coarse proxies: at 20k on wavy and
20k/50k on the sphere it produced **zero** unique-region vertices, because
every proxy vertex is shared by several one-triangle regions. It was useful
on the near-full wavy proxies: 24,990 of 25,410 vertices carried one region,
49,980 of 50,820 triangles had a majority label, and 69.2% of the area was
labelled (30.8% boundary/ambiguous). The nearest-triangle map labels every
original triangle, but has no confidence value; on the 20k sphere every one
of 327,680 triangle centres was farther from the proxy than
`Simplified::error` (max 7.75e-4). On the 50k wavy proxy the nearest map was
exact (max distance 1.7e-13) and 97.5% of triangles had all three corners
agreeing; 68.5% of area had a consistent label, the rest being large
boundary/crease triangles.

The refit samples every original triangle corner of a region (positions
de-duplicated per region, normals area-weighted). This worked even when the
vertex map had no interior vertices: a crease vertex lies on both adjacent
surfaces. It is evidence, not a ground-truth label-purity measurement.

### Refit measurements

`worst before` is the proxy surface's worst distance to the original corner
samples of that region; `worst after` is `recognize_points`'s measured worst
deviation over the same samples. The tolerance passed to `recognize_points`
is the original mesh's coplanar distance when the full run was made (3.47e-5
wavy, 3.46e-6 sphere, 4.96e-5 flange, 1.06e-4 revolved); otherwise the
proxy's own distance.

| Case | Partition | Refit result | Worst before | Worst after | Verdict |
|---|---|---|---:|---:|---|
| flanged 20k control | correct (6/6) | P 3/3 kind matches, C 3/3 | 0; 8.97e-7 | 0; 8.97e-7 | surface refit is exact |
| wavy 30k/40k | correct (4/4) | P 2/2, C 1/1; swept unsupported | 0; 1.25e-7; swept 5.24e-7 | 0; ~1.25e-7 | canonical refit holds; freeform is only checked |
| wavy 20k | wrong (11,668 planes) | 9,074/11,667 refits ok; 8,993 plane matches, 81 other, 2,593 failed | 9.11e-3 | 3.99e-7 | local fits cannot repair the partition |
| sphere 20k | wrong (19,891 planes) | 19,817/19,891 refits ok, **0** plane matches (curved local fits), 74 failed | 8.37e-4 | 4.61e-8 | local fits are excellent, partition is 19,891 pieces |
| sphere 50k | wrong (49,525 planes) | 45,623 ok, 82 plane matches, 45,541 other, 3,902 failed | 3.06e-4 | 2.66e-6 | same |
| flange 600 | wrong (75 planes, 2 tori) | P 25/75 ok, 10 matched; T 2/2 refit but 0 torus matches | 5.06e-2 | 1.01e-7 | local refit does not fix a 10% volume error |
| revolved 900 | wrong (145 planes, 3 C, 2 T, 1 swept) | P 117/145 ok, 115 matched; C 3/3; T 0/2; swept no public refit | swept 2.86e-2 | 8.22e-7 | proxy freeform surface does not hold original vertices |

The clear result: **surface-parameter refit to the original vertices is
feasible** for the canonical kinds `recognize_points` supports (planes,
cylinders, cones, spheres and tori); it was measured on planes, cylinders,
spheres and tori. Deviations are at or below the original coplanar distance.
It is fast (roughly 10-40 ms per large region; 12,705 samples on the wavy
cylinder cost 10-40 ms). It does **not** make the end-to-end refit feasible:
there is no bulk merge for the 19,891 sphere patches, and the refitted
surface cannot be fed back into a build without a `MeshRegions` constructed
on the original mesh.

`Swept` surfaces have no public point refit. The proxy's own swept surface
held the wavy original vertices (5.24e-7) but on revolved 900 its distance to
original vertices was 2.86e-2, far outside the 1.06e-4 recognition distance;
a coarse freeform fit cannot be assumed exact.

## Does coarse-proxy recognition preserve surface types and volumes?

**Surface types: no**, not at reductions that save time.

- wavy 20k: all 4 surfaces -> 11,668 planes (types lost; volume within
  0.054%).
- sphere 20k/50k: 1 sphere -> 19,891/49,525 planes (types lost; volume within
  0.1%).
- stepped 200/300: 2 cylinders -> 1/2 tori, 44/5 planes; volume -21.9%/-33.1%.
- flange 300/600: 3 cylinders -> 0 cylinders, tori/BSpline/planes; volume
  -4.7%/-10.2%.
- revolved 300: 3 cylinders -> 0 cylinders, 1 torus and 108 planes; volume
  -8.2%.

Types are preserved only when decimation is effectively free: wavy
30k/40k/50k (error 0; 1.6-41% reduction) and `Target::Error` at the
recognition distance (wavy 26,040, error 1.69e-7). The sphere preserves its
type at 100k but costs more than full recognition.

**Volumes: the proxy mesh volume survives, the B-rep volume does not.**

- Proxy mesh volume was within 1.2% of the original in every measured case,
  and within 0.16% for most proxies of 400 triangles or more.
- Built B-rep volumes ranged from 0 to -33.1%. The worst cases were closed
  solids with `recognition_withdrawn=false`: stepped 300 is -33.1%, stepped
  200 -21.9%, flange 600 -10.2%, revolved 300 -8.2%.
- Therefore neither closure nor `volume_vs_original_mesh` can validate a
  proxy result. Independent volume measurement and a face-to-region/type
  check are required.

## Go/no-go

**NO-GO for production integration of coarse-proxy recognition as it stands.**

Evidence:

1. At the reductions that are fast, surface types are lost (wavy 20k;
   sphere 20k/50k; every small CAD proxy at 200-600). At the reductions that
   preserve types, recognition is equal to or slower than full (wavy
   30k/40k/50k; sphere 100k).
2. Triangle count is not the bottleneck. The wavy error-bounded proxy halves
   the triangles and preserves everything but still takes 29.8 s CPU against
   30.2 s full; the 327k sphere's 100k proxy takes 164.8 s against 133.7 s
   full. The cost is region growing and per-face building, not raw triangles.
3. The current public API cannot build the exact B-rep from the proxy's
   labels and refitted surfaces. `MeshRegions::find` must run on the original
   mesh; that is the dominant cost. There is no public partition constructor,
   no face-to-region map, and no bulk merge/import.
4. The kernel's own volume fallback did not catch three closed, badly wrong
   proxy solids (-33%, -22%, -10%). `recognition_withdrawn` was false in all
   three. This makes proxy output unsafe to ship without a new validation
   layer.

**Conditional GO** only for a Phase 3 kernel-API spike, if the owner wants to
pursue it. It should start by adding (or proving) the following in `ogeom`,
then rerun this same harness:

1. A public region-seeded build: `MeshRegions` from the original mesh plus a
   per-triangle region label and per-region `Canonical` surface (or a
   `find_seeded`/`from_partition` entry point), using the existing seam,
   corner, face and check pipeline.
2. A bulk proxy-to-original projection with confidence, and a bulk merge or
   agglomeration path. The public `merge` is pairwise and refits on every
   call; 19,891 sphere patches must not become 19,891 merges without a
   measured cost.
3. A decimation-error-aware tolerance input. `Target::Error` at the
   recognition distance is the only setting that preserved wavy's types; the
   `--widen 2` attempt on wavy 20k did not complete in 10 minutes, so
   widening the coplanar distance is not yet a safe recipe.
4. Guards that fail closed: independent mesh-volume comparison, per-region
   area/volume checks, and a face-to-region map so a wrong analytic fit can
   be named and rejected. The stepped 300 / flange 600 cases show the current
   build can be closed and wrong.
5. An end-to-end performance target that includes simplify, projection,
   refit and build. The current numbers do not clear it: proxies are 10-40x
   slower on the 500/1,260-triangle CAD fixtures, and the only fast large
   proxies are the wrong-type ones.

If those changes are not on the table, the better use of effort is to speed
up the existing `MeshRegions::find` / freeform build, since the measurements
show the cost is there, not in triangle count.

## Remaining risks and limits

- Only one 327k sphere fixture was available, and each of its targets was run
  once. The 100k proxy's `regions_find` and refit did not finish within 10
  minutes; only its completed `solid_from_mesh` is used.
- The `--widen 2` wavy 20k run was killed after 10 minutes with no output past
  the widen line. The cause was not isolated; treat it as one pathological
  attempt, not a general result.
- `Target::Verified` is implemented in the binary but was not run. It is
  strictly more expensive than `Target::Error` and cannot avoid the
  recognition-tolerance mismatch; a separate study would be needed before
  claiming anything about it.
- Carry-back quality is measured by consistency, not against a ground-truth
  original region partition. The nearest-triangle map has no confidence
  value; the vertex map fails on coarse proxies. The exact-refit evidence is
  strongest on the no-op flange control and the wavy 30k/40k/50k proxies,
  where the proxy partition is known to match the full one.
- The multi-feature CAD coverage is two turned parts (flange/bushing and a
  stepped variant), not a plate or bracket with holes, counterbores and
  fillets. A `cad_mixed_boolean`-style fixture was not present and was not
  generated.
- Wall times on this shared machine are not release-quality absolutes. CPU
  time, same-process comparisons and the stated ratios are what to trust;
  rerun on an idle machine for final numbers.
- No production code, detectors, UI or dependency versions were changed. The
  only committed source is `src/bin/proxy.rs` and this report.
