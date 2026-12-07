"""Independently check the Rust/WASM analytic STEP results with native OCP.

The Rust kernel recognises exact surfaces, so its volume is the analytic
volume, not the faceted STL's signed volume.  These expectations therefore use
the closed-form values from the fixture code.
"""

import math
import sys

import numpy as np
from OCP.Bnd import Bnd_Box
from OCP.BRepAdaptor import BRepAdaptor_Surface
from OCP.BRepBndLib import BRepBndLib
from OCP.BRepCheck import BRepCheck_Analyzer
from OCP.BRepGProp import BRepGProp
from OCP.GProp import GProp_GProps
from OCP.GeomAbs import GeomAbs_Cone, GeomAbs_Plane, GeomAbs_Sphere, GeomAbs_Torus
from OCP.IFSelect import IFSelect_RetDone
from OCP.STEPControl import STEPControl_Reader
from OCP.TopAbs import TopAbs_FACE, TopAbs_SOLID
from OCP.TopExp import TopExp_Explorer
from OCP.TopoDS import TopoDS

EXPECTED = {
    # name: (valid solids, face kinds, spans, analytic volume)
    "cone": (3, {GeomAbs_Plane: 2, GeomAbs_Cone: 1}, (16, 16, 12), 1218.937937269286),
    "torus": (1, {GeomAbs_Torus: 1}, (32, 32, 8), 3789.928076032891),
    "sphere": (1, {GeomAbs_Sphere: 1}, (20, 20, 20), 4188.790204786391),
}


def verify(path, name):
    expected_solids, expected_kinds, expected_spans, expected_volume = EXPECTED[name]
    reader = STEPControl_Reader()
    assert reader.ReadFile(str(path)) == IFSelect_RetDone
    assert reader.TransferRoots() == 1
    shape = reader.OneShape()
    assert BRepCheck_Analyzer(shape).IsValid()
    solids = TopExp_Explorer(shape, TopAbs_SOLID)
    assert solids.More()
    solids.Next()
    assert not solids.More()

    counts = {}
    faces = TopExp_Explorer(shape, TopAbs_FACE)
    while faces.More():
        kind = BRepAdaptor_Surface(TopoDS.Face(faces.Current())).GetType()
        counts[kind] = counts.get(kind, 0) + 1
        faces.Next()
    for kind, count in expected_kinds.items():
        assert counts.get(kind, 0) == count, (counts, expected_kinds)
    assert sum(counts.values()) == expected_solids

    bounds = Bnd_Box()
    BRepBndLib.AddOptimal_s(shape, bounds, False, False)
    spans = tuple(hi - lo for lo, hi in zip(bounds.CornerMin().Coord(), bounds.CornerMax().Coord()))
    assert all(math.isclose(a, b, abs_tol=0.001) for a, b in zip(spans, expected_spans)), spans

    properties = GProp_GProps()
    BRepGProp.VolumeProperties_s(shape, properties)
    mass = properties.Mass()
    assert math.isclose(mass, expected_volume, rel_tol=1e-5), (mass, expected_volume)
    print(f"{path}: valid solid, {sum(counts.values())} faces {counts}, spans {spans}, {mass:.6f} mm^3")


if __name__ == "__main__":
    verify(sys.argv[1], sys.argv[2])
