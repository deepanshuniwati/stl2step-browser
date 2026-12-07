"""Generate and verify curved shapes beyond the plane/cylinder revolved class.

These exercise the browser's universal faceted fallback: a torus, a sphere, a
cone frustum and a wavy revolved freeform wall.  The verifier accepts the STEP
by its mesh volume and extents; it does not require analytic surface types.
"""

import math
import sys

import numpy as np
from OCP.BRepBuilderAPI import BRepBuilderAPI_MakeFace, BRepBuilderAPI_MakePolygon
from OCP.BRepCheck import BRepCheck_Analyzer
from OCP.BRepGProp import BRepGProp
from OCP.BRepMesh import BRepMesh_IncrementalMesh
from OCP.BRepPrimAPI import BRepPrimAPI_MakeCone, BRepPrimAPI_MakeRevol, BRepPrimAPI_MakeSphere, BRepPrimAPI_MakeTorus
from OCP.GProp import GProp_GProps
from OCP.IFSelect import IFSelect_RetDone
from OCP.STEPControl import STEPControl_Reader
from OCP.StlAPI import StlAPI_Writer
from OCP.TopAbs import TopAbs_FACE, TopAbs_SOLID
from OCP.TopExp import TopExp_Explorer
from OCP.gp import gp_Ax1, gp_Ax2, gp_Dir, gp_Pnt

sys.path.insert(0, "engine")
from mmm import meshio


def torus():
    return BRepPrimAPI_MakeTorus(gp_Ax2(gp_Pnt(0, 0, 0), gp_Dir(0, 0, 1)), 12, 4).Shape()


def sphere():
    return BRepPrimAPI_MakeSphere(10).Shape()


def cone():
    return BRepPrimAPI_MakeCone(gp_Ax2(gp_Pnt(0, 0, 0), gp_Dir(0, 0, 1)), 8, 3, 12).Shape()


def wavy():
    points = []
    for k in range(121):
        z = 12 * k / 120
        r = 10 + 1.5 * math.sin(2 * math.pi * z / 6)
        points.append(gp_Pnt(r, 0, z))
    points.append(gp_Pnt(3, 0, 12))
    for k in range(120, -1, -1):
        points.append(gp_Pnt(3, 0, 12 * k / 120))
    wire = BRepBuilderAPI_MakePolygon()
    for p in points:
        wire.Add(p)
    wire.Close()
    face = BRepBuilderAPI_MakeFace(wire.Wire()).Face()
    return BRepPrimAPI_MakeRevol(face, gp_Ax1(gp_Pnt(0, 0, 0), gp_Dir(0, 0, 1)), 2 * math.pi, True).Shape()


SHAPES = {"torus": torus, "sphere": sphere, "cone": cone, "wavy": wavy}


def make(name, path):
    shape = SHAPES[name]()
    BRepMesh_IncrementalMesh(shape, 0.045, False, 0.12, False).Perform()
    writer = StlAPI_Writer()
    writer.ASCIIMode = False
    assert writer.Write(shape, path)


def verify(path, stl_path):
    reader = STEPControl_Reader()
    assert reader.ReadFile(path) == IFSelect_RetDone
    assert reader.TransferRoots() == 1
    shape = reader.OneShape()
    assert BRepCheck_Analyzer(shape).IsValid()
    solids = TopExp_Explorer(shape, TopAbs_SOLID)
    assert solids.More()
    solids.Next()
    assert not solids.More()

    faces = TopExp_Explorer(shape, TopAbs_FACE)
    count = 0
    while faces.More():
        count += 1
        faces.Next()

    properties = GProp_GProps()
    BRepGProp.VolumeProperties_s(shape, properties)
    volume = properties.Mass()
    stl = meshio.read_stl(stl_path)
    V, F = meshio.triangles_to_indexed(stl)
    mesh_volume = abs(meshio.signed_volume(V, F))
    spans = np.ptp(V, axis=0)
    assert math.isclose(volume, mesh_volume, rel_tol=2e-5, abs_tol=1e-4), (volume, mesh_volume)
    print(f"{path}: valid solid, {count:,} faces, {volume:.6f} mm^3 "
          f"(STL {mesh_volume:.6f}), spans {tuple(spans)}")


if __name__ == "__main__":
    command, arg = sys.argv[1], sys.argv[2]
    if command == "make":
        make(arg, sys.argv[3])
    elif command == "verify":
        verify(arg, sys.argv[3])
    else:
        raise SystemExit("make <name> <path> | verify <step> <stl>")
