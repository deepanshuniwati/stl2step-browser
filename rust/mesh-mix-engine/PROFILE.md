# Profiling general recognition

Phase 0 measurement harness for the native Rust engine. It reads an STL and
times the `ogeom` steps the conversion runs, one at a time, so the cost of
reading, finding regions (recognition) and building faces can be told apart.
It changes no conversion code, detectors, UI or dependencies.

## What it runs

`src/bin/profile.rs` prints one `key=value` line per stage:

| Line | Call |
|---|---|
| `input` | `fs::read`, before any parsing |
| `read` | `ogeom::io::stl::read_with_quantum` |
| `regions_find` | `ogeom::algo::MeshRegions::find` with `MeshSolidOptions::default()` |
| `regions_list` | `MeshRegions::regions()`, counted by surface kind |
| `regions_build` | `MeshRegions::build` on those regions |
| `solid options=default` | `solid_from_mesh` with literal `MeshSolidOptions::default()` |
| `solid options=default_quantum` | the same, with `quantum` taken from the STL reader: the call the engine makes |
| `solid options=sweeps_off` | the literal default with `sweeps: false` |
| `solid options=patches_off` | the literal default with `patches: false` |
| `solid options=recognize_off` | the literal default with `recognize: false` |
| `volume options=default` | `volume_properties` on the default result |
| `total` | the whole run, including file I/O |

`solid_from_mesh` is `MeshRegions::find` followed by `MeshRegions::build`
with nothing changed between them, so `regions_find` plus `regions_build`
should be close to the matching `solid options=default` line. The difference
is heap warmth and measurement overhead; see Results.

The mesh volume is computed independently from the triangles (divergence
theorem) and printed with the volume of the B-rep, so the volume measurement
has a second opinion.

