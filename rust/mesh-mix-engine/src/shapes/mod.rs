//! Cheap, exact fast paths for meshes that are one analytic primitive.
//!
//! Each detector inspects the closed mesh and returns a fully built B-rep
//! only after checking every vertex and face it recognizes. A detector that
//! is not certain returns `None`, and general recognition runs as before.

pub(crate) mod blend;
mod boxy;
mod cam;
mod cone;
mod cylinder;
mod extrusion;
mod loft;
pub(crate) mod planar;
mod revolution;
mod torus;
mod tube;

use ogeom::algo::{MeshSolid, MeshSolidReport};
use ogeom::core::Tolerances;
use ogeom::doc::Document;
use ogeom::topo::{Shape, Triangulation};

/// A primitive-kind name used in the JSON report and UI.
pub(crate) type ShapeKind = &'static str;

/// Try every single-primitive detector. The first verified match wins.
pub(crate) fn try_build(
    mesh: &Triangulation,
    tol: Tolerances,
) -> Option<(ShapeKind, Document, MeshSolid)> {
    if !mesh.is_closed() {
        return None;
    }
    // The box check is O(1) for anything that is not twelve triangles, so it
    // runs first and adds nothing to the large-mesh path.
    if let Some(box_shape) = boxy::detect(mesh, tol) {
        return Some(box_shape);
    }

    // A solid that fills most of its bounding box is not a cylinder, cone or
    // torus; those fill at most pi/4, 1/3 and about 0.59 respectively. This
    // cheap gate keeps a dense box from paying for three full primitive fits.
    if fill_ratio(mesh).is_some_and(|fill| fill > 0.92) {
        return None;
    }

    cylinder::detect(mesh, tol)
        .or_else(|| cone::detect(mesh, tol))
        .or_else(|| torus::detect(mesh, tol))
        .or_else(|| extrusion::detect(mesh, tol))
        .or_else(|| revolution::detect(mesh, tol))
        .or_else(|| cam::detect(mesh, tol))
        .or_else(|| tube::detect(mesh, tol))
        .or_else(|| loft::detect(mesh, tol))
}

/// The dense-mesh subset of [`try_build`], for closed meshes of 500k+
/// triangles: exact detectors whose cost stays flat at that size, plus the
/// cylinder detector behind its `O(n)` gate. Measured on 500k-triangle
/// probes, the cone, torus, extrusion and revolution detectors reject in
/// under 2.5 s and the box check in milliseconds, while the cam and tube
/// detectors (and blind cylinder) take minutes to reject curved meshes, so
/// they are left out here; a dense exact cam or tube comes back as a judged
/// faceted solid instead. Below the dense floor the full [`try_build`]
/// order is unchanged.
pub(crate) fn try_build_dense(
    mesh: &Triangulation,
    tol: Tolerances,
) -> Option<(ShapeKind, Document, MeshSolid)> {
    if !mesh.is_closed() {
        return None;
    }
    if let Some(box_shape) = boxy::detect(mesh, tol) {
        return Some(box_shape);
    }
    if fill_ratio(mesh).is_some_and(|fill| fill > 0.92) {
        return None;
    }
    if let Some(hit) = cone::detect(mesh, tol) {
        return Some(hit);
    }
    if let Some(hit) = torus::detect(mesh, tol) {
        return Some(hit);
    }
    if let Some(hit) = extrusion::detect(mesh, tol) {
        return Some(hit);
    }
    if cylinder::could_be_cylinder(mesh, tol) {
        if let Some(hit) = cylinder::detect(mesh, tol) {
            return Some(hit);
        }
    }
    revolution::detect(mesh, tol)
}

/// The signed volume's share of the bounding box, if the box is not degenerate.
pub(crate) fn fill_ratio(mesh: &Triangulation) -> Option<f64> {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for point in &mesh.positions {
        for (axis, value) in [point.x, point.y, point.z].into_iter().enumerate() {
            lo[axis] = lo[axis].min(value);
            hi[axis] = hi[axis].max(value);
        }
    }
    let volume = (hi[0] - lo[0]) * (hi[1] - lo[1]) * (hi[2] - lo[2]);
    (volume.is_finite() && volume > 0.0).then(|| mesh.volume().abs() / volume)
}

/// Package a primitive built by one detector as a `MeshSolid` without
/// running general recognition.
#[allow(dead_code)]
pub(crate) fn wrap(
    document: Document,
    shape: Shape,
    triangles: usize,
    faces: usize,
    curved_faces: usize,
) -> (Document, MeshSolid) {
    let report = MeshSolidReport {
        triangles,
        faces,
        curved_faces,
        shells: 1,
        ..MeshSolidReport::default()
    };
    (
        document,
        MeshSolid {
            shape,
            closed: true,
            coplanar_distance: 0.0,
            report,
        },
    )
}
