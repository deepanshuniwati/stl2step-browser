"""The rustc target triple used for browser WebAssembly builds.

Rust has no shorter alias for this target: the browser target is the
architecture (``wasm32``), a vendor slot and an operating-system slot. This
module is the single place that spells the full triple required by
``rustup`` and ``cargo``; the user-facing READMEs and the build commands call
it the standard browser WebAssembly target.
"""

WASM_TARGET = "wasm32-unknown-unknown"
