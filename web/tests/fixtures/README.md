# Browser test fixtures

These are the generated meshes the browser acceptance tests use. They are
tracked so a fresh clone can run the tests without the native Python/OCP
engine, which is not part of this browser-only repository.

`python web/tests/prepare_fixtures.py` copies each `.stl` to the path the
tests expect (`output/playwright/…` or `tests/models/…`) and generates the
1M-triangle `dense-block.stl` with `make_dense_block.py`.

The complex CAD files (`tests/models/cad_*.stl`) were generated from exact
CAD shapes with OpenCASCADE by the original project's `tests/make_models.py`.
They are test data, not user models; the comparison renders in `docs/images`
belong to the original build and are used only in the README gallery.

The small primitives, repairs, curved shapes, sweeps and freeform fixtures
are generated or checked mesh samples used by the browser tests. The 1M block
is generated locally because it is 48 MB.
