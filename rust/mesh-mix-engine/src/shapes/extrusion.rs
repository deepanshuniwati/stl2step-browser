use ogeom::algo::MeshSolid;
use ogeom::core::Tolerances;
use ogeom::doc::Document;
use ogeom::topo::Triangulation;

use super::ShapeKind;

pub(crate) fn detect(
    _mesh: &Triangulation,
    _tol: Tolerances,
) -> Option<(ShapeKind, Document, MeshSolid)> {
    None
}
