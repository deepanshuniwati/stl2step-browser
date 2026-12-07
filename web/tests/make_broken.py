"""Make broken block fixtures for the Rust mesh-repair tests."""

import random
import re
from pathlib import Path

import trimesh

source = Path("web/samples/block.stl").read_text()
facet_start = source.index(" facet normal")
facet_end = source.index(" endfacet", facet_start) + len(" endfacet")
first_facet = source[facet_start:facet_end]

Path("output/playwright/open.stl").write_text(source[:facet_start] + source[facet_end:])
Path("output/playwright/duplicate.stl").write_text(
    source[:source.rindex("endsolid")] + first_facet + "\nendsolid block\n"
)
Path("output/playwright/degenerate.stl").write_text(
    source[:source.rindex("endsolid")]
    + """
facet normal 0 0 0
outer loop
vertex 0 0 0
vertex 0 0 0
vertex 0 0 0
endloop
endfacet
endsolid block
"""
)

# A triangle soup: every triangle has its own vertices, jittered, so the
# original solid has dozens of open border edges and tiny cracks.
random.seed(7)
shattered = []
vertical = re.compile(r"vertex\s+([-0-9.]+)\s+([-0-9.]+)\s+([-0-9.]+)")
for facet in re.findall(r"facet normal[\s\S]*?endfacet", source):
    def jitter(match):
        values = [float(value) + random.uniform(-0.0008, 0.0008) for value in match.groups()]
        return "vertex " + " ".join(f"{value:.9f}" for value in values)
    shattered.append(vertical.sub(jitter, facet))
Path("output/playwright/shattered.stl").write_text(
    "solid shattered\n" + "\n".join(shattered) + "\nendsolid shattered\n"
)

# One triangle hanging off an edge of the block: a non-manifold fin.
fin = """
 facet normal 0 1 0
  outer loop
   vertex 0 0 0
   vertex 40 30 0
   vertex 20 20 25
  endloop
 endfacet
"""
Path("output/playwright/fin.stl").write_text(
    source[:source.rindex("endsolid")] + fin + "endsolid fin\n"
)

# A T-junction: one side of an edge is split at its midpoint and the other
# side is not. The surface is geometrically closed but topologically open.
base = trimesh.load("web/samples/block.stl", process=True)
assert len(base.vertices) == 8, len(base.vertices)
vertices = base.vertices.tolist()
faces = base.faces.tolist()
a, b, c = faces[0]
middle = len(vertices)
vertices.append((base.vertices[a] + base.vertices[b]) / 2)
faces[0] = [a, middle, c]
faces.append([middle, b, c])
trimesh.Trimesh(vertices, faces, process=False).export("output/playwright/tjunction.stl")

a = trimesh.creation.box(extents=(20, 20, 20))
b = trimesh.creation.box(extents=(20, 20, 20))
b.apply_translation((10, 10, 10))
trimesh.util.concatenate([a, b]).export("output/playwright/selfint.stl")
print("wrote open, duplicate, degenerate, shattered, fin, tjunction, selfint")
