"""Make a noisy sphere fixture from a clean sphere STL.

    python web/tests/make_noisy_scan.py tests/models/cad_sphere.stl output/playwright/scan-noisy-sphere.stl

The clean sphere's STEP (`mm-convert` on the input) is then judged against
the noisy STL; both judges must pick `mesh_kind: scan` and pass.
"""

import argparse

import numpy as np
import trimesh


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("input")
    parser.add_argument("output")
    parser.add_argument("--noise", type=float, default=0.05)
    parser.add_argument("--seed", type=int, default=11)
    args = parser.parse_args()

    mesh = trimesh.load(args.input, force="mesh", process=False)
    mesh.merge_vertices()
    vertices = np.asarray(mesh.vertices, dtype=float)
    rng = np.random.default_rng(args.seed)
    mesh.vertices = vertices + rng.normal(0, args.noise, size=vertices.shape)
    mesh.export(args.output)
    print(f"wrote {args.output} ({len(mesh.vertices)} vertices, {len(mesh.faces)} triangles)")


if __name__ == "__main__":
    main()
