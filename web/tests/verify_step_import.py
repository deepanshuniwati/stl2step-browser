"""Independently check browser-downloaded STEP files with Open CASCADE."""

import argparse
import math
from pathlib import Path

from OCP.Bnd import Bnd_Box
from OCP.BRepAdaptor import BRepAdaptor_Surface
from OCP.BRepBndLib import BRepBndLib
from OCP.BRepCheck import BRepCheck_Analyzer
from OCP.BRepGProp import BRepGProp
from OCP.GeomAbs import GeomAbs_Cylinder
from OCP.GProp import GProp_GProps
from OCP.IFSelect import IFSelect_RetDone
from OCP.STEPControl import STEPControl_Reader
from OCP.TopAbs import TopAbs_FACE, TopAbs_SOLID
from OCP.TopExp import TopExp_Explorer
from OCP.TopoDS import TopoDS


def check_step(path, expected_spans, expected_volume, expected_cylinders=0):
    reader = STEPControl_Reader()
    if reader.ReadFile(str(path)) != IFSelect_RetDone or reader.TransferRoots() < 1:
        raise ValueError(f"{path}: Open CASCADE could not import the STEP")

    shape = reader.OneShape()
    solids = TopExp_Explorer(shape, TopAbs_SOLID)
    if not solids.More():
        raise ValueError(f"{path}: expected one solid, found none")
    solid = solids.Current()
    solids.Next()
    if solids.More() or not BRepCheck_Analyzer(shape).IsValid():
        raise ValueError(f"{path}: expected one valid solid")

    bounds = Bnd_Box()
    BRepBndLib.AddOptimal_s(solid, bounds, False, False)
    limits = bounds.Get()
    spans = tuple(limits[axis + 3] - limits[axis] for axis in range(3))
    if not all(math.isclose(got, want, abs_tol=0.02) for got, want in zip(spans, expected_spans)):
        raise ValueError(f"{path}: dimensions {spans}, expected {expected_spans} mm")

    props = GProp_GProps()
    BRepGProp.VolumeProperties_s(solid, props)
    volume = props.Mass()
    if not math.isclose(volume, expected_volume, rel_tol=5e-4):
        raise ValueError(f"{path}: volume {volume}, expected {expected_volume} mm³")

    cylinders = 0
    faces = TopExp_Explorer(solid, TopAbs_FACE)
    while faces.More():
        surface = BRepAdaptor_Surface(TopoDS.Face_s(faces.Current()))
        cylinders += surface.GetType() == GeomAbs_Cylinder
        faces.Next()
    if cylinders != expected_cylinders:
        raise ValueError(f"{path}: {cylinders} cylindrical faces, expected {expected_cylinders}")

    print(f"{path.name}: one valid solid, {spans} mm, {volume:.3f} mm³, {cylinders} cylindrical faces")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", nargs="?", type=Path, default=Path("output/playwright"))
    args = parser.parse_args()
    check_step(args.directory / "block.step", (40, 30, 20), 24_000)
    check_step(args.directory / "translated-inches.step", (508, 381, 1016), 12_000 * 25.4**3)
    check_step(args.directory / "browser-cad-cad_plate_holes.step", (80, 50, 8), 28_608.1, 6)


if __name__ == "__main__":
    main()
