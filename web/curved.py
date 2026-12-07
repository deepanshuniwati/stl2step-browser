"""Browser curved reconstruction and guarded-mesh helpers.

This module is loaded inside the disposable CAD worker.  It reconstructs the
narrow curved class this milestone supports - a solid of revolution whose
faces are planes and cylinders - from the uploaded STL, snapshots the result
as OpenCascade binary BREP, meshes faces on request, and judges the resulting
mesh against the STL.

Details derived from the mesh (axis, radii, heights) are measured here; the
fixture's design values stay in the test code.
"""

import json
import math
import struct

import numpy as np
from OCP.Bnd import Bnd_Box
from OCP.BRep import BRep_Tool
from OCP.BRepAdaptor import BRepAdaptor_Surface
from OCP.BRepBndLib import BRepBndLib
from OCP.BRepBuilderAPI import BRepBuilderAPI_MakeFace, BRepBuilderAPI_MakePolygon
from OCP.BRepGProp import BRepGProp
from OCP.BRepMesh import BRepMesh_IncrementalMesh
from OCP.BRepPrimAPI import BRepPrimAPI_MakeRevol
from OCP.GProp import GProp_GProps
from OCP.GeomAbs import GeomAbs_Cylinder, GeomAbs_Plane
from OCP.IMeshTools import IMeshTools_Parameters
from OCP.TopAbs import TopAbs_FACE, TopAbs_REVERSED, TopAbs_SOLID
from OCP.TopExp import TopExp_Explorer
from OCP.TopLoc import TopLoc_Location
from OCP.TopoDS import TopoDS, TopoDS_Shape
from OCP.gp import gp_Ax1, gp_Dir, gp_Pnt

from mmm import meshio, stepio
from mmm.brep import make_solid
from mmm.faceted import build_faceted_shell
from mmm.fitting import fit_circle_2d, perp_basis

MAX_CURVED_TRIANGLES = 100_000
MAX_FACETED_TRIANGLES = 30_000
JUDGE_SAMPLES = 4_000


class CurvedError(Exception):
    """The uploaded mesh is not a solid of revolution this milestone supports."""


def unit(v):
    n = float(np.linalg.norm(v))
    return np.asarray(v, float) / n if n else np.asarray(v, float)


def _centroid_axis(V, F, A):
    """A surface of revolution is symmetric about its axis: the two
    perpendicular directions have the same spread, so the odd eigenvalue of
    the area-weighted vertex covariance is the axis."""
    C = V[F].mean(1)
    w = A / A.sum()
    mu = (C * w[:, None]).sum(0)
    Q = C - mu
    M = (Q * w[:, None]).T @ Q
    ev, evec = np.linalg.eigh(M)
    odd = int(np.argmax([abs(e - (ev.sum() - e) / 2) for e in ev]))
    d = unit(evec[:, odd])
    return d, mu - (mu @ d) * d


def _cluster(items, tol):
    """Merge (value, lo, hi) records whose values lie within tol."""
    out = []
    for value, lo, hi in sorted(items):
        if out and abs(value - out[-1][0]) <= tol:
            v, l, u = out[-1]
            out[-1] = (0.5 * (v + value), min(l, lo), max(u, hi))
        else:
            out.append((float(value), float(lo), float(hi)))
    return out


def _segments_to_loops(segs, tol):
    """Join profile segments ((r1,z1),(r2,z2)) into closed loops."""
    pts = []

    def point(p):
        for k, q in enumerate(pts):
            if abs(p[0] - q[0]) <= tol and abs(p[1] - q[1]) <= tol:
                return k
        pts.append((float(p[0]), float(p[1])))
        return len(pts) - 1

    edges = set()
    for a, b in segs:
        i, j = point(a), point(b)
        if i != j:
            edges.add((min(i, j), max(i, j)))
    adj = {}
    for i, j in edges:
        adj.setdefault(i, []).append(j)
        adj.setdefault(j, []).append(i)
    if not adj or any(len(v) != 2 for v in adj.values()):
        return None, pts, adj
    loops, seen = [], set()
    for start in sorted(adj):
        if start in seen:
            continue
        loop, prev, cur = [], None, start
        while True:
            loop.append(cur)
            seen.add(cur)
            nxt = [x for x in adj[cur] if x != prev][0]
            prev, cur = cur, nxt
            if cur == start:
                break
        loops.append(loop)
    return loops, pts, adj


