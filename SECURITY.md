# Security policy

## Supported version

Security fixes are applied to the `main` branch and the current browser build.
Older commits and unpublished branches are not supported.

## Reporting a vulnerability

Please report security issues **privately** through GitHub's private
vulnerability reporting:

<https://github.com/deepanshuniwati/stl2step-browser/security/advisories/new>

Do **not** open a public issue for a vulnerability before a fix is available.
Include the affected URL or file, reproduction steps, browser/OS versions and
any relevant logs. If the report involves a malicious STL, attach a minimal
file or describe how to make one; do not include personal data.

## Scope

This repository is the **browser-only** build. It consists of:

- the Rust/WASM engine in `rust/mesh-mix-engine/`;
- the WebGPU preview in `rust/mesh-mix-gpu/`;
- the static UI in `web/`;
- the GitHub Actions build/deploy workflow.

The app runs entirely in the browser. STL files are read locally and are not
uploaded to a server. There is no backend, database, account system or secret
stored in this repository.

In scope:

- cross-site scripting or DOM injection in the UI;
- a vulnerability in the WASM engine reachable from an untrusted STL;
- path traversal or unsafe file handling in the local Rust server
  (`rust/mesh-mix-engine/src/bin/serve.rs`);
- leaked credentials or tokens in the repository;
- a compromised or over-privileged GitHub Actions workflow;
- a known vulnerability in a shipped Rust/npm dependency.

Out of scope:

- browser or operating-system vulnerabilities;
- denial of service caused by intentionally oversized or adversarial local
  files beyond the documented 60 MB limit (about 1.2 million binary triangles);
  the conversion is client-side, the worker can be cancelled, and large
  closed meshes are decimated and judged before export;
- reports that only affect the retired native/desktop product;
- social engineering or physical access.

## Current protections

- Strict Content Security Policy in `web/index.html`; no inline scripts, no
  external scripts, no `innerHTML` or `eval` in the UI.
- A frame guard for hosts that cannot set `frame-ancestors` headers.
- Static hosting only; no server-side conversion or file upload.
- A topology guard recognises large closed meshes (500,000+ triangles):
  genus ≥2 meshes decimate immediately, genus 0/1 meshes after the cheap
  exact detectors fail to match. The 12,000-triangle faceted result is
  judged against the original mesh before export.
- The local server binds to `127.0.0.1`, rejects non-local `Host` headers,
  blocks directory listings and confines resolved paths to the repository.
- GitHub Actions use least-privilege permissions, pinned action commits and
  `persist-credentials: false`.
- Rust and npm dependencies are pinned in lockfiles and audited with
  `cargo audit` and `npm audit` in CI.
- CodeQL is configured to scan the JavaScript UI on pushes, pull requests
  and weekly. Code scanning requires GitHub Advanced Security on a private
  repository, so the job skips until the repository is public or the feature
  is enabled.

GitHub Pages cannot set arbitrary HTTP security headers. The repository uses
a meta CSP and a frame guard; if you need full header control
(`X-Frame-Options`, `X-Content-Type-Options`, COOP/COEP), serve the same
static files behind a proxy or a host that supports custom headers.
