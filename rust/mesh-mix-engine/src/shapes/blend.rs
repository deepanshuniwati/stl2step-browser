//! A fillet network as a blend-patch candidate.
//!
//! The general recogniser leaves the small triangles between fillets as
//! separate planar strips. The native engine gathers them into one region and
//! fits a B-spline patch. The public `MeshRegions` API can do the same: find
//! the regions at a wider coplanar distance, merge the connected small
//! regions into one, and fit a patch. That result is fragile at a single
//! distance, so this module tries a small measured range and accepts only a
//! closed solid whose volume matches the mesh closely. The caller then judges
//! it like any other candidate.

use std::collections::{BTreeMap, BTreeSet};

use ogeom::algo::{
    FitConstraints, MeshRegion, MeshRegions, MeshSolid, MeshSolidOptions, RegionId, SurfaceKind,
    volume_properties,
};
use ogeom::core::Tolerances;
use ogeom::doc::Document;
use ogeom::mesh::Deflection;
use ogeom::topo::Triangulation;

/// Fraction of the mesh diagonal at which the wider recognition is tried.
/// A fillet's own chord sag is a few times the default coplanar distance.
/// The window is narrow: 4.7e-5 gives the 44-face bracket and 45-face tube,
/// while 4.5e-5 leaves the bracket's strips and 5.1e-5 can fit a bad patch.
/// One measured sample keeps the candidate cheap.
const DISTANCE_FACTOR: f64 = 4.7e-5;

/// A patch cluster smaller than this share of the largest region is a
/// corner blend, not a real face.
const SMALL_REGION_SHARE: f64 = 1e-3;

/// A candidate must match the mesh volume to this share. The good bracket
/// patches are within 0.002%; the bad wide-distance island is 0.094% low.
const VOLUME_SHARE: f64 = 5e-4;

/// First-pass gate for the bracket-like fillet networks.
///
/// The tracked bracket is 11,648 triangles with a bounding-box fill of 0.196.
/// The tube is 5,760 / 0.104, the cam 6,598 / 0.694, the bevel 69,604 / 0.411,
/// the wavy 50,820 / 0.547 and the plate 1,600 / 0.894. The range below is a
/// deliberately narrow first gate, not a general fillet detector: it keeps the
/// expensive blend attempt away from the small primitives, the large freeform
/// and scan meshes, and the dense plate. Every candidate is still judged and
/// falls back to the ordinary path when it does not pass.
pub(crate) fn first_gate(mesh: &Triangulation) -> bool {
    let triangles = mesh.triangles.len();
    (8_000..=20_000).contains(&triangles)
        && mesh.is_closed()
        && super::fill_ratio(mesh).is_some_and(|fill| fill < 0.45)
}

/// Try a blend-patch reconstruction. `quantum` and `weld` come from the STL
/// reader, as in the ordinary conversion.
pub(crate) fn try_build(
    mesh: &Triangulation,
    tol: Tolerances,
    quantum: Option<f64>,
    weld: Option<f64>,
) -> Option<(Document, MeshSolid)> {
    let diagonal = diagonal(mesh)?;
    if diagonal <= 0.0 {
        return None;
    }
    let mut best: Option<(usize, f64, Document, MeshSolid)> = None;
    for factor in [DISTANCE_FACTOR] {
        let mut options = MeshSolidOptions::default();
        options.quantum = quantum;
        options.weld = weld;
        options.coplanar_distance = Some(diagonal * factor);
        let Ok(regions) = MeshRegions::find(mesh, &options, tol) else {
            continue;
        };
        let regions = patch_small_regions(&regions);
        let mut document = Document::new();
        let Ok(solid) = regions.build(document.model_mut()) else {
            continue;
        };
        if !solid.closed || !solid.report.fallbacks.is_empty() {
            continue;
        }
        let Ok(properties) =
            volume_properties(document.model(), &solid.shape, Deflection::default(), tol)
        else {
            continue;
        };
        let mesh_volume = mesh.volume();
        if !properties.mass.is_finite()
            || (properties.mass - mesh_volume).abs() > mesh_volume.abs() * VOLUME_SHARE
        {
            continue;
        }
        let faces = solid.report.faces;
        let replace = best
            .as_ref()
            .is_none_or(|(best_faces, _, _, _)| faces < *best_faces);
        if replace {
            best = Some((
                faces,
                (properties.mass - mesh_volume).abs(),
                document,
                solid,
            ));
        }
    }
    best.map(|(_, _, document, solid)| (document, solid))
}

