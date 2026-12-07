//! Mesh repair for the browser engine.
//!
//! `ogeom` has the primitives: `Editable` welds and splits non-manifold
//! fans, `rims()` names open boundaries, `fill()` closes them, and
//! `self_intersections()`/`resolve_self_intersections()` handle crossings.
//! This module orders them conservatively: remove degenerate/duplicate
//! triangles, weld, fill small holes, then resolve crossings. It never
//! invents a large missing surface; the caller gets an unfilled count.

use std::collections::HashSet;

use ogeom::core::Tolerances;
use ogeom::mesh::{Editable, Fairing, Fill, resolve_self_intersections, self_intersections};
use ogeom::topo::Triangulation;
use serde::Serialize;

#[derive(Debug, Clone, Default, Serialize)]
pub struct RepairReport {
    pub attempted: bool,
    pub welded: bool,
    pub degenerate_removed: usize,
    pub duplicate_removed: usize,
    pub holes_filled: usize,
    pub holes_unfilled: usize,
    pub self_intersections_found: usize,
    pub self_intersections_resolved: bool,
    pub closed: bool,
}

fn area(mesh: &Triangulation, triangle: [u32; 3]) -> f64 {
    let [a, b, c] = triangle.map(|index| mesh.positions[index as usize]);
    let cross = (b - a).cross(c - a);
    cross.magnitude() * 0.5
}

fn sorted(triangle: [u32; 3]) -> [u32; 3] {
    let mut out = triangle;
    out.sort_unstable();
    out
}

/// Remove zero-area and repeated triangles, then weld the rest.
pub fn clean(mesh: &Triangulation, weld: f64) -> (Triangulation, usize, usize) {
    let mut degenerate = 0usize;
    let mut duplicate = 0usize;
    let mut seen = HashSet::new();
    let mut keep = Vec::with_capacity(mesh.triangles.len());
    let scale = mesh.positions.iter().fold(0.0_f64, |acc, p| {
        acc.max(p.x.abs()).max(p.y.abs()).max(p.z.abs())
    });
    let min_area = (scale * 1e-6).max(1e-9).powi(2);
    for &triangle in &mesh.triangles {
        if area(mesh, triangle) <= min_area {
            degenerate += 1;
            continue;
        }
        if !seen.insert(sorted(triangle)) {
            duplicate += 1;
            continue;
        }
        keep.push(triangle);
    }
    let mut cleaned = Triangulation::new();
    cleaned.positions = mesh.positions.clone();
    cleaned.triangles = keep;
    // `Editable::from` welds and splits a pinched vertex into one vertex per
    // fan, so the result is 2-manifold where the input had a bow-tie.
    let editable = Editable::from(&cleaned, weld).or_else(|_| Editable::from(&cleaned, 0.0));
    match editable {
        Ok(editable) => (editable.to_triangulation(), degenerate, duplicate),
        Err(_) => (cleaned, degenerate, duplicate),
    }
}

/// Fill the open rims of a mesh. Small holes get a curved patch; large rims
/// are left open and counted, so a missing half of a part is not invented.
pub fn fill_holes(mesh: &Triangulation, weld: f64, max_span: f64) -> (Triangulation, usize, usize) {
    let mut editable = match Editable::from(mesh, weld) {
        Ok(editable) => editable,
        Err(_) => return (mesh.clone(), 0, 0),
    };
    let mut filled = 0usize;
    let mut unfilled = 0usize;
    for rim in editable.rims() {
        // A few-edge rim is a missing triangle or face and is safe to fill
        // even when it spans most of the part. A long rim that also spans
        // most of the part is a missing side, not a hole.
        let small_loop = rim.edges.len() <= 8;
        if (rim.span > max_span && !small_loop) || rim.edges.len() > 512 {
            unfilled += 1;
            continue;
        }
        let mut done = false;
        for fairing in [Fairing::Curved, Fairing::Flat] {
            let fill = Fill {
                fairing,
                refine: rim.span > 2.0 * weld,
            };
            if editable.fill(rim.id(), &fill).is_ok() {
                filled += 1;
                done = true;
                break;
            }
        }
        if !done {
            unfilled += 1;
        }
    }
    (editable.to_triangulation(), filled, unfilled)
}

/// Repair a closed-but-crossing or open mesh. The caller should only use the
/// result if `report.closed` is true.
pub fn repair(
    mesh: &Triangulation,
    weld: f64,
    diagonal: f64,
    _tol: Tolerances,
) -> (Triangulation, RepairReport) {
    let mut report = RepairReport {
        attempted: true,
        ..RepairReport::default()
    };
    let (cleaned, degenerate, duplicate) = clean(mesh, weld);
    report.degenerate_removed = degenerate;
    report.duplicate_removed = duplicate;
    report.welded = cleaned.positions.len() != mesh.positions.len();
    let (mut repaired, filled, unfilled) = fill_holes(&cleaned, weld, diagonal * 0.75);
    report.holes_filled = filled;
    report.holes_unfilled = unfilled;
    report.closed = repaired.is_closed();

    if report.closed && repaired.triangles.len() <= 250_000 {
        match self_intersections(&repaired) {
            Ok(crossings) if !crossings.is_empty() => {
                report.self_intersections_found = crossings.len();
                match resolve_self_intersections(&repaired) {
                    Ok(resolved) => {
                        repaired = resolved.mesh;
                        report.self_intersections_resolved = true;
                    }
                    Err(_) => {}
                }
            }
            _ => {}
        }
    }
    report.closed = repaired.is_closed();
    (repaired, report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ogeom::io::stl;

    fn block() -> Triangulation {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/samples/block.stl");
        let bytes = std::fs::read(path).expect("the sample block is committed");
        stl::read(&bytes, Tolerances::millimetres()).expect("the block reads")
    }

    #[test]
    fn fills_one_missing_block_facet() {
        let mut mesh = block();
        mesh.triangles.remove(0);
        assert!(!mesh.is_closed());
        let (repaired, report) = repair(&mesh, 1e-6, 53.85, Tolerances::millimetres());
        assert!(report.closed, "{report:?}");
        assert_eq!(report.holes_filled, 1);
        assert_eq!(repaired.triangles.len(), 12);
    }

    #[test]
    fn drops_duplicate_and_degenerate_triangles() {
        let mesh = block();
        let mut duplicate = mesh.clone();
        duplicate.triangles.push(duplicate.triangles[0]);
        let (cleaned, degenerate, duplicates) = clean(&duplicate, 1e-6);
        assert_eq!((degenerate, duplicates), (0, 1));
        assert_eq!(cleaned.triangles.len(), 12);

        let mut degenerate_mesh = mesh.clone();
        degenerate_mesh.triangles.push([0, 0, 0]);
        let (cleaned, degenerate, duplicates) = clean(&degenerate_mesh, 1e-6);
        assert_eq!((degenerate, duplicates), (1, 0));
        assert_eq!(cleaned.triangles.len(), 12);
    }
}
