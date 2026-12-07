"""Generate a flanged bushing STL or check the CAD geometry of its STEP."""

import math
import sys

from OCP.Bnd import Bnd_Box
from OCP.BRepAdaptor import BRepAdaptor_Surface
from OCP.BRepAlgoAPI import BRepAlgoAPI_Cut, BRepAlgoAPI_Fuse
from OCP.BRepBndLib import BRepBndLib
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
from OCP.gp import gp_Ax2, gp_Dir, gp_Pnt


def cylinder(radius, height, z=0):
    axis = gp_Ax2(gp_Pnt(0, 0, z), gp_Dir(0, 0, 1))
    return BRepPrimAPI_MakeCylinder(axis, radius, height).Shape()


def make(path):
    blank = BRepAlgoAPI_Fuse(cylinder(17, 4), cylinder(12, 8, 4)).Shape()
    part = BRepAlgoAPI_Cut(blank, cylinder(5, 14, -1)).Shape()
    BRepMesh_IncrementalMesh(part, 0.045, False, 0.12, False).Perform()
    writer = StlAPI_Writer()
    writer.ASCIIMode = False
    assert writer.Write(part, path)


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
    assert planes == 3 and len(radii) == 3
    assert all(math.isclose(a, b, abs_tol=0.001) for a, b in zip(sorted(radii), (5, 12, 17))), radii

    bounds = Bnd_Box()
    BRepBndLib.AddOptimal_s(shape, bounds, False, False)
    spans = tuple(hi - lo for lo, hi in zip(bounds.CornerMin().Coord(), bounds.CornerMax().Coord()))
    assert all(math.isclose(a, b, abs_tol=0.001) for a, b in zip(spans, (34, 34, 12))), spans
    properties = GProp_GProps()
    BRepGProp.VolumeProperties_s(shape, properties)
    mass = properties.Mass()
    assert math.isclose(mass, 2008 * math.pi, rel_tol=1e-6), mass
    print(f"{path}: valid solid, 3 planes, cylinder radii {sorted(radii)}, spans {spans}, {mass:.6f} mm^3")


if __name__ == "__main__":
    {"make": make, "verify": verify}[sys.argv[1]](sys.argv[2])
