"""Independently check repaired STEP files with native OpenCascade."""

import math
import sys

from OCP.Bnd import Bnd_Box
from OCP.BRepAdaptor import BRepAdaptor_Surface
from OCP.BRepBndLib import BRepBndLib
from OCP.BRepCheck import BRepCheck_Analyzer
from OCP.BRepGProp import BRepGProp
from OCP.GeomAbs import GeomAbs_Plane
from OCP.GProp import GProp_GProps
from OCP.IFSelect import IFSelect_RetDone
from OCP.STEPControl import STEPControl_Reader
from OCP.TopAbs import TopAbs_FACE, TopAbs_SOLID
from OCP.TopExp import TopExp_Explorer
from OCP.TopoDS import TopoDS

EXPECTED = {
    "open": (1, 6, (40, 30, 20), 24000),
    "duplicate": (1, 6, (40, 30, 20), 24000),
    "degenerate": (1, 6, (40, 30, 20), 24000),
    "shattered": (1, 6, (40.0001, 30.0011, 20.0015), 24000.081),
    "fin": (1, 6, (40, 30, 20), 24000),
    "tjunction": (1, 6, (40, 30, 20), 24000),
    "selfint": (1, 12, (30, 30, 30), 15000),
}


def verify(path, name):
    expected_solids, expected_faces, expected_spans, expected_volume = EXPECTED[name]
    reader = STEPControl_Reader()
    assert reader.ReadFile(str(path)) == IFSelect_RetDone
    assert reader.TransferRoots() == 1
    shape = reader.OneShape()
    assert BRepCheck_Analyzer(shape).IsValid()
    solids = TopExp_Explorer(shape, TopAbs_SOLID)
    assert solids.More()
    solids.Next()
    assert not solids.More()

    faces = 0
    explorer = TopExp_Explorer(shape, TopAbs_FACE)
    while explorer.More():
        assert BRepAdaptor_Surface(TopoDS.Face(explorer.Current())).GetType() == GeomAbs_Plane
        faces += 1
        explorer.Next()
    assert faces == expected_faces, faces

    bounds = Bnd_Box()
    BRepBndLib.AddOptimal_s(shape, bounds, False, False)
    spans = tuple(hi - lo for lo, hi in zip(bounds.CornerMin().Coord(), bounds.CornerMax().Coord()))
    assert all(math.isclose(a, b, abs_tol=0.002) for a, b in zip(spans, expected_spans)), spans
    properties = GProp_GProps()
    BRepGProp.VolumeProperties_s(shape, properties)
    mass = properties.Mass()
    assert math.isclose(mass, expected_volume, rel_tol=1e-4), mass
    print(f"{path}: valid solid, {faces} planes, spans {spans}, {mass:.6f} mm^3")


if __name__ == "__main__":
    verify(sys.argv[1], sys.argv[2])