`--repeat N` times each stage N times and reports `ms` (the median wall
time), `cpu_ms` (the median process CPU time across the stage's threads),
`ms_min` and `ms_max`. On a busy machine wall time can be much larger than
CPU time; the CPU column is the part the engine actually spent. Where the
kernel uses parallel workers, `cpu_ms` is larger than `ms`. `cpu_ms` is
measured on Windows and is `NaN` elsewhere.

The kernel's worker count defaults to one, as in the browser build, which
cannot start threads. `--threads N` runs the native kernel with N workers to
show what parallelism buys. `--only` keeps a comma-separated subset of
`regions`, `default`, `quantum`, `sweeps`, `patches`, `recognize`; reading
always runs.

## Commands

All commands are run from the worktree root on Windows. `cargo` is at
`%USERPROFILE%\.cargo\bin\cargo.exe` on this machine.

Build:

```powershell
cargo build --release --manifest-path rust/mesh-mix-engine/Cargo.toml
```

Generate the primitive fixtures (the script writes `output/playwright` in the
checkout it is run from, which is gitignored):

```powershell
C:\Users\deepa\CC\mex-mix-web\web\runtime\native\Scripts\python.exe web/tests/make_primitives.py
```

`cylinder-primitive.stl` has 256 triangles and `torus-primitive.stl` 4096.
`wavy.stl` and `sphere-327680.stl` were already present in the main checkout's
`output/playwright`; they are not committed.

Profile a fixture:

```powershell
.\rust\mesh-mix-engine\target\release\profile.exe --repeat 3 `
  C:\Users\deepa\CC\mex-mix-web\output\playwright\cylinder-primitive.stl
```

For the 327,680-triangle sphere, only the read, the region split and the
default recognition are run:

```powershell
.\rust\mesh-mix-engine\target\release\profile.exe --only regions,default `
  C:\Users\deepa\CC\mex-mix-web\output\playwright\sphere-327680.stl
```

Add `--threads 12` to either command to profile the native parallel kernel
instead of the browser's single worker.

The measured runs behind the tables:

```powershell
$FIX = 'C:\Users\deepa\CC\mex-mix-web\output\playwright'
.\rust\mesh-mix-engine\target\release\profile.exe --repeat 3 "$FIX\cylinder-primitive.stl"
.\rust\mesh-mix-engine\target\release\profile.exe --repeat 3 "$FIX\torus-primitive.stl"
.\rust\mesh-mix-engine\target\release\profile.exe --repeat 2 --only regions,default "$FIX\wavy.stl"
.\rust\mesh-mix-engine\target\release\profile.exe --repeat 2 --only regions "$FIX\wavy.stl"
.\rust\mesh-mix-engine\target\release\profile.exe --only default,sweeps "$FIX\wavy.stl"
.\rust\mesh-mix-engine\target\release\profile.exe --only default,patches "$FIX\wavy.stl"
.\rust\mesh-mix-engine\target\release\profile.exe --only default,recognize "$FIX\wavy.stl"
.\rust\mesh-mix-engine\target\release\profile.exe --only regions,default "$FIX\sphere-327680.stl"
.\rust\mesh-mix-engine\target\release\profile.exe --repeat 2 --only regions "$FIX\sphere.stl"
.\rust\mesh-mix-engine\target\release\profile.exe --repeat 2 --only regions "$FIX\sphere-327680-to-10000.stl"
```

The wavy option pairs each start their own process, so the default in each
pair shares the machine conditions of the option run beside it. The clean
`--only regions` run is the one quoted in the stage table; the repeat-2 run
was under heavier load and took 22.9 s to find and 24.8 s to build.

## Results

Machine: AMD Ryzen 5 5600X (6 cores/12 threads), 32 GB, Windows 11 Pro;
`rustc 1.100.1`, release profile with thin LTO. All runs below use one kernel
worker (`threads=1`, the browser's case) unless a line says otherwise. The
machine was shared with other builds while the numbers were taken: wall times
moved by tens of percent between runs, CPU time moved under SMT contention,
and the find/build ratio stayed steady. Rerun on an idle machine for final
absolutes.

### Stage timings

| Fixture | Triangles | Regions found | read (ms) | `MeshRegions::find` (ms) | `MeshRegions::build` (ms) | `solid_from_mesh` default (ms) | Faces | Volume | Volume (ms) |
|---|---:|---|---:|---:|---:|---:|---:|---:|---:|
| `cylinder-primitive.stl` | 256 | 3: 2 plane, 1 cylinder | 0.1 | 2.4 | 7.1 | 8.3 | 3 | 6283.185329 | 0.3 |
| `torus-primitive.stl` | 4,096 | 1 torus | 1.7 | 25.6 | 33.8 | 53.3 | 1 | 3789.928016 | 0.4 |
| `wavy.stl` | 50,820 | 4: 2 plane, 1 cylinder, 1 swept | 19.7 | 13,658 | 14,286 | 27,800 | 4 | 3473.030668 | 313 |
| `sphere-327680.stl` | 327,680 | 1 sphere | 168.0 | 167,360 | 2,147 | 145,276 | 1 | 4.188790 | 0.08 |

`MeshRegions::find` plus `build` is the same work as `solid_from_mesh`, so
their sum checks the harness: 9.5 vs 8.3 ms (cylinder), 59.4 vs 53.3 ms
(torus), 27.94 vs 27.80 s (wavy), 169.5 vs 145.3 s (sphere). The solid runs
come after the region split in the same process and benefit from the heap the
first pass grew; machine drift between the two blocks explains the rest. Wavy,
the cleanest comparison, agrees within 0.5%; the small primitives differ by
11-14%, so their absolute split is less certain than the wavy and sphere
ratios. The region split is the cold, app-like number.

The mesh volume is the polyhedron the STL really is; the B-rep volume is
within the faceting error of it: cylinder +0.16% (the 64-sided circle),
torus +0.81%, wavy +0.062%, sphere +0.0034%. The volume measurement itself is
therefore agreeing with an independent calculation.

### Options

Cylinder and torus are medians of five repeats on a quiet machine. Differences
of a few milliseconds there are inside the Windows process-time tick and run
to run drift; the torus `patches: false` median was inflated by a load spike
(its minimum, 50.0 ms, is below the default's 52.0 ms minimum).

| Fixture | default (ms) | default + quantum (ms) | `sweeps: false` (ms) | `patches: false` (ms) | `recognize: false` (ms) | Faces default -> no recognition |
|---|---:|---:|---:|---:|---:|---|
| `cylinder-primitive.stl` | 8.3 | 8.4 | 8.4 | 8.0 | 0.85 | 3 -> 66 |
| `torus-primitive.stl` | 53.3 | 54.1 | 57.4 | 65.7 | 203.3 | 1 -> 2,048 |
| `sphere-327680.stl` | 145,276 | not run | not run | not run | not run | 1 -> - |

Wavy's options were measured by comparing each with a default run in the same
process. Its clean default, from the table above, is 27.8 s.

| `wavy.stl` run | wall (ms) | CPU (ms) | Faces |
|---|---:|---:|---:|
| default, paired with sweeps | 29,414 | 28,703 | 4 |
| `sweeps: false` | 24,828 | 23,938 | 12,288 |
| default, paired with patches | 29,630 | 28,563 | 4 |
| `patches: false` | 28,732 | 28,000 | 4 |
| default, paired with recognize | 34,785 | 33,719 | 4 |
| `recognize: false` | 876 | 875 | 12,392 |

On wavy, `sweeps: false` saved 4.6 s (16%) in its pair but replaced the
freeform face with 12,288 facets; a later all-options run under a load spike
showed a larger gap (47.0 s against 28.3 s) but is not a clean comparison.
`patches: false` saved under a second (3%) and left the same four faces.
`recognize: false` is the stable, order-of-magnitude result: 0.88 s against
28-47 s for a default run (about 30-50x faster), but it gives 12,392 planar
faces and no curved faces at all. On the torus, turning recognition off is
four times as slow as keeping it: 2,048 planar faces cost more to build than
one torus face. Recognition pays for itself when the analytic face replaces
many facets.

The optional `sweeps` pass carries a real but modest net cost on wavy (about
4.6 s, 16%, in the cleanest pair); the `patches` pass is under a second. They
are not the source of the tens of seconds.

### Scaling checks

| Mesh | Triangles | Regions | `find` (ms) | `build` (ms) |
|---|---:|---|---:|---:|
| `sphere.stl` | 5,618 | 1 sphere | 329 | 39 |
| `sphere-327680-to-10000.stl` | 10,000 | 9,979 planes | 4,324 | 5,319 |
| `sphere-327680.stl` | 327,680 | 1 sphere | 167,360 | 2,147 |

The clean sphere grows 58x in triangles and 509x in `find` time, while its
`build` time grows 54x: `find` is about `n^1.5` here, build is linear. The
decimated sphere is a different failure of scale: ten thousand triangles cut
into 9,979 tiny planar regions cost 13x the `find` of the 5,618-triangle
single-region sphere and 135x its build. Per-region bookkeeping and per-face
building, not only triangle count, set the cost.

The same single-region sphere run at twelve workers took 191.9 s in `find`,
about the same as the 167.4 s single-worker run under lighter load, so the
sphere's region growing does not parallelize: it is one region claimed from
one seed. Wavy's 50,820 triangles do parallelize: in an earlier 12-worker run
`find` was 3.6 s against 13.5 s for one worker, while `build` was 14.1 s
against 14.3 s. The browser gets the single-worker numbers.

## What the data says

1. **Large, smooth, single-region meshes spend almost all their time in
   `MeshRegions::find`.** The 327,680-triangle sphere is 98.7% find (160.3 s
   CPU) and 1.3% build (2.0 s CPU). Canonical sphere fitting is not the cost:
   the result is one sphere region and one face. The cost is finding/growing
   that one huge region. This is the first place to look for the sphere and
   other dense smooth meshes.
2. **Freeform and many-region meshes spend about half their time building
   faces.** Wavy's four faces take 14.0 s CPU to build against 13.4 s to find;
   the 10,000-triangle decimated sphere takes 5.3 s to build 9,979 planar
   faces. Per-face placement, seam/check work and per-region overhead matter
   more than raw triangle count here.
3. **Reading, counting faces and measuring volume are negligible.** Read is
   0.1 ms to 168 ms, face counting is microseconds, and volume is 0.08-0.4 ms
   for analytic solids. Only wavy's freeform face makes volume visible at
   0.31 s, about 1% of its conversion.
4. **Turning recognition off is not a workaround.** It is 30-50x faster on
   wavy and faster on the cylinder, but produces 12,392 and 66 planar faces
   instead of 4 and 3, and it is four times as slow on the torus. The product
   needs the curved faces.
5. **Small primitives are already at the noise floor.** Cylinder and torus
   complete in 8 ms and 53 ms, with build 57-75% of the total. The large wins
   are the dense single-region case (find) and the many-tiny-region case
   (per-face build).

## API limitations

- `ogeom-recon` emits no `ogeom_core::progress::Stage` announcements for
  recognition, `MeshRegions::find` or `MeshRegions::build`, and exposes no
  per-region timings. The harness can split recognition from face building
  only at the public `find` / `build` boundary. Inside `find`, welding,
  cleaning, adjacency, flat-patch noise, region growing and canonical fitting
  are one number; the `sweeps` and `patches` option runs are the only way to
  attribute part of it.
- Region time by surface kind is not reported by the kernel. The harness
  prints how many regions of each kind were found, which is context, not a
  timing.
- `MeshSolidReport` has no `closed` field; for the region split, closure is
  read from `edges_used_once` and `edges_used_more`.
- The required option runs use literal `MeshSolidOptions::default()`, so
  `quantum` is `None`. The engine's production call sets `quantum` from the
  reader; that is the separate `default_quantum` row, measured only for
  cylinder and torus.
- Process CPU time on Windows advances in scheduler ticks (15.625 ms here),
  so `cpu_ms` is not useful below about 16 ms. Short-stage comparisons use the
  median and minimum of repeated wall runs instead.
- The first big stage in a process pays for growing and faulting the heap;
  later runs of the same work can be faster, but load drift on this shared
  machine was often larger. Compare an option with a default run in the same
  process rather than across runs.
- The machine was shared with other builds. The same wavy default took 27.8 s
  in one quiet run and 47.0 s in a run hit by contention; short stages saw
  similar spikes. CPU time is steadier but not immune (SMT contention and
  clock changes moved it by up to about 1.7x). Repeated medians, same-process
  pairs and the find/build ratio are what to trust. Rerun on an idle machine
  for release-quality absolutes.
