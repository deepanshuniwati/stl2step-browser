# Phase 5 baseline — browser conversion timings

Measured 2026-12-10 with the release Wasm build, Chrome through the
Playwright CLI, and the `rust-engine.html` probe. Each row starts from a fresh
page; `total` is the engine's `timings.total_ms` (conversion only), while
`elapsed` includes page and Wasm startup. One run per fixture; repeat with
`--repeat`/multiple runs before treating small differences as real.

Run:

```powershell
python web/tests/prepare_fixtures.py
python web/serve.py
# in another terminal:
node_modules/.bin/playwright-cli -s=bench open http://127.0.0.1:8765/web/ --browser=chrome
node_modules/.bin/playwright-cli -s=bench run-code --filename web/tests/browser-bench.js
```

| Case | Triangles | Faces | Total (s) | Read (ms) | Recognize (ms) | Blend (ms) | Judge (ms) | Notes |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| Block | 12 | 6 | 0.038 | 0.7 | 1.7 | 0 | 0.2 | exact box |
| Dense block | 1,000,000 | 6 | 2.172 | 1,083.9 | 761.7 | 0 | 273.6 | dense-box path |
| Flanged bushing | 1,260 | 6 | 0.281 | 1.6 | 94.1 | 0 | 152.9 | exact fast path |
| Cone | 1,052 | 3 | 0.246 | 2.4 | 12.7 | 0 | 197.9 | exact fast path |
| Torus | 22,050 | 1 | 1.215 | 24.4 | 411.1 | 0 | 727.4 | exact fast path |
| Sphere | 5,618 | 1 | 1.763 | 9.9 | 533.6 | 0 | 927.4 | exact fast path |
| Wavy | 50,820 | 4 | **115.963** | 51.1 | **101,712.9** | 0 | 10,252.4 | freeform, general path |
| Bracket | 11,648 | 44 | **55.352** | 13.0 | **40,387.4** | **12,820.7** | 512.9 | general first, then blend |
| Cam | 6,598 | 4 | 8.919 | 7.3 | 7,175.0 | 0 | 825.9 | exact fast path |
| Tube | 5,760 | 13 | 2.435 | 6.7 | 1,178.0 | 0 | 727.4 | fast path |
| Bevel gear | 69,604 | 12 | 21.212 | 89.0 | 17,711.8 | 0 | 1,605.4 | probe run under load; clean complex-CAD run 12.1 s |
| Plate holes | 1,600 | 13 | 0.578 | 2.4 | 330.7 | 0 | 167.0 | fast path |
| Mixed boolean | 3,098 | 10 | 1.062 | 5.9 | 448.3 | 0 | 357.7 | fast path |
| Scan sphere (proxy) | 4,000 | 3,946 | 6.250 | 5.3 | 3,783.5 | 0 | 300.5 | scan proxy, not the 382k scan |
| Wavy 500k | 152,460 | 4 | **234.296** | 162.8 | **191,268.6** | 0 | 17,319.0 | larger freeform stress case |

## What this says

1. **Wavy is the dominant single-model cost.** 101.7 s of the 116.0 s is
   recognition; the judge is 10.3 s. The larger 152k-triangle wavy is 234.3 s,
   with 191.3 s in recognition. This is the largest kernel-bound target.
2. **Bracket is the clearest code-level win — now shipped.** General
   recognition cost 40.4 s before the 12.8 s blend candidate. The first
   blend-first gate now skips the general pass: **14.4–14.8 s**, 44 faces,
   judge passing. The gate is a measured triangle-count/fill proxy; refine it
   with a dihedral/small-strip signature.
3. **Scan performance is still unmeasured at the required size.** The tracked
   fixtures do not include the 382k-triangle scan; the 4k-triangle
   `scan-noisy-sphere` proxy takes 6.25 s and produces 3,946 faces. The owner's
   scan file is needed before M2 can claim a real baseline.
4. **Bevel is slower than the README's 13 s** on this measurement (21.2 s,
   17.7 s recognition). Reconcile the fixture/build before using the README
   number as a baseline; it may be a different model or an older build.
5. **Fast paths are healthy.** The dense million-triangle box is 2.17 s, cam
   8.9 s, tube 2.4 s, plate 0.58 s and mixed boolean 1.06 s.

## After the first optimization

The first M4 gate was implemented after this baseline:

| Bracket | Before | After |
|---|---:|---:|
| Total | 55.4 s | **14.4–14.8 s** |
| General recognition | 40.4 s | 0 (skipped) |
| Blend candidate | 12.8 s | 12.8 s |
| Faces / judge | 44 / pass | 44 / pass |

The gate selects the bracket on the tracked fixtures and rejects the tube,
cam, bevel, plate, mixed, wavy and scan cases. The browser suite is 17/17 and
the complex-CAD suite is 9/9. The next step is a semantic gate, not a wider
triangle-count heuristic.

## Caveats

- The probe report does not carry the judge block; the browser acceptance
  suite verifies judge and STEP read-back separately.
- `elapsed` includes Wasm startup, while `total` does not. Use `total` for
  engine comparisons and `elapsed` for user-visible time.
- One run per fixture. M1 should repeat the three slow cases at least three
  times and record p50/p95 before committing a target.
- The 382k scan and the owner's other problem files are not in the repository;
  they must stay out of the repo and be supplied for a local benchmark.