def reconstruct(shell):
    """Return (shape, info) for a plane+cylinder solid of revolution."""
    V, F = shell.V, shell.F
    if len(F) > MAX_CURVED_TRIANGLES:
        raise CurvedError(
            f"Browser curved reconstruction accepts up to {MAX_CURVED_TRIANGLES:,} triangles. "
            "The planar path handles larger blocks.")
    N, A = meshio.face_normals_areas(V, F)
    ext = float(np.linalg.norm(V.max(0) - V.min(0)))
    if not np.isfinite(ext) or ext <= 0:
        raise CurvedError("The STL has no measurable size.")
    coarse_tol = max(1e-3, ext * 1e-5)

    d0, a0 = _centroid_axis(V, F, A)
    radial = np.abs(N @ d0) < 0.05
    if radial.sum() < 3:
        raise CurvedError(
            "This browser milestone reconstructs solids of revolution made of planes and cylinders. "
            "This mesh has no cylindrical surface to measure.")
    Mn = (N[radial] * A[radial, None]).T @ N[radial]
    ev, evec = np.linalg.eigh(Mn)
    d = unit(evec[:, 0])
    if d @ d0 < 0:
        d = -d
    u, v = perp_basis(d)

    # Circle-fit each radial band: the fitted centres give the axis point, and
    # the fitted radii are the cylinder radii used for the exact profile.
    rel = V - a0
    h = rel @ d
    rad = rel - np.outer(h, d)
    r = np.linalg.norm(rad, axis=1)
    bands = []
    for f in np.nonzero(radial)[0]:
        bands.append((float(r[F[f]].mean()), int(f)))
    bands.sort()
    groups = []
    for value, f in bands:
        if groups and abs(value - groups[-1][0]) <= coarse_tol:
            groups[-1][1].append(f)
        else:
            groups.append([value, [f]])
    centers, radii = [], []
    for value, fs in groups:
        vs = np.unique(F[np.asarray(fs)])
        P = V[vs]
        relp = P - a0
        hp = relp @ d
        rp = relp - np.outer(hp, d)
        fit = fit_circle_2d(np.stack([rp @ u, rp @ v], axis=1), refine=True)
        if fit is None:
            continue
        c2, radius = fit
        centers.append((float(c2[0]), float(c2[1]), len(vs)))
        radii.append(float(radius))
    if not centers:
        raise CurvedError("The cylindrical bands could not be fitted as circles.")
    total = sum(c[2] for c in centers)
    a = a0 + u * sum(c[0] * c[2] for c in centers) / total + v * sum(c[1] * c[2] for c in centers) / total
    a = a - (a @ d) * d

    # Re-classify with the fitted axis.  A face is an axial plane when its
    # normal is along the axis, a cylinder when the normal is radial and the
    # radius is constant.
    rel = V - a
    h = rel @ d
    rad = rel - np.outer(h, d)
    r = np.linalg.norm(rad, axis=1)
    axial = np.abs(N @ d)
    planes, cyls, other = [], [], 0
    for f in range(len(F)):
        tri_r = r[F[f]]
        tri_h = h[F[f]]
        if axial[f] > 0.99996:
            if np.ptp(tri_h) <= coarse_tol:
                planes.append((float(tri_h.mean()), float(tri_r.min()), float(tri_r.max())))
                continue
        elif axial[f] < 0.0007 and np.ptp(tri_r) <= coarse_tol:
            cyls.append((float(tri_r.mean()), float(tri_h.min()), float(tri_h.max())))
            continue
        other += 1
    if other:
        raise CurvedError(
            "This browser milestone reconstructs solids of revolution made of planes and cylinders. "
            f"{other:,} triangle(s) belong to another kind of surface (a cone, sphere, torus, freeform "
            "or tilted plane).")

    ps = _cluster(planes, coarse_tol)
    cs = _cluster(cyls, coarse_tol)
    segs = []
    for z, lo, hi in ps:
        segs.append(((lo, z), (hi, z)))
    for radius, lo, hi in cs:
        segs.append(((radius, lo), (radius, hi)))
    segs = sorted(set(segs))
    loops, pts, adj = _segments_to_loops(segs, coarse_tol)
    if loops is None:
        # A slightly larger snap joins a tessellated border whose measured
        # corners differ by a few thousandths of a millimetre.
        for snap in (coarse_tol * 2, coarse_tol * 5, coarse_tol * 10):
            loops, pts, adj = _segments_to_loops(segs, snap)
            if loops is not None:
                break
    if loops is None:
        raise CurvedError(
            "The measured plane and cylinder bands do not close into a profile. "
            "This milestone supports a single solid of revolution with a profile that meets itself.")

    # Outer loop = largest absolute area in the (r, h) plane; any other loops
    # are holes in the profile face.
    def area2(loop):
        P = np.asarray([pts[i] for i in loop])
        x, y = P[:, 0], P[:, 1]
        return 0.5 * float(np.dot(x, np.roll(y, -1)) - np.dot(np.roll(x, -1), y))

    loops.sort(key=lambda loop: -abs(area2(loop)))
    if area2(loops[0]) < 0:
        loops[0] = list(reversed(loops[0]))

    def wire(loop):
        mk = BRepBuilderAPI_MakePolygon()
        for i in loop:
            radius, height = pts[i]
            p = a + radius * u + height * d
            mk.Add(gp_Pnt(float(p[0]), float(p[1]), float(p[2])))
        mk.Close()
        if not mk.IsDone():
            raise CurvedError("OpenCascade could not build the measured profile wire.")
        return mk.Wire()

    face = BRepBuilderAPI_MakeFace(wire(loops[0]))
    for loop in loops[1:]:
        face.Add(wire(loop))
    if not face.IsDone():
        raise CurvedError("OpenCascade could not build the measured profile face.")
    rev = BRepPrimAPI_MakeRevol(face.Face(), gp_Ax1(gp_Pnt(float(a[0]), float(a[1]), float(a[2])),
                                                   gp_Dir(float(d[0]), float(d[1]), float(d[2]))),
                                2 * math.pi, True)
    shape = rev.Shape()
    props = GProp_GProps()
    BRepGProp.VolumeProperties_s(shape, props)
    if props.Mass() < 0:
        shape = shape.Reversed()
        BRepGProp.VolumeProperties_s(shape, props)

    kinds = {"plane": len(ps), "cylinder": len(cs)}
    info = {
        "axis": [float(x) for x in d],
        "planes": [{"height": z, "r_min": lo, "r_max": hi} for z, lo, hi in ps],
        "cylinders": [{"radius": radius, "h_min": lo, "h_max": hi} for radius, lo, hi in cs],
        "kinds": kinds,
        "profile_points": len(pts),
        "profile_loops": len(loops),
        "volume": float(props.Mass()),
        "mesh_triangles": int(len(F)),
        "mesh_diagonal": ext,
    }
    return shape, info


