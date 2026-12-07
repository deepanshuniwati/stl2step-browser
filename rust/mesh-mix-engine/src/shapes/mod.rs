//! Cheap, exact fast paths for meshes that are one analytic primitive.
//!
//! Each detector inspects the closed mesh and returns a fully built B-rep
//! only after checking every vertex and face it recognizes. A detector that
//! is not certain returns `None`, and general recognition runs as before.

mod boxy;
mod cone;
mod cylinder;
mod torus;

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
    cylinder::detect(mesh, tol)
        .or_else(|| cone::detect(mesh, tol))
        .or_else(|| torus::detect(mesh, tol))
        .or_else(|| boxy::detect(mesh, tol))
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
