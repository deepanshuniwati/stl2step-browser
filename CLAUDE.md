# Working on the Mesh Mix-S2C browser build

Instructions for every coding session on this project, from its owner.

## Find the real problem before fixing it

- Spending some extra time and credits making sure you know what the problem
  actually is beats spending a lot more building something that doesn't work
  or is pointless because the problem was something else.
- Before a major change, confirm the cause with evidence: reproduce it,
  measure it, and look at the actual spot (the worst point, the failing face,
  the log line). Don't build on a guess.
- Check your measuring tools before you trust them. A checker, test or
  benchmark can be wrong too: spot-check its numbers against an independent
  method (an exact or brute-force calculation, another library, the saved
  file read back) before tuning the engine on them.
- Every so often, and always before a big change, step back and ask whether
  this is the best way to do it, not just the next patch.
- Different kinds of models need different rules (clean CAD exports, coarse
  exports such as OpenSCAD, noisy scans, organic or sculpted models). Tune
  each one on its own data instead of one rule for everything.
- Plans put a check step before every big change: measure first (read-only
  experiments on cases with known answers), then build only what the data
  shows is needed, then measure again against the previous results.
- At each checkpoint, report the results and keep going, unless something is
  wrong or urgent, or a decision is the owner's to make: then stop, ask, and
  wait for the answer.

## How the engine checks its work

- The browser engine validates the result against the mesh in both
  directions (`rust/mesh-mix-engine/src/fidelity.rs`). Run the fast judge
  first; when certainty is low, run the finer second check.
- Each kind of mesh (clean, coarse, scan) has its own rules, selected by
  measurements of the mesh itself, never by guesses.
- When the CAD result does not follow the mesh, the exact faceted build is
  tried and kept only if it checks out. Tell the user at every stage what is
  happening (a second check, another method being tried), so they know why a
  file takes longer.
- A written STEP is read back and checked before it is accepted.

## Verify before saying it works

- Compare against the previous build on the whole browser acceptance suite
  (`web/tests/prepare_fixtures.py` prepares the tracked fixtures), not just
  the file that prompted the change: face count, volume, validity, judge and
  time.
- Look at results the way the owner will (the STEP read back, rendered, the
  browser report), and include the owner's own problem files.
- Don't call something fixed until it was measured and checked.

## Ask first

- Ask before anything the owner might want to know about, disagree with or
  revise, including design choices made along the way.
- Ask before merging into main or publishing a release.
- Never push empty commits. Don't add the owner's own model files to the
  repository; the tracked files under `web/tests/fixtures/` are generated
  test fixtures, not user models.

## Checks

- Rust tests:
  `cargo test --release --manifest-path rust/mesh-mix-engine/Cargo.toml`
- Format:
  `cargo fmt --manifest-path rust/mesh-mix-engine/Cargo.toml -- --check`
- Install pinned build/test tools:
  `npm ci`
- Audit tools:
  `npm audit --audit-level=high`
- Build the browser Wasm:
  `python web/build_rust.py`
- Prepare fixtures:
  `python web/tests/prepare_fixtures.py`
- Browser acceptance:
  `python web/serve.py`
  then run the tests in `web/tests/browser-*.js` with the Playwright CLI
  (see `web/README.md`).
- Rust dependency audit:
  `cargo audit --file rust/mesh-mix-engine/Cargo.lock`
  and the same for `rust/mesh-mix-gpu/Cargo.lock`.
- CI (`.github/workflows/web.yml`) builds the Wasm, audits dependencies,
  runs the Rust and core browser tests, and deploys to GitHub Pages.