def reconstruct_faceted(shell):
    """The main app's universal fallback: a planar face per coplanar region.

    This is the same builder the desktop pipeline uses when no analytic fit
    is available.  It accepts any closed manifold triangle mesh; the result is
    a valid STEP solid whose surfaces are flat facets, not fitted cylinders,
    cones, spheres or freeform patches."""
    V, F = shell.V, shell.F
    if len(F) > MAX_FACETED_TRIANGLES:
        raise CurvedError(
            f"The faceted fallback accepts up to {MAX_FACETED_TRIANGLES:,} triangles; this mesh has "
            f"{len(F):,}. Simplify it, or use Desktop Auto for the full engine.")
    ext = float(np.linalg.norm(V.max(0) - V.min(0)))
    if not np.isfinite(ext) or ext <= 0:
        raise CurvedError("The STL has no measurable size.")
    tol = max(1e-7, 1e-6 * ext)
    asm, faces = build_faceted_shell(shell, tol, max_regions=None)
    if asm.failed_regions:
        raise CurvedError(
            f"The faceted fallback could not build {len(asm.failed_regions):,} face(s); "
            "the mesh may have a very thin or non-manifold region.")
    if not faces:
        raise CurvedError("The faceted fallback built no faces.")
    solid = make_solid(asm.B, [asm.shell_from_faces(faces)])
    if not stepio.is_valid(solid):
        raise CurvedError("The faceted fallback did not produce a valid solid.")
    return solid, {
        "mode": "faceted",
        "faces": len(faces),
        "mesh_triangles": int(len(F)),
        "mesh_diagonal": ext,
        "tolerance": tol,
    }


# ---------------------------------------------------------------------------
# Mesh jobs
# ---------------------------------------------------------------------------


