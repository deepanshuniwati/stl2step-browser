"""Independently check the two downloaded fixtures with native OpenCascade."""

import math
from pathlib import Path
import sys

import OCP
from OCP.BRep import BRep_Tool
from OCP.BRepAdaptor import BRepAdaptor_Surface
from OCP.BRepCheck import BRepCheck_Analyzer
from OCP.BRepGProp import BRepGProp
from OCP.GeomAbs import GeomAbs_Plane
from OCP.GProp import GProp_GProps
from OCP.IFSelect import IFSelect_RetDone
from OCP.STEPControl import STEPControl_Reader
from OCP.TopAbs import TopAbs_FACE, TopAbs_SHELL, TopAbs_SOLID, TopAbs_VERTEX
from OCP.TopExp import TopExp_Explorer
from OCP.TopoDS import TopoDS

BLOCK = ((0, 0, 0), (40, 30, 20), 24_000)
FIXTURES = {
    "block.step": BLOCK,
    "dense-block.step": BLOCK,
    "translated.step": ((3, -5, 7), (23, 10, 47), 12_000),
}


def subshapes(shape, kind):
    explorer = TopExp_Explorer(shape, kind)
    while explorer.More():
        yield explorer.Current()
        explorer.Next()


def verify(path, expected_min, expected_max, expected_volume):
    reader = STEPControl_Reader()
    assert reader.ReadFile(str(path)) == IFSelect_RetDone
    assert reader.TransferRoots() == 1
    shape = reader.OneShape()
    assert len(list(subshapes(shape, TopAbs_SOLID))) == 1
    assert len(list(subshapes(shape, TopAbs_SHELL))) == 1
    assert BRepCheck_Analyzer(shape).IsValid()

    faces = list(subshapes(shape, TopAbs_FACE))
    assert len(faces) == 6
    assert all(BRepAdaptor_Surface(TopoDS.Face(face)).GetType() == GeomAbs_Plane for face in faces)

    points = [BRep_Tool.Pnt_s(TopoDS.Vertex(v)).Coord() for v in subshapes(shape, TopAbs_VERTEX)]
    lo, hi = zip(*[(min(axis), max(axis)) for axis in zip(*points)])
    for actual, expected in zip(lo + hi, expected_min + expected_max):
        assert math.isclose(actual, expected, abs_tol=1e-5), (actual, expected)
    spans = tuple(high - low for low, high in zip(lo, hi))

    props = GProp_GProps()
    BRepGProp.VolumeProperties_s(shape, props)
    assert math.isclose(props.Mass(), expected_volume, rel_tol=1e-6, abs_tol=1e-6), props.Mass()
    print(f"{path.name}: one valid solid, six planes, spans {spans} mm, volume {props.Mass():.12g} mm^3")


if __name__ == "__main__":
    folder = Path(sys.argv[1])
    print(f"Native OCP {OCP.__version__}")
    for filename in sys.argv[2:] or ["block.step", "translated.step"]:
        verify(folder / filename, *FIXTURES[filename])
