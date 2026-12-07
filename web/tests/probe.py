"""Probe the browser CAD contract: BREP round trip, face identity, triangulation.

Run through worker.js with {"type": "smoke", "script": "tests/probe.py"}.
"""

import json

import numpy as np
import OCP
from OCP.BinTools import BinTools
from OCP.BRep import BRep_Tool
from OCP.BRepAlgoAPI import BRepAlgoAPI_Cut, BRepAlgoAPI_Fuse
from OCP.BRepCheck import BRepCheck_Status, BRepCheck_Wire
from OCP.BRepMesh import BRepMesh_IncrementalMesh
from OCP.BRepPrimAPI import BRepPrimAPI_MakeCylinder
from OCP.IMeshTools import IMeshTools_Parameters
from OCP.TopAbs import TopAbs_EDGE, TopAbs_FACE, TopAbs_WIRE
from OCP.TopExp import TopExp_Explorer
from OCP.TopLoc import TopLoc_Location
from OCP.TopoDS import TopoDS, TopoDS_Edge, TopoDS_Shape
from OCP.gp import gp_Ax2, gp_Dir, gp_Pnt


def cylinder(radius, height, z=0):
    return BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(0, 0, z), gp_Dir(0, 0, 1)), radius, height).Shape()


def faces(shape):
    out, ex = [], TopExp_Explorer(shape, TopAbs_FACE)
    while ex.More():
        out.append(TopoDS.Face(ex.Current()))
        ex.Next()
    return out


def face_signature(face):
    """A stable identity for a face that survives a BREP round trip."""
    from OCP.BRepGProp import BRepGProp
    from OCP.GProp import GProp_GProps

    props = GProp_GProps()
    BRepGProp.SurfaceProperties_s(face, props)
    n, ex = 0, TopExp_Explorer(face, TopAbs_EDGE)
    while ex.More():
        n += 1
        ex.Next()
    return n, round(float(props.Mass()), 6)


def mesh_all(shape, deflection, control=True):
    if control:
        BRepMesh_IncrementalMesh(shape, deflection, False, 0.2, False)
        return
    p = IMeshTools_Parameters()
    p.Deflection, p.Relative, p.Angle, p.InParallel = deflection, False, 0.2, False
    p.ControlSurfaceDeflection = False
    BRepMesh_IncrementalMesh(shape, p)


def triangles(shape):
    out = []
    for face in faces(shape):
        loc = TopLoc_Location()
        tri = BRep_Tool.Triangulation_s(face, loc)
        if tri is None:
            out.append(None)
            continue
        P = np.array([tri.Node(i).Transformed(loc.Transformation()).Coord() for i in range(1, tri.NbNodes() + 1)])
        T = np.array([tri.Triangle(i).Get() for i in range(1, tri.NbTriangles() + 1)]).reshape(-1, 3) - 1
        out.append((P, T))
    return out


out = {}
blank = BRepAlgoAPI_Fuse(cylinder(17, 4), cylinder(12, 8, 4)).Shape()
part = BRepAlgoAPI_Cut(blank, cylinder(5, 14, -1)).Shape()
before = [face_signature(f) for f in faces(part)]
out["faces"] = len(before)

BinTools.Write_s(part, "/probe.bin")
read = TopoDS_Shape()
BinTools.Read_s(read, "/probe.bin")
after = [face_signature(f) for f in faces(read)]
out["brep_round_trip"] = {"faces_before": len(before), "faces_after": len(after), "same_signatures": before == after}

mesh_all(part, 0.05)
mesh_all(read, 0.05)
a = triangles(part)
b = triangles(read)
same = all(x is not None and y is not None and np.array_equal(x[1], y[1]) for x, y in zip(a, b))
out["triangulation"] = {
    "transferred": all(x is not None for x in a),
    "per_face_counts": [len(x[1]) for x in a if x is not None],
    "same_after_round_trip": same,
    "float64": all(x[0].dtype == np.float64 for x in a if x is not None),
}
pts, tri = next(x for x in a if x is not None)
out["max_node_deviation"] = float(np.max(np.abs(np.linalg.norm(pts[:, :2], axis=1) - 17.0))) if len(pts) else None

# Transformed far from the origin: does the mesher and round trip keep the tolerance?
from OCP.gp import gp_Trsf, gp_Vec
from OCP.TopLoc import TopLoc_Location
from OCP.BRepBuilderAPI import BRepBuilderAPI_Transform

trsf = gp_Trsf()
trsf.SetTranslation(gp_Vec(1e6, -1e6, 1e6))
moved = BRepBuilderAPI_Transform(part, trsf, True).Shape()
BinTools.Write_s(moved, "/probe-moved.bin")
moved_read = TopoDS_Shape()
BinTools.Read_s(moved_read, "/probe-moved.bin")
mesh_all(moved_read, 0.05)
m = triangles(moved_read)
out["translated"] = {
    "faces": sum(1 for x in m if x is not None),
    "same_counts": [len(x[1]) for x in m if x is not None] == [len(x[1]) for x in a if x is not None],
}

# ControlSurfaceDeflection off must finish and still return triangles.
mesh_all(read, 0.05, control=False)
out["control_off"] = all(x is not None for x in triangles(read))

# The wire self-intersection call the engine guards.
wire_hits = []
for face in faces(read):
    ex = TopExp_Explorer(face, TopAbs_WIRE)
    while ex.More():
        wire = TopoDS.Wire(ex.Current())
        e1, e2 = TopoDS_Edge(), TopoDS_Edge()
        ok = BRepCheck_Wire(wire).SelfIntersect(TopoDS.Face(face), e1, e2, False) == BRepCheck_Status.BRepCheck_NoError
        wire_hits.append(bool(ok))
        ex.Next()
out["wire_check"] = {"wires": len(wire_hits), "no_error": all(wire_hits)}

f"PROBE {json.dumps(out, sort_keys=True)}"