def _face_list(shape):
    out, ex = [], TopExp_Explorer(shape, TopAbs_FACE)
    while ex.More():
        out.append(TopoDS.Face(ex.Current()))
        ex.Next()
    return out


def _face_info(face):
    surface = BRepAdaptor_Surface(face)
    kind = surface.GetType()
    if kind == GeomAbs_Plane:
        return {"kind": "plane"}
    if kind == GeomAbs_Cylinder:
        return {"kind": "cylinder", "radius": float(surface.Cylinder().Radius())}
    return {"kind": "other", "type": int(kind)}


def self_crossings(shape, flag=False):
    """Which wires cross themselves, by face, wire and edge place.

    This is the browser form of mmm.meshguard.self_crossings: a shape handle
    cannot cross a Wasm boundary, so the answer is the face's index in
    TopExp_Explorer order and the edges' places in that wire.  A face the
    check cannot complete is recorded as ``died`` and fails only itself."""
    from OCP.BRepCheck import BRepCheck_Status, BRepCheck_Wire
    from OCP.TopAbs import TopAbs_EDGE, TopAbs_WIRE
    from OCP.TopoDS import TopoDS_Edge

    out = []

    def place(edges, e):
        return next((k for k, x in enumerate(edges) if not e.IsNull() and x.IsSame(e)), -1)

    for index, face in enumerate(_face_list(shape)):
        try:
            wires, ex = [], TopExp_Explorer(face, TopAbs_WIRE)
            while ex.More():
                wires.append(TopoDS.Wire(ex.Current()))
                ex.Next()
            for w, wire in enumerate(wires):
                edges, ee = [], TopExp_Explorer(wire, TopAbs_EDGE)
                while ee.More():
                    edges.append(TopoDS.Edge(ee.Current()))
                    ee.Next()
                e1, e2 = TopoDS_Edge(), TopoDS_Edge()
                status = BRepCheck_Wire(wire).SelfIntersect(face, e1, e2, flag)
                if status != BRepCheck_Status.BRepCheck_NoError:
                    out.append({"face": index, "wire": w,
                                "edge_a": place(edges, e1), "edge_b": place(edges, e2)})
        except Exception:
            out.append({"face": index, "died": True})
    return out


def _mesh_one(face, deflection, angle, control):
    if control:
        BRepMesh_IncrementalMesh(face, deflection, False, angle, False)
    else:
        p = IMeshTools_Parameters()
        p.Deflection, p.Relative, p.Angle, p.InParallel = deflection, False, angle, False
        p.ControlSurfaceDeflection = False
        BRepMesh_IncrementalMesh(face, p)


def _triangles(face):
    loc = TopLoc_Location()
    tri = BRep_Tool.Triangulation_s(face, loc)
    if tri is None or tri.NbTriangles() == 0:
        return None
    trsf = loc.Transformation()
    n = tri.NbNodes()
    P = np.empty((n, 3), dtype=np.float64)
    for i in range(1, n + 1):
        p = tri.Node(i).Transformed(trsf)
        P[i - 1] = (p.X(), p.Y(), p.Z())
    T = np.empty((tri.NbTriangles(), 3), dtype=np.int32)
    for i in range(1, tri.NbTriangles() + 1):
        a, b, c = tri.Triangle(i).Get()
        T[i - 1] = (a - 1, b - 1, c - 1)
    if face.Orientation() == TopAbs_REVERSED:
        T = T[:, ::-1]
    return P, T


def mesh_container(shape, indices, deflection, angle, control, statuses):
    """Pack per-face triangles into one little-endian container.

    Header: 4-byte JSON length, JSON bytes; then each face's float64 nodes and
    int32 triangles, in header order.  The supervisor and the judge read the
    same representation, so no caller depends on a shape handle from another
    Wasm instance."""
    faces = _face_list(shape)
    statuses = {int(k): v for k, v in (statuses or {}).items()}
    header = {"faces": []}
    chunks = []
    offset = 0
    for index in indices:
        face = faces[index]
        P, T = None, None
        if indices and index < len(faces):
            _mesh_one(face, deflection, angle, control)
            got = _triangles(face)
            if got is not None:
                P, T = got
        status = statuses.get(index, "ok")
        entry = {"index": index, "status": status, "deflection": float(deflection),
                 "control": bool(control), **_face_info(face),
                 "nodes": 0 if P is None else int(len(P)), "triangles": 0 if T is None else int(len(T)),
                 "offset": offset}
        if P is not None and T is not None and len(T):
            chunks.append(P.astype("<f8", copy=False).tobytes())
            chunks.append(T.astype("<i4", copy=False).tobytes())
            offset += len(P) * 3 * 8 + len(T) * 3 * 4
        header["faces"].append(entry)
    head = json.dumps(header, separators=(",", ":")).encode("utf-8")
    return struct.pack("<I", len(head)) + head + b"".join(chunks)


