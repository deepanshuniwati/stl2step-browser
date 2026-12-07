"""Generate an L-shaped extrusion and a stepped surface of revolution."""

import math
from pathlib import Path

from OCP.BRepBuilderAPI import (
    BRepBuilderAPI_MakeFace,
    BRepBuilderAPI_MakePolygon,
    BRepBuilderAPI_Transform,
)
from OCP.BRepMesh import BRepMesh_IncrementalMesh
from OCP.BRepPrimAPI import BRepPrimAPI_MakePrism, BRepPrimAPI_MakeRevol
from OCP.StlAPI import StlAPI_Writer
from OCP.gp import gp_Ax1, gp_Dir, gp_Pnt, gp_Trsf, gp_Vec

OUT = Path("output/playwright")
OUT.mkdir(parents=True, exist_ok=True)


def wire(points):
    builder = BRepBuilderAPI_MakePolygon()
    for point in points:
        builder.Add(point)
    builder.Close()
    return builder.Wire()


def export(shape, name, rotated=False):
    if rotated:
        transform = gp_Trsf()
        transform.SetRotation(gp_Ax1(gp_Pnt(0, 0, 0), gp_Dir(1, 2, 3)), 0.6)
        transform.SetTranslationPart(gp_Vec(7, -4, 3))
        shape = BRepBuilderAPI_Transform(shape, transform, True).Shape()
    BRepMesh_IncrementalMesh(shape, 0.08, False, 0.2, False).Perform()
    writer = StlAPI_Writer()
    writer.ASCIIMode = False
    assert writer.Write(shape, str(OUT / f"{name}.stl"))


# L-shaped prism: extrusion along +Z.
l_profile = [(0, 0), (20, 0), (20, 6), (8, 6), (8, 14), (0, 14)]
l_wire = wire([gp_Pnt(x, y, 0) for x, y in l_profile])
l_face = BRepBuilderAPI_MakeFace(l_wire).Face()
l_solid = BRepPrimAPI_MakePrism(l_face, gp_Vec(0, 0, 10)).Shape()
export(l_solid, "extrusion-l")
export(l_solid, "extrusion-l-rotated", rotated=True)

# Stepped solid of revolution about Z: profile is (radius, height).
profile = [(0, 0), (10, 0), (10, 4), (6, 4), (6, 8), (0, 8)]
profile_wire = wire([gp_Pnt(r, 0, z) for r, z in profile])
profile_face = BRepBuilderAPI_MakeFace(profile_wire).Face()
revolution = BRepPrimAPI_MakeRevol(
    profile_face,
    gp_Ax1(gp_Pnt(0, 0, 0), gp_Dir(0, 0, 1)),
    2 * math.pi,
    True,
).Shape()
export(revolution, "revolution-stepped")
export(revolution, "revolution-stepped-rotated", rotated=True)
print("wrote extrusion and revolution fixtures")
