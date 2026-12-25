# Local patch: ogeom-mesh 0.24.3

This directory is the upstream `ogeom-mesh` 0.24.3 crate (LGPL-2.1-only, see
`COPYING.LESSER`) with one focused change in
`src/triangulate/grid.rs`.

## What changed

The interior grid for a curved face used to start from just the domain
endpoints and midpoint. On a periodic spline whose extrema fall between those
probes (such as the spline meridian of the wavy-wall fixture) the midpoint sag
and endpoint normal turn can both read near zero, so the initial grid settles
and the later repair rounds spend all twelve refinement rounds expanding a
grid that never sampled the profile's actual breakpoints or waves.

The patch:

- seeds both chart directions from the spline's own knot breakpoints
  (`BSpline` patches; the generating curve of a `Revolution` or `Extrusion`;
  and through a `Trimmed` wrapper);
- includes the midpoint normal when measuring turn in `cell_error`, so a
  wave that leaves both ends (and the chord) agreeing cannot hide from the
  initial refinement pass;
- evaluates each midpoint sample once and reuses it for the split.

The existing grid refinement, constrained Delaunay construction, boundary
constraints, repair rounds and all verification are unchanged.

## Measured effect

On `output/playwright/wavy.stl` (release, native), total conversion dropped
from about 24.8 s to about 1.8 s with the STEP bytes identical
(SHA-256 prefix `B16DF801B784...`) and the full judge still passing. The four
faces are unchanged (2 planes, 1 cylinder, 1 freeform spline revolution).

## Browser verification (2026-12-25)

Local Playwright Chrome runs on the release Wasm (10,426,214 B): conversion
4,853–5,039 ms, wall 4,931–5,457 ms, Wasm memory 108,134,400 B (103.1 MiB,
down from the 1.4 historical 865.9 MiB), four faces, judge certainty 1.0
without recheck. The local Chrome build was verified independently with Open
CASCADE 7.9.3.1 on the downloaded STEP.