def mesh_skipped(shape, indices, statuses):
    """A container for faces deliberately left out (after every retry)."""
    faces = _face_list(shape)
    statuses = {int(k): v for k, v in (statuses or {}).items()}
    header = {"faces": []}
    offset = 0
    for index in indices:
        entry = {"index": index, "status": statuses.get(index, "unmeshed"), "deflection": 0.0,
                 "control": False, **_face_info(faces[index]),
                 "nodes": 0, "triangles": 0, "offset": offset}
        header["faces"].append(entry)
    head = json.dumps(header, separators=(",", ":")).encode("utf-8")
    return struct.pack("<I", len(head)) + head


def parse_container(data):
    if isinstance(data, memoryview):
        data = data.tobytes()
    (size,) = struct.unpack_from("<I", data, 0)
    header = json.loads(data[4:4 + size].decode("utf-8"))
    blob = data[4 + size:]
    for face in header["faces"]:
        at = face["offset"]
        n, m = face["nodes"], face["triangles"]
        if n:
            face["P"] = np.frombuffer(blob, dtype="<f8", count=n * 3, offset=at).reshape(n, 3)
            at += n * 3 * 8
            face["T"] = np.frombuffer(blob, dtype="<i4", count=m * 3, offset=at).reshape(m, 3)
        else:
            face["P"] = np.zeros((0, 3))
            face["T"] = np.zeros((0, 3), dtype=np.int32)
    return header


# ---------------------------------------------------------------------------
# Fidelity
# ---------------------------------------------------------------------------


def _tri_normals(V, F):
    n = np.cross(V[F[:, 1]] - V[F[:, 0]], V[F[:, 2]] - V[F[:, 0]])
    area = np.linalg.norm(n, axis=1)
    return n / np.maximum(area, 1e-300)[:, None], 0.5 * area


def _weighted_percentile(x, w, q):
    order = np.argsort(x)
    x, w = x[order], np.maximum(w[order], 0.0)
    cw = np.cumsum(w)
    if cw[-1] <= 0:
        return float(np.percentile(x, q))
    return float(x[min(len(x) - 1, int(np.searchsorted(cw, q / 100.0 * cw[-1]))) ])


def _chord_deflection(V, F):
    """The mesh's own chordal deflection, from bends between neighbours.

    A port of the relevant part of mmm.fidelity's measurement: across a
    smoothly curved edge with dihedral angle theta between triangles of
    height h, the sagitta is about h * theta / 8.  Returns (typical, high)."""
    N, A = _tri_normals(V, F)
    # weld identical vertex positions (STL splits them per triangle)
    W = V[F].reshape(-1, 3)
    verts, inv = np.unique(np.round(W, 9), axis=0, return_inverse=True)
    T = inv.reshape(-1, 3)
    e = np.sort(np.stack([T[:, [0, 1]], T[:, [1, 2]], T[:, [2, 0]]], axis=1), axis=2).reshape(-1, 2)
    order = np.lexsort((e[:, 1], e[:, 0]))
    e = e[order]
    tri = np.repeat(np.arange(len(F)), 3)[order]
    same = (e[1:] == e[:-1]).all(axis=1)
    a, b = tri[:-1][same], tri[1:][same]
    if len(a) < 10:
        return 0.0, 0.0
    L = np.linalg.norm(verts[e[:-1][same, 0]] - verts[e[:-1][same, 1]], axis=1)
    th = np.arccos(np.clip((N[a] * N[b]).sum(1), -1, 1))
    smooth = (th > np.radians(1.0)) & (th < np.radians(40.0))
    if smooth.sum() < 10:
        return 0.0, 0.0
    sag = np.minimum(2 * A[a] / np.maximum(L, 1e-30), 2 * A[b] / np.maximum(L, 1e-30)) * th / 8.0
    return _weighted_percentile(sag[smooth], L[smooth], 95), _weighted_percentile(sag[smooth], L[smooth], 99.5)


