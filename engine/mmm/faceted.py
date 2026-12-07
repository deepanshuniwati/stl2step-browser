"""Build planar B-rep faces from coplanar mesh regions."""
# Extracted from Mesh Mix-S2C engine/mmm/pipeline.py at 0796119, AGPL-3.0.
# Manifold Mesh Mix (c) 2026 Tuna-The-First and Claude. See NOTICE.md.

from .brep import BRepAssembler, PlanarSurface
from .meshio import face_normals_areas
from .planar import planar_regions
from .report import NULL
from .topology import RegionGraph


def build_faceted_shell(shell, tol, report=NULL, progress=None, *, max_regions=None):
    V, F = shell.V, shell.F
    topo = shell.topo
    normals, areas = face_normals_areas(V, F)
    labels, planes = planar_regions(V, F, topo, normals, areas, tol, max_regions=max_regions)
    rg = RegionGraph(V, F, labels, topo)
    surfaces = [PlanarSurface(c, n) for (c, n, _) in planes]
    asm = BRepAssembler(V, rg, surfaces, tol, report)
    faces = asm.build(progress)
    if asm.failed_regions:
        report.warn(f"{len(asm.failed_regions)} face(s) could not be built: {asm.failed_regions[:3]}")
    return asm, faces
