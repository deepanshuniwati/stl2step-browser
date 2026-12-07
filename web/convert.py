"""Browser-only entry point for the single-shell, six-plane STL milestone."""

import json
import math
from pathlib import Path
import struct

import numpy as np
from OCP.Bnd import Bnd_Box
from OCP.BRepAdaptor import BRepAdaptor_Surface
from OCP.BRepBndLib import BRepBndLib
from OCP.GeomAbs import GeomAbs_Plane
from OCP.TopAbs import TopAbs_FACE, TopAbs_SHELL, TopAbs_SOLID
from OCP.TopExp import TopExp_Explorer
from OCP.TopoDS import TopoDS

from mmm import meshio, stepio
from mmm.brep import make_solid
from mmm.faceted import build_faceted_shell
from mmm.planar import RegionLimitExceeded

MAX_TRIANGLES = 1_000_000
MAX_ASCII_BYTES = 2 * 1024 * 1024
FACE_COUNT = 6
MIN_LENGTH_TOL = 1e-5  # mm
REL_TOL = 1e-6


def check_stl_layout(path):
    """Require complete STL records before the upstream tolerant reader runs."""
    path = Path(path)
    size = path.stat().st_size
    with path.open("rb") as stream:
        header = stream.read(84)
        count = struct.unpack_from("<I", header, 80)[0] if len(header) == 84 else 0
        if count and size == 84 + 50 * count:
            return count
        if size > MAX_ASCII_BYTES:
            raise meshio.MeshError("For files over 2 MiB, export a complete binary STL.")
        data = header + stream.read()

    try:
        lines = [line.lower().split() for line in data.decode("utf-8-sig").splitlines()
                 if line.strip()]
        if (len(lines) < 9 or lines[0][0] != "solid" or lines[-1][0] != "endsolid"
                or (len(lines) - 2) % 7):
            raise ValueError
        for start in range(1, len(lines) - 1, 7):
            facet, loop, a, b, c, end_loop, end_facet = lines[start:start + 7]
            if (len(facet) != 5 or facet[:2] != ["facet", "normal"]
                    or loop != ["outer", "loop"] or end_loop != ["endloop"]
                    or end_facet != ["endfacet"]
                    or any(len(v) != 4 or v[0] != "vertex" for v in (a, b, c))
                    or not all(math.isfinite(float(n)) for n in facet[2:])):
                raise ValueError
    except ValueError:
        raise meshio.MeshError("Malformed STL. Export a complete ASCII or binary STL and try again.") from None
    return (len(lines) - 2) // 7


def load_shell(path):
    count = check_stl_layout(path)
    if count > MAX_TRIANGLES:
        raise meshio.MeshError(f"Use an STL with at most {MAX_TRIANGLES:,} triangles.")
    triangles = meshio.read_stl(path)
    if len(triangles) != count or not np.isfinite(triangles).all():
        raise meshio.MeshError("Malformed STL. Every triangle needs three finite vertices.")

    spans = np.ptp(triangles.reshape(-1, 3), axis=0)
    vertices, faces = meshio.triangles_to_indexed(triangles)
    del triangles
    shell = meshio.Shell(vertices, faces)
    topo = shell.topo
    _, areas = meshio.face_normals_areas(vertices, faces)
    if (areas <= 0).any():
        raise meshio.MeshError("The STL contains degenerate triangles.")
    if topo.n_boundary_edges or topo.n_nonmanifold_edges:
        raise meshio.MeshError("Use a closed manifold STL. This mesh has open or non-manifold edges.")
    if meshio.face_components(faces, topo)[0] != 1:
        raise meshio.MeshError("Use an STL containing one connected shell.")

    faces, conflicts = meshio.fix_winding(vertices, faces, topo)
    if conflicts:
        raise meshio.MeshError("The STL has inconsistent triangle orientation.")
    # Translate for integration to avoid cancellation far from the origin.
    signed = meshio.signed_volume(vertices - vertices[0], faces)
    if signed == 0:
        raise meshio.MeshError("The STL does not enclose a volume.")
    if signed < 0:
        faces = faces[:, ::-1].copy()
    if faces is not shell.F:
        del topo, shell  # Release the old topology before rebuilding from flipped triangles.
        shell = meshio.Shell(vertices, faces)
    return shell, spans, abs(signed)


def check_step(path, expected_spans, expected_volume):
    shape = stepio.read_step(path)
    if (shape.IsNull() or stepio.count(shape, TopAbs_SOLID) != 1
            or stepio.count(shape, TopAbs_SHELL) != 1 or not stepio.is_valid(shape)):
        raise meshio.MeshError("The exported STEP did not reopen as one valid solid.")

    faces = TopExp_Explorer(shape, TopAbs_FACE)
    count = 0
    while faces.More():
        face = TopoDS.Face(faces.Current())
        if BRepAdaptor_Surface(face).GetType() != GeomAbs_Plane:
            raise meshio.MeshError("The exported STEP includes a non-planar face.")
        count += 1
        faces.Next()
    if count != FACE_COUNT:
        raise meshio.MeshError("The exported STEP did not reopen with six planar faces.")

    box = Bnd_Box()
    BRepBndLib.AddOptimal_s(shape, box, False, False)
    xmin, ymin, zmin = box.CornerMin().Coord()
    xmax, ymax, zmax = box.CornerMax().Coord()
    spans = [xmax - xmin, ymax - ymin, zmax - zmin]
    volume = stepio.volume(shape)
    if not np.allclose(spans, expected_spans, rtol=REL_TOL, atol=MIN_LENGTH_TOL):
        raise meshio.MeshError("The STEP dimensions differ from the STL beyond the allowed tolerance.")
    if not math.isclose(volume, expected_volume, rel_tol=REL_TOL, abs_tol=1e-6):
        raise meshio.MeshError("The STEP volume differs from the STL beyond the allowed tolerance.")
    return {"spans": spans, "volume": volume}


def convert(source, target):
    shell, spans, volume = load_shell(source)
    tolerance = max(1e-7, REL_TOL * float(np.linalg.norm(spans)))
    unsupported = "This version supports simple solids with six planar faces, such as a rectangular block."
    try:
        assembler, faces = build_faceted_shell(shell, tolerance, max_regions=FACE_COUNT)
    except RegionLimitExceeded:
        raise meshio.MeshError(unsupported) from None
    if assembler.failed_regions or len(faces) != FACE_COUNT:
        raise meshio.MeshError(unsupported)
    solid = make_solid(assembler.B, [assembler.shell_from_faces(faces)])
    if not stepio.is_valid(solid):
        raise meshio.MeshError("The STL could not be reconstructed as a valid solid.")

    stepio.write_step(solid, target, product_name="Mesh Mix-S2C")
    return check_step(target, spans, volume)


def convert_result(source, target):
    try:
        return json.dumps({"metrics": convert(source, target)})
    except meshio.MeshError as error:
        return json.dumps({"error": str(error)})