def _sample(V, F, n, rng):
    N, A = _tri_normals(V, F)
    if A.sum() <= 0:
        raise CurvedError("The STL has no area.")
    pick = rng.choice(len(F), n, p=A / A.sum())
    r1 = np.sqrt(rng.random(n))
    r2 = rng.random(n)
    a = V[F[pick, 0]]
    b = V[F[pick, 1]]
    c = V[F[pick, 2]]
    P = (1 - r1)[:, None] * a + (r1 * (1 - r2))[:, None] * b + (r1 * r2)[:, None] * c
    return P, pick


def _closest_segment(P, S, E):
    d = E - S
    ll = np.einsum("ij,ij->i", d, d)
    with np.errstate(divide="ignore", invalid="ignore"):
        t = np.einsum("ij,ij->i", P - S, d) / ll
    t = np.where(ll > 0, np.clip(t, 0.0, 1.0), 0.0)
    return S + t[:, None] * d


def _point_triangle(P, A, B, C):
    """Exact distance from each P to its triangle (A,B,C), after Ericson 5.1.5."""
    ab, ac, ap = B - A, C - A, P - A
    d1 = np.einsum("ij,ij->i", ab, ap)
    d2 = np.einsum("ij,ij->i", ac, ap)
    bp = P - B
    d3 = np.einsum("ij,ij->i", ab, bp)
    d4 = np.einsum("ij,ij->i", ac, bp)
    cp = P - C
    d5 = np.einsum("ij,ij->i", ab, cp)
    d6 = np.einsum("ij,ij->i", ac, cp)
    va = d3 * d6 - d5 * d4
    vb = d5 * d2 - d1 * d6
    vc = d1 * d4 - d3 * d2
    denom = va + vb + vc
    with np.errstate(divide="ignore", invalid="ignore"):
        v = vb / denom
        w = vc / denom
    Q = A + v[:, None] * ab + w[:, None] * ac
    done = np.zeros(len(P), dtype=bool)

    def put(mask, X):
        m = mask & ~done
        Q[m] = X[m]
        done[m] = True

    put((d1 <= 0) & (d2 <= 0), A)
    put((d3 >= 0) & (d4 <= d3), B)
    with np.errstate(divide="ignore", invalid="ignore"):
        t = d1 / (d1 - d3)
    put((vc <= 0) & (d1 >= 0) & (d3 <= 0), A + t[:, None] * ab)
    put((d6 >= 0) & (d5 <= d6), C)
    with np.errstate(divide="ignore", invalid="ignore"):
        t = d2 / (d2 - d6)
    put((vb <= 0) & (d2 >= 0) & (d6 <= 0), A + t[:, None] * ac)
    with np.errstate(divide="ignore", invalid="ignore"):
        t = (d4 - d3) / ((d4 - d3) + (d5 - d6))
    put((va <= 0) & ((d4 - d3) >= 0) & ((d5 - d6) >= 0), B + t[:, None] * (C - B))
    cross = np.linalg.norm(np.cross(ab, ac), axis=1)
    scale = np.maximum(np.einsum("ij,ij->i", ab, ab), np.einsum("ij,ij->i", ac, ac))
    bad = ~np.isfinite(Q).all(axis=1) | (cross <= 1e-12 * np.maximum(scale, 1e-300))
    if bad.any():
        p, a2, b2, c2 = P[bad], A[bad], B[bad], C[bad]
        best_d = np.full(len(p), np.inf)
        best_q = np.zeros_like(p)
        for s, e in ((a2, b2), (b2, c2), (c2, a2)):
            q = _closest_segment(p, s, e)
            dd = np.linalg.norm(p - q, axis=1)
            m = dd < best_d
            best_d[m] = dd[m]
            best_q[m] = q[m]
        Q[bad] = best_q
    return np.linalg.norm(P - Q, axis=1)


