"""Generate single-primitive fixtures for the fast-shape detectors."""

from pathlib import Path

import numpy as np
import trimesh

OUT = Path("output/playwright")
OUT.mkdir(parents=True, exist_ok=True)

shapes = {
    "box-primitive": trimesh.creation.box(extents=(40, 30, 20)),
    "cylinder-primitive": trimesh.creation.cylinder(radius=10, height=20, sections=64),
    "cone-primitive": trimesh.creation.cone(radius=10, height=20, sections=64),
    "torus-primitive": trimesh.creation.torus(12, 4, major_sections=64, minor_sections=32),
}

rotation = trimesh.transformations.rotation_matrix(0.6, [1, 2, 3])
translation = trimesh.transformations.translation_matrix([7, -4, 3])
transform = translation @ rotation

for name, mesh in shapes.items():
    mesh.export(OUT / f"{name}.stl")
    rotated = mesh.copy()
    rotated.apply_transform(transform)
    rotated.export(OUT / f"{name}-rotated.stl")
    print(name, len(mesh.faces))
