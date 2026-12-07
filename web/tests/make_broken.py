"""Make broken block fixtures for the Rust mesh-repair tests."""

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

a = trimesh.creation.box(extents=(20, 20, 20))
b = trimesh.creation.box(extents=(20, 20, 20))
b.apply_translation((10, 10, 10))
trimesh.util.concatenate([a, b]).export("output/playwright/selfint.stl")
print("wrote open, duplicate, degenerate, selfint")