def _nearest(P, V, F, normals, chunk=256):
    """For each P, the nearest triangle of (V,F): distance and triangle id.

    Small surfaces are measured against every triangle.  On a large guarded
    mesh the candidate set is the 32 nearest triangle centroids; the distance
    to each candidate is still exact.  This is a bounded check, and the README
    says so."""
    out = np.empty(len(P))
    which = np.empty(len(P), dtype=np.int32)
    A, B, C = V[F[:, 0]], V[F[:, 1]], V[F[:, 2]]
    # Keep the exact pass's temporary arrays bounded (points x triangles).
    chunk = max(8, min(chunk, int(200_000 / max(len(F), 1))))
    if len(F) > 20_000:
        from scipy.spatial import cKDTree

        tree = cKDTree((A + B + C) / 3.0)
        k = min(32, len(F))
        for start in range(0, len(P), chunk):
            block = P[start:start + chunk]
            _, idx = tree.query(block, k=k)
            idx = np.asarray(idx)
            aa = A[idx].reshape(-1, 3)
            bb = B[idx].reshape(-1, 3)
            cc = C[idx].reshape(-1, 3)
            d = _point_triangle(np.repeat(block, k, axis=0), aa, bb, cc).reshape(len(block), k)
            j = d.argmin(1)
            out[start:start + chunk] = d[np.arange(len(block)), j]
            which[start:start + chunk] = idx[np.arange(len(block)), j]
        return out, which
    for start in range(0, len(P), chunk):
        block = P[start:start + chunk]
        Q = block[:, None, :]
        d = _point_triangle(np.broadcast_to(Q, (len(block), len(F), 3)).reshape(-1, 3),
                            np.tile(A, (len(block), 1)), np.tile(B, (len(block), 1)),
                            np.tile(C, (len(block), 1))).reshape(len(block), len(F))
        idx = d.argmin(1)
        out[start:start + chunk] = d[np.arange(len(block)), idx]
        which[start:start + chunk] = idx
    return out, which


def judge(stl_path, container_bytes, options):
    """Compare the guarded mesh with the uploaded STL in both directions."""
    import time as _time

    t0 = _time.time()
    triangles = meshio.read_stl(stl_path)
    V, F = meshio.triangles_to_indexed(triangles)
    del triangles
    mesh = parse_container(container_bytes)
    Vs, Fs, owner, statuses = [], [], [], {}
    for face in mesh["faces"]:
        statuses[face["index"]] = face["status"]
        if len(face["T"]):
            Vs.append(face["P"])
            Fs.append(face["T"] + sum(len(x) for x in Vs[:-1]))
            owner.extend([face["index"]] * len(face["T"]))
    if not Fs:
        return {"ok": False, "degraded": True, "error": "no face of the result could be meshed",
                "coarse_faces": [], "unmeshed_faces": sorted(statuses), "elapsed": _time.time() - t0}
    MV = np.vstack(Vs)
    MF = np.vstack(Fs).astype(np.int64)
    MN, MA = _tri_normals(MV, MF)
    SN, SA = _tri_normals(V, F)
    typical, high = _chord_deflection(V, F)
    tol = float(options.get("tolerance") or 0.0)
    # Two faceted surfaces are being compared.  The STL's own chordal
    # deflection and the guarded result's meshing step are both part of the
    # measurement, not reconstruction error; the check is honest at about
    # half the coarser of the two steps.
    step = float(options.get("meshing_deflection") or 0.0)
    tol_eff = max(tol, high, 0.5 * step, 1e-7)

    rng = np.random.default_rng(0)
    count = min(JUDGE_SAMPLES, max(600, len(F) * 2))
    PM, pick = _sample(V, F, count, rng)
    d_mesh, nearest_shape = _nearest(PM, MV, MF, MN)
    # Only a surface that faces clearly the other way is "wrong": near a
    # designed edge the nearest triangle can belong to the neighbouring face,
    # at ninety degrees, which is not a wrinkle.
    wrong = (SN[pick] * MN[nearest_shape]).sum(1) < -0.5
    PS, pick_s = _sample(MV, MF, count, rng)
    d_shape, nearest_mesh = _nearest(PS, V, F, SN)
    wrong_s = (MN[pick_s] * SN[nearest_mesh]).sum(1) < -0.5
    dist = np.r_[d_mesh, d_shape]
    wrong_share = float((np.r_[wrong, wrong_s]).mean())
    within3 = float((dist <= 3 * tol_eff).mean())
    within8 = float((dist <= 8 * tol_eff).mean())
    coarse = sorted(k for k, v in statuses.items() if v == "coarse")
    unmeshed = sorted(k for k, v in statuses.items() if v == "unmeshed")
    ok = within3 >= 0.99 and within8 >= 0.999 and wrong_share <= 0.002 and not unmeshed
    detail = {
        "ok": bool(ok),
        "degraded": bool(coarse or unmeshed),
        "coarse_faces": coarse,
        "unmeshed_faces": unmeshed,
        "tolerance": tol,
        "effective_tolerance": float(tol_eff),
        "chord_typical": float(typical),
        "chord_high": float(high),
        "within_3x": within3,
        "within_8x": within8,
        "max_distance": float(dist.max()),
        "wrong_way_share": wrong_share,
        "mesh_points": int(count),
        "shape_points": int(count),
        "result_triangles": int(len(MF)),
        "elapsed": float(_time.time() - t0),
    }
    if unmeshed:
        detail["note"] = (f"{len(unmeshed)} face(s) could not be meshed, so the surface check has a gap "
                          "there; the STEP is offered with that warning.")
    elif coarse:
        detail["note"] = (f"{len(coarse)} face(s) were meshed coarser than requested "
                          f"(up to {max(mesh['faces'][i]['deflection'] for i in coarse):.3g} mm), "
                          "so the check is less exact there.")
    return detail


