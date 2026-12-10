# Licence and origins of the browser build

This repository is the **browser-only** build of **STL2STEP Browser**, derived
from the original **Mesh Mix-S2C** project. As a whole it is licensed under the
GNU Affero General Public License, version 3 (the text is in `LICENSE`). If you
give it, or a changed version of it, to anyone, or let others use a changed
version over a network, you must offer them its complete source under the same
licence.

The browser converter is the Rust engine in `rust/mesh-mix-engine/`, compiled
to WebAssembly, and the browser UI and GPU preview in `web/` and
`rust/mesh-mix-gpu/`. It is built on [`ogeom`](https://github.com/gilbertorconde/ogeom-rs),
a pure-Rust B-rep kernel licensed LGPL-2.1-only as a derivative work of Open
CASCADE Technology. The full dependency and licence list is in
`THIRD_PARTY_NOTICES.md`.

The native Python/OCP engine, the desktop apps and the merged stl2curves
sources are **not part of this repository**. The comparison images in
`docs/images/` come from the original Mesh Mix-S2C build and are used only in
the README gallery.

Copyright © 2026 Tuna-The-First, Duvdivan and Claude (Anthropic's AI
assistant).
