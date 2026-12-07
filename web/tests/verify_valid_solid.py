"""Check that STEP files each contain one valid solid, with no expected shape.

Used for repair cases whose exact analytic faces depend on the defect and the
kernel's fit (T-junctions, scans, large openings).
"""

from pathlib import Path
import sys

from OCP.BRepAdaptor import BRepAdaptor_Surface
from OCP.BRepCheck import BRepCheck_Analyzer
from OCP.BRepGProp import BRepGProp
from OCP.Bnd import Bnd_Box
from OCP.BRepBndLib import BRepBndLib
from OCP.GProp import GProp_GProps
from OCP.IFSelect import IFSelect_RetDone
from OCP.STEPControl import STEPControl_Reader
from OCP.TopAbs import TopAbs_FACE, TopAbs_SOLID
from OCP.TopExp import TopExp_Explorer
from OCP.TopoDS import TopoDS


def subshapes(shape, kind):
    explorer = TopExp_Explorer(shape, kind)
    while explorer.More():
        yield explorer.Current()
        explorer.Next()


def verify(path):
    reader = STEPControl_Reader()
    assert reader.ReadFile(str(path)) == IFSelect_RetDone
    assert reader.TransferRoots() == 1
    shape = reader.OneShape()
    solids = list(subshapes(shape, TopAbs_SOLID))
    assert len(solids) == 1, len(solids)
    assert BRepCheck_Analyzer(shape).IsValid()

    faces = list(subshapes(shape, TopAbs_FACE))
    kinds = {}
    for face in faces:
        kind = BRepAdaptor_Surface(TopoDS.Face(face)).GetType().name
        kinds[kind] = kinds.get(kind, 0) + 1

    bounds = Bnd_Box()
    BRepBndLib.AddOptimal_s(shape, bounds, False, False)
    spans = tuple(high - low for low, high in zip(bounds.CornerMin().Coord(), bounds.CornerMax().Coord()))
    properties = GProp_GProps()
    BRepGProp.VolumeProperties_s(shape, properties)
    print(
        f"{path}: valid solid, {len(faces)} faces {kinds}, "
        f"spans {tuple(round(value, 6) for value in spans)}, "
        f"{properties.Mass():.6f} mm^3"
    )


if __name__ == "__main__":
    for name in sys.argv[1:]:
        verify(Path(name))
