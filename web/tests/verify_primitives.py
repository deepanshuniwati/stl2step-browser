"""Independently check the exact primitive fast paths with native OCP."""

import math
import sys

from OCP.Bnd import Bnd_Box
from OCP.BRepAdaptor import BRepAdaptor_Surface
from OCP.BRepBndLib import BRepBndLib
from OCP.BRepCheck import BRepCheck_Analyzer
from OCP.BRepGProp import BRepGProp
from OCP.GeomAbs import GeomAbs_Cone, GeomAbs_Cylinder, GeomAbs_Plane, GeomAbs_Torus
from OCP.GProp import GProp_GProps
from OCP.IFSelect import IFSelect_RetDone
from OCP.STEPControl import STEPControl_Reader
from OCP.TopAbs import TopAbs_FACE, TopAbs_SOLID
from OCP.TopExp import TopExp_Explorer
from OCP.TopoDS import TopoDS

CASES = {
    "box": (6, {GeomAbs_Plane: 6}, 24000.0, (40.0, 30.0, 20.0)),
    "cylinder": (3, {GeomAbs_Plane: 2, GeomAbs_Cylinder: 1}, math.pi * 100 * 20, (20.0, 20.0, 20.0)),
    "cone": (2, {GeomAbs_Plane: 1, GeomAbs_Cone: 1}, math.pi * 100 * 20 / 3, (20.0, 20.0, 20.0)),
    "torus": (1, {GeomAbs_Torus: 1}, 2 * math.pi**2 * 12 * 4**2, (32.0, 32.0, 8.0)),
}


def subshapes(shape, kind):
    explorer = TopExp_Explorer(shape, kind)
    while explorer.More():
        yield explorer.Current()
        explorer.Next()


def verify(path, kind):
    expected_count, expected_types, expected_volume, expected_spans = CASES[kind]
    reader = STEPControl_Reader()
    assert reader.ReadFile(str(path)) == IFSelect_RetDone
    assert reader.TransferRoots() == 1
    shape = reader.OneShape()
    assert len(list(subshapes(shape, TopAbs_SOLID))) == 1
    assert BRepCheck_Analyzer(shape).IsValid()

    faces = list(subshapes(shape, TopAbs_FACE))
    assert len(faces) == expected_count, len(faces)
    kinds = {}
    for face in faces:
        kind_name = BRepAdaptor_Surface(TopoDS.Face(face)).GetType()
        kinds[kind_name] = kinds.get(kind_name, 0) + 1
    assert kinds == expected_types, kinds

    bounds = Bnd_Box()
    BRepBndLib.AddOptimal_s(shape, bounds, False, False)
    spans = tuple(high - low for low, high in zip(bounds.CornerMin().Coord(), bounds.CornerMax().Coord()))
    if "rotated" not in str(path):
        assert all(math.isclose(a, b, abs_tol=1e-3) for a, b in zip(spans, expected_spans)), spans

    props = GProp_GProps()
    BRepGProp.VolumeProperties_s(shape, props)
    mass = props.Mass()
    assert math.isclose(mass, expected_volume, rel_tol=2e-5), mass
    print(f"{path}: valid {kind}, {len(faces)} faces {kinds}, spans {spans}, {mass:.6f} mm^3")


if __name__ == "__main__":
    verify(sys.argv[1], sys.argv[2])
