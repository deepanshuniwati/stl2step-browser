"""Generate or verify a dimension-varied, rotated and translated flanged bushing.

The revolved fixture keeps its design values here, in test code: a 13 mm
flange 3 mm high, a 9 mm body 7 mm high, and a 4 mm bore through both, with
its axis turned onto X and the part moved far from the origin.  A conversion
that assumes the original 5/12/17 mm bushing, the Z axis, or the origin fails
this check.
"""

import math
import sys

from OCP.Bnd import Bnd_Box
from OCP.BRepAdaptor import BRepAdaptor_Surface
from OCP.BRepAlgoAPI import BRepAlgoAPI_Cut, BRepAlgoAPI_Fuse
from OCP.BRepBndLib import BRepBndLib
from OCP.BRepBuilderAPI import BRepBuilderAPI_Transform
from OCP.BRepCheck import BRepCheck_Analyzer
from OCP.BRepGProp import BRepGProp
from OCP.BRepMesh import BRepMesh_IncrementalMesh
from OCP.BRepPrimAPI import BRepPrimAPI_MakeCylinder
from OCP.GeomAbs import GeomAbs_Cylinder, GeomAbs_Plane
from OCP.GProp import GProp_GProps
from OCP.IFSelect import IFSelect_RetDone
from OCP.STEPControl import STEPControl_Reader
from OCP.StlAPI import StlAPI_Writer
from OCP.TopAbs import TopAbs_FACE, TopAbs_SOLID
from OCP.TopExp import TopExp_Explorer
from OCP.TopoDS import TopoDS
from OCP.gp import gp_Ax1, gp_Ax2, gp_Dir, gp_Pnt, gp_Trsf, gp_Vec

FLANGE_RADIUS = 13.0
FLANGE_HEIGHT = 3.0
BODY_RADIUS = 9.0
BODY_HEIGHT = 7.0
BORE_RADIUS = 4.0
TOTAL_HEIGHT = FLANGE_HEIGHT + BODY_HEIGHT
SPANS = (TOTAL_HEIGHT, 2 * FLANGE_RADIUS, 2 * FLANGE_RADIUS)
VOLUME = math.pi * (FLANGE_RADIUS ** 2 * FLANGE_HEIGHT
                    + BODY_RADIUS ** 2 * BODY_HEIGHT
                    - BORE_RADIUS ** 2 * TOTAL_HEIGHT)
OFFSET = (500.0, -700.0, 900.0)


def cylinder(radius, height, z=0):
    axis = gp_Ax2(gp_Pnt(0, 0, z), gp_Dir(0, 0, 1))
    return BRepPrimAPI_MakeCylinder(axis, radius, height).Shape()


def part():
    blank = BRepAlgoAPI_Fuse(cylinder(FLANGE_RADIUS, FLANGE_HEIGHT),
                             cylinder(BODY_RADIUS, BODY_HEIGHT, FLANGE_HEIGHT)).Shape()
    shape = BRepAlgoAPI_Cut(blank, cylinder(BORE_RADIUS, TOTAL_HEIGHT + 2, -1)).Shape()
    trsf = gp_Trsf()
    trsf.SetRotation(gp_Ax1(gp_Pnt(0, 0, 0), gp_Dir(0, 1, 0)), math.pi / 2)
    trsf.SetTranslationPart(gp_Vec(*OFFSET))
    return BRepBuilderAPI_Transform(shape, trsf, True).Shape()


def make(path):
    shape = part()
    BRepMesh_IncrementalMesh(shape, 0.045, False, 0.12, False).Perform()
    writer = StlAPI_Writer()
    writer.ASCIIMode = False
    assert writer.Write(shape, path)


def verify(path):
    reader = STEPControl_Reader()
    assert reader.ReadFile(path) == IFSelect_RetDone
    assert reader.TransferRoots() == 1
    shape = reader.OneShape()
    assert BRepCheck_Analyzer(shape).IsValid()
    solids = TopExp_Explorer(shape, TopAbs_SOLID)
    assert solids.More()
    solids.Next()
    assert not solids.More()

    radii = []
    planes = 0
    faces = TopExp_Explorer(shape, TopAbs_FACE)
    while faces.More():
        surface = BRepAdaptor_Surface(TopoDS.Face(faces.Current()))
        kind = surface.GetType()
        if kind == GeomAbs_Cylinder:
            radii.append(surface.Cylinder().Radius())
        else:
            assert kind == GeomAbs_Plane
            planes += 1
        faces.Next()
    assert planes == 3 and len(radii) == 3, (planes, radii)
    assert all(math.isclose(a, b, abs_tol=0.001)
               for a, b in zip(sorted(radii), (BORE_RADIUS, BODY_RADIUS, FLANGE_RADIUS))), radii

    bounds = Bnd_Box()
    BRepBndLib.AddOptimal_s(shape, bounds, False, False)
    spans = tuple(hi - lo for lo, hi in zip(bounds.CornerMin().Coord(), bounds.CornerMax().Coord()))
    assert all(math.isclose(a, b, abs_tol=0.001) for a, b in zip(spans, SPANS)), spans
    properties = GProp_GProps()
    BRepGProp.VolumeProperties_s(shape, properties)
    mass = properties.Mass()
    # Binary STL stores float32; at the translated position the last digits of
    # the radius are quantised, so this fixture's volume is checked to 1e-5.
    # The untranslated bushing in flanged_bushing.py keeps 1e-6.
    assert math.isclose(mass, VOLUME, rel_tol=1e-5), mass
    print(f"{path}: valid solid, 3 planes, cylinder radii {sorted(radii)}, spans {spans}, {mass:.6f} mm^3")


if __name__ == "__main__":
    {"make": make, "verify": verify}[sys.argv[1]](sys.argv[2])