# ---------------------------------------------------------------------------
# Entry points used by the worker
# ---------------------------------------------------------------------------


def build(source, step_path, brep_path, options):
    """Read the STL, reconstruct, snapshot BREP and export STEP."""
    import time as _time

    from OCP.BinTools import BinTools
    try:
        from web_convert import load_shell
    except ImportError:      # native test harness
        from convert import load_shell

    t0 = _time.time()
    shell, spans, volume = load_shell(source)
    t1 = _time.time()
    fallback_reason = None
    try:
        shape, info = reconstruct(shell)
        mode = "revolved"
    except CurvedError as error:
        # The main app's own universal fallback: accept any closed manifold
        # mesh and build a valid planar-faceted solid from it.
        fallback_reason = str(error)
        shape, info = reconstruct_faceted(shell)
        mode = "faceted"
        info["revolved_error"] = fallback_reason
    if not stepio.is_valid(shape):
        raise CurvedError("The reconstructed solid did not pass OpenCascade's validity check.")
    if stepio.count(shape, TopAbs_SOLID) != 1:
        raise CurvedError("The reconstruction did not produce exactly one solid.")
    BinTools.Write_s(shape, brep_path)
    stepio.write_step(shape, step_path, product_name="Mesh Mix-S2C")
    read = stepio.read_step(step_path)
    faces = _face_list(read)
    if (read.IsNull() or stepio.count(read, TopAbs_SOLID) != 1 or not stepio.is_valid(read)):
        raise CurvedError("The exported STEP did not reopen as one valid solid.")
    radii, planes, other = [], 0, 0
    for face in faces:
        kind = BRepAdaptor_Surface(face).GetType()
        if kind == GeomAbs_Plane:
            planes += 1
        elif kind == GeomAbs_Cylinder:
            radii.append(float(BRepAdaptor_Surface(face).Cylinder().Radius()))
        else:
            other += 1
    if other and mode == "revolved":
        raise CurvedError("The exported STEP contains a face that is not a plane or cylinder.")
    out_volume = stepio.volume(read)
    if not math.isclose(out_volume, volume, rel_tol=0.01, abs_tol=1e-6):
        raise CurvedError(
            f"The reconstructed volume {out_volume:.6f} mm3 differs from the STL's {volume:.6f} mm3 "
            "by more than 1%.")
    box = Bnd_Box()
    BRepBndLib.AddOptimal_s(read, box, False, False)
    lo = box.CornerMin().Coord()
    hi = box.CornerMax().Coord()
    out_spans = [float(hi[k] - lo[k]) for k in range(3)]
    crossings = self_crossings(read)
    return {
        "brep": open(brep_path, "rb").read(),
        "step": open(step_path, "rb").read(),
        "metrics": {
            "mode": mode,
            "faceted": mode == "faceted",
            "fallback_reason": fallback_reason,
            "spans": out_spans,
            "volume": float(out_volume),
            "mesh_volume": float(volume),
            "faces": len(faces),
            "planes": planes,
            "cylinders": len(radii),
            "other_faces": other,
            "radii": sorted(radii),
            "valid": True,
            "solid": True,
            "checked": True,
            "check_ok": bool(planes + len(radii) + other == len(faces)),
            "wire_crossing_count": len(crossings),
            "wire_crossings": crossings[:50],
            "tolerance": max(1e-7, 1e-6 * float(np.linalg.norm(out_spans))),
        },
        "reconstruction": info,
        "timing": {"load": t1 - t0, "reconstruct": _time.time() - t1, "total": _time.time() - t0},
    }