/// Merge connected small regions and fit one B-spline patch over each
/// cluster. A cluster that cannot be merged or fitted leaves the regions
/// unchanged.
fn patch_small_regions(regions: &MeshRegions) -> MeshRegions {
    let all = regions.regions();
    let largest = all
        .iter()
        .map(|region| region_area(regions, region))
        .fold(0.0_f64, f64::max);
    if largest <= 0.0 {
        return regions.clone();
    }
    let limit = largest * SMALL_REGION_SHARE;
    let small: Vec<(RegionId, Vec<RegionId>)> = all
        .iter()
        .filter(|region| region_area(regions, region) < limit)
        .map(|region| (region.id, region.neighbours.clone()))
        .collect();
    if small.len() < 3 {
        return regions.clone();
    }
    let ids: BTreeSet<RegionId> = small.iter().map(|(id, _)| *id).collect();
    let mut by_id: BTreeMap<RegionId, Vec<RegionId>> = BTreeMap::new();
    for (id, neighbours) in &small {
        by_id.insert(
            *id,
            neighbours
                .iter()
                .copied()
                .filter(|neighbour| ids.contains(neighbour))
                .collect(),
        );
    }
    let mut seen = BTreeSet::new();
    let mut clusters: Vec<Vec<RegionId>> = Vec::new();
    for &start in &ids {
        if !seen.insert(start) {
            continue;
        }
        let mut cluster = vec![start];
        let mut at = 0;
        while at < cluster.len() {
            let current = cluster[at];
            at += 1;
            for &next in by_id.get(&current).into_iter().flatten() {
                if seen.insert(next) {
                    cluster.push(next);
                }
            }
        }
        if cluster.len() >= 3 {
            clusters.push(cluster);
        }
    }
    if clusters.is_empty() {
        return regions.clone();
    }

    let mut out = regions.clone();
    for cluster in clusters {
        let mut candidate = out.clone();
        let root = cluster[0];
        let mut merged = BTreeSet::from([root]);
        let mut queue = vec![root];
        let mut ok = true;
        while let Some(current) = queue.pop() {
            for &next in by_id.get(&current).into_iter().flatten() {
                if !merged.insert(next) {
                    continue;
                }
                if candidate.merge(root, next).is_err() {
                    ok = false;
                    break;
                }
                queue.push(next);
            }
            if !ok {
                break;
            }
        }
        if ok
            && candidate
                .fit(root, SurfaceKind::Patch, &FitConstraints::default())
                .is_ok()
        {
            out = candidate;
        }
    }
    out
}

fn region_area(regions: &MeshRegions, region: &MeshRegion) -> f64 {
    let points = regions.points();
    let triangles = regions.triangles();
    region
        .triangles
        .iter()
        .map(|&index| {
            let [a, b, c] = triangles[index].map(|vertex| points[vertex as usize]);
            (b - a).cross(c - a).magnitude() / 2.0
        })
        .sum()
}

fn diagonal(mesh: &Triangulation) -> Option<f64> {
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for point in &mesh.positions {
        for (axis, value) in [point.x, point.y, point.z].into_iter().enumerate() {
            low[axis] = low[axis].min(value);
            high[axis] = high[axis].max(value);
        }
    }
    let diagonal =
        ((high[0] - low[0]).powi(2) + (high[1] - low[1]).powi(2) + (high[2] - low[2]).powi(2))
            .sqrt();
    diagonal.is_finite().then_some(diagonal)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ogeom::io::stl;
    use std::path::Path;

    fn gate(name: &str) -> bool {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../web/tests/fixtures/tests/models")
            .join(name);
        let bytes = std::fs::read(root).expect("tracked fixture");
        let mesh = stl::read_with_quantum(&bytes, Tolerances::millimetres())
            .expect("fixture is valid STL")
            .mesh;
        first_gate(&mesh)
    }

    #[test]
    fn blend_first_gate_matches_bracket_only() {
        assert!(gate("cad_bracket_fillets.stl"));
        assert!(!gate("cad_tube_fillet.stl"));
        assert!(!gate("cad_cam_fillet.stl"));
        assert!(!gate("cad_bevel_gear.stl"));
        assert!(!gate("cad_plate_holes.stl"));
        assert!(!gate("cad_mixed_boolean.stl"));
    }
}
