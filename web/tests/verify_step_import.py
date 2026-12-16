"""Independently check browser-downloaded STEP files with Open CASCADE."""

import argparse
import math
from pathlib import Path

from OCP.Bnd import Bnd_Box
from OCP.BRepAdaptor import BRepAdaptor_Surface
from OCP.BRepBndLib import BRepBndLib
from OCP.BRepCheck import BRepCheck_Analyzer
from OCP.BRepClass3d import BRepClass3d_SolidClassifier
from OCP.BRepGProp import BRepGProp
from OCP.GeomAbs import GeomAbs_Cylinder, GeomAbs_Plane, GeomAbs_SurfaceOfRevolution
from OCP.GProp import GProp_GProps
from OCP.IFSelect import IFSelect_RetDone
from OCP.IntCurvesFace import IntCurvesFace_ShapeIntersector
from OCP.STEPControl import STEPControl_Reader
from OCP.TopAbs import TopAbs_FACE, TopAbs_IN, TopAbs_SOLID
from OCP.TopExp import TopExp_Explorer
from OCP.TopoDS import TopoDS
from OCP.gp import gp_Dir, gp_Lin, gp_Pnt


def check_step(path, expected_spans, expected_volume, expected_cylinders=0,
               *, span_tol=0.02, volume_tol=5e-4):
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
    if not all(math.isclose(got, want, abs_tol=span_tol) for got, want in zip(spans, expected_spans)):
        raise ValueError(f"{path}: dimensions {spans}, expected {expected_spans} mm")

    props = GProp_GProps()
    BRepGProp.VolumeProperties_s(solid, props)
    volume = props.Mass()
    if not math.isclose(volume, expected_volume, rel_tol=volume_tol):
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

    return TopoDS.Solid_s(solid)


def check_through_holes(solid, centres, z_bounds, material_points, *, clearance=0.0):
    intersector = IntCurvesFace_ShapeIntersector()
    intersector.Load(solid, 1e-6)
    probes = [(0.0, 0.0)]
    if clearance:
        probes.extend([(clearance, 0.0), (-clearance, 0.0), (0.0, clearance), (0.0, -clearance)])
    for x, y in centres:
        for dx, dy in probes:
            axis = gp_Lin(gp_Pnt(x + dx, y + dy, 0.0), gp_Dir(0, 0, 1))
            intersector.Perform(axis, *z_bounds)
            if not intersector.IsDone() or intersector.NbPnt() != 0:
                raise ValueError(f"Expected clearance through the hole at {(x, y)} mm")

    for xyz in material_points:
        classifier = BRepClass3d_SolidClassifier(solid, gp_Pnt(*xyz), 1e-6)
        if classifier.State() != TopAbs_IN:
            raise ValueError(f"Expected material next to the hole at {xyz} mm")
    print(f"Confirmed {len(centres)} unobstructed through-hole(s) and surrounding material.")


def check_wavy_step(path):
    # The generated wall has radius 10 + 1.5*sin(pi*z/3), a 3 mm bore
    # and a 12 mm height. Integrating its annular sections gives the volume.
    volume = math.pi * 12 * (10**2 + 1.5**2 / 2 - 3**2)
    solid = check_step(path, (23, 23, 12), volume, 1, volume_tol=5e-5)
    surfaces = []
    faces = TopExp_Explorer(solid, TopAbs_FACE)
    while faces.More():
        face = TopoDS.Face_s(faces.Current())
        surfaces.append(BRepAdaptor_Surface(face).GetType())
        faces.Next()
    if len(surfaces) != 4 or surfaces.count(GeomAbs_Plane) != 2 or surfaces.count(GeomAbs_SurfaceOfRevolution) != 1:
        raise ValueError(f"{path}: expected two planes, one cylinder and one spline revolution, got {surfaces}")
    check_through_holes(solid, [(0, 0)], (-1, 13), [(4, 0, 6)], clearance=2.99)
    section = IntCurvesFace_ShapeIntersector()
    section.Load(solid, 1e-6)
    for index in range(24):
        z = 0.275 + index * 0.5
        section.Perform(gp_Lin(gp_Pnt(0, 0, z), gp_Dir(1, 0, 0)), 0, 13)
        expected = [3.0, 10.0 + 1.5 * math.sin(math.pi * z / 3)]
        actual = sorted(section.WParameter(i) for i in range(1, section.NbPnt() + 1))
        if not section.IsDone() or len(actual) != 2 or any(
            abs(got - want) > 0.0005 for got, want in zip(actual, expected)
        ):
            raise ValueError(f"{path}: radii at z={z} mm were {actual}, expected {expected}")
    print("Confirmed the wavy wall and bore to 0.0005 mm at 24 cross-sections.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", nargs="?", type=Path, default=Path("output/playwright"))
    args = parser.parse_args()
    check_step(args.directory / "block.step", (40, 30, 20), 24_000)
    check_step(args.directory / "translated-inches.step", (508, 381, 1016), 12_000 * 25.4**3)
    check_step(args.directory / "browser-cad-cad_plate_holes.step", (80, 50, 8), 28_608.1, 6)
    check_step(args.directory / "dense-cylinder.step", (30, 30, 40), math.pi * 15**2 * 40, 1)
    # Reference dimensions and volume measured directly on the generated STL.
    torus = check_step(args.directory / "lumpy-torus.step", (77.6022, 76.3791, 19.4963),
                       38_449.56, span_tol=0.15, volume_tol=0.01)
    check_through_holes(torus, [(0, 0)], (-11, 11), [(30, 0, 0)])
    plate = check_step(args.directory / "dense-thin-holes.step", (40, 24, 2),
                       (40 * 24 - 2 * 0.8**2) * 2)
    centres = [(10.4, 12.4), (30.4, 12.4)]
    offsets = [(-0.45, 0), (0.45, 0), (0, -0.45), (0, 0.45)]
    material = [(x + dx, y + dy, 1) for x, y in centres for dx, dy in offsets]
    check_through_holes(plate, centres, (-1, 3), material, clearance=0.35)
    check_wavy_step(args.directory / "browser-judge-wavy.step")


if __name__ == "__main__":
    main()
