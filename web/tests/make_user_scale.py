"""A curved model at the scale of the reported 2,477-triangle file."""

from pathlib import Path

import trimesh

mesh = trimesh.creation.torus(12, 4, major_sections=32, minor_sections=40)
assert len(mesh.faces) == 2560, len(mesh.faces)
Path("output/playwright").mkdir(parents=True, exist_ok=True)
mesh.export("output/playwright/torus-2560.stl")
print(f"2,560 triangles: {Path('output/playwright/torus-2560.stl').stat().st_size} bytes")
