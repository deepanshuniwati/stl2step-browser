//! Detect a single closed rectangular box.
//!
//! The exact form is eight corners, twelve triangles and six planes. That is
//! checked first; a dense triangulation of the same six planes (a CAD export
//! or a scanned box) is accepted by a second pass that verifies every
//! triangle lies on one of the planes and every face's triangles cover its
//! rectangle. A mesh with rounded or chamfered edges, a hole, or any normal
//! off the three axes is left to the general recognizer.

use std::collections::HashMap;

use ogeom::algo::{MeshSolid, make_box};
use ogeom::core::Tolerances;
use ogeom::doc::Document;
use ogeom::math::{Direction, Frame, Point, Vector};
use ogeom::topo::Triangulation;

use super::{ShapeKind, wrap};

/// The six faces of a box, and the twelve triangles that make them.
const FACE_COUNT: usize = 6;
const CORNER_COUNT: usize = 8;
const TRIANGLE_COUNT: usize = 12;

/// How far a triangle normal may stand from the box axis it belongs to.
/// A box's faces are square to each other; storage noise is many orders
/// smaller than this.
const ANGULAR_TOLERANCE: f64 = 1e-4;

/// How far a point may stand off a fitted plane, as a share of the mesh's
/// diagonal. A binary STL stores single precision coordinates, which is
/// well inside this for ordinary part sizes.
const LENGTH_TOLERANCE: f64 = 1e-5;

/// A corner may be this many times the plane slack from where the fitted box
/// puts it. The fitted axes are taken from measured normals, so a corner can
/// sit slightly off the plane intersection for a noisy mesh.
const CORNER_SLACK: f64 = 4.0;

/// Which triangles belong to one of the six planes.
#[derive(Debug, Clone, Copy)]
struct Face {
    /// The fitted axis whose sign selects this face.
    axis: usize,
    /// `+1` for the high face along `axis`, `-1` for the low one.
    sign: f64,
    /// The two triangles covering the face.
    triangles: [usize; 2],
}

pub(crate) fn detect(
    mesh: &Triangulation,
    tol: Tolerances,
) -> Option<(ShapeKind, Document, MeshSolid)> {
    if !mesh.is_closed() {
        return None;
    }
    if mesh.triangles.len() != TRIANGLE_COUNT {
        return detect_dense(mesh, tol);
    }

    let diagonal = diagonal(mesh)?;
    let length_tol = (diagonal * LENGTH_TOLERANCE).max(tol.confusion() * 100.0);
    let corner_tol = length_tol * CORNER_SLACK;
    if !length_tol.is_finite() || length_tol <= 0.0 {
        return None;
    }

    let (points, triangles) = corners(mesh, corner_tol)?;
    if !edges_are_manifold(&triangles) {
        return None;
    }

    let mut normals = Vec::with_capacity(TRIANGLE_COUNT);
    for triangle in &triangles {
        let [a, b, c] = triangle.map(|index| points[index as usize]);
        let cross = (b - a).cross(c - a);
        let magnitude = cross.magnitude();
        if !magnitude.is_finite() || magnitude <= 0.0 {
            return None;
        }
        normals.push((cross / magnitude, magnitude * 0.5));
    }

    // A consistently wound mesh may face inward as a whole. Its normals still
    // name the same three axes; the sign is read against the enclosed volume.
    let winding = if mesh.volume() >= 0.0 { 1.0 } else { -1.0 };
    let axes = box_axes(&normals, tol)?;
    let faces = group_faces(&normals, &axes, winding)?;
    let (low, high) = verify_faces(&points, &triangles, &faces, &axes, length_tol)?;
    verify_corners(&points, &axes, low, high, corner_tol)?;

    let extents = [high[0] - low[0], high[1] - low[1], high[2] - low[2]];
    if extents
        .iter()
        .any(|value| !value.is_finite() || *value <= length_tol * 10.0)
    {
        return None;
    }
    if !volume_matches(mesh, extents, length_tol) {
        return None;
    }

    let origin = Point::ORIGIN
        + axes[0].vector() * low[0]
        + axes[1].vector() * low[1]
        + axes[2].vector() * low[2];
    let frame = Frame::from_axes(origin, axes[0], axes[1], axes[2], tol).ok()?;

    let mut document = Document::new();
    let built = make_box(
        document.model_mut(),
        frame,
        (extents[0], extents[1], extents[2]),
        tol,
    )
    .ok()?;
    let (document, solid) = wrap(document, built.shape, mesh.triangles.len(), FACE_COUNT, 0);
    Some(("box", document, solid))
}

/// A box tessellated into many coplanar triangles. The exact eight-corner
/// path above only takes the twelve-triangle representation; a dense export
/// can have thousands of triangles on the same six planes.
fn detect_dense(mesh: &Triangulation, tol: Tolerances) -> Option<(ShapeKind, Document, MeshSolid)> {
    if mesh.triangles.len() < TRIANGLE_COUNT {
        return None;
    }
    let diagonal = diagonal(mesh)?;
    let length_tol = (diagonal * LENGTH_TOLERANCE).max(tol.confusion() * 100.0);
    if !length_tol.is_finite() || length_tol <= 0.0 {
        return None;
    }

    // The largest triangle fixes the first axis; the largest triangle square
    // to it fixes the second, and the third follows.
    let mut first: Option<(Vector, f64)> = None;
    for triangle in &mesh.triangles {
        let [a, b, c] = triangle.map(|index| mesh.positions[index as usize]);
        let cross = (b - a).cross(c - a);
        let magnitude = cross.magnitude();
        if !magnitude.is_finite() {
            return None;
        }
        if magnitude <= 0.0 {
            continue;
        }
        let area = magnitude * 0.5;
        if first.is_none_or(|(_, best)| area > best) {
            first = Some((cross / magnitude, area));
        }
    }
    let first_normal = first?.0;

    let mut second: Option<(Vector, f64)> = None;
    for triangle in &mesh.triangles {
        let [a, b, c] = triangle.map(|index| mesh.positions[index as usize]);
        let cross = (b - a).cross(c - a);
        let magnitude = cross.magnitude();
        if !magnitude.is_finite() {
            return None;
        }
        if magnitude <= 0.0 {
            continue;
        }
        let normal = cross / magnitude;
        if normal.dot(first_normal).abs() >= 0.5 {
            continue;
        }
        let area = magnitude * 0.5;
        if second.is_none_or(|(_, best)| area > best) {
            second = Some((normal, area));
        }
    }
    let second_normal = second?.0;

    let first = Direction::new(first_normal, tol).ok()?;
    let second = Direction::new(
        second_normal - first.vector() * first.dot_vector(second_normal),
        tol,
    )
    .ok()?;
    let third = Direction::new(first.cross_vector(second), tol).ok()?;
    let axes = [first, second, third];

    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for point in &mesh.positions {
        for axis in 0..3 {
            let at = axes[axis].dot_vector(point.to_vector());
            low[axis] = low[axis].min(at);
            high[axis] = high[axis].max(at);
        }
    }
    let extents = [high[0] - low[0], high[1] - low[1], high[2] - low[2]];
    if extents
        .iter()
        .any(|value| !value.is_finite() || *value <= length_tol * 10.0)
    {
        return None;
    }

    let winding = if mesh.volume() >= 0.0 { 1.0 } else { -1.0 };
    let cos_tolerance = 1.0 - 0.5 * ANGULAR_TOLERANCE * ANGULAR_TOLERANCE;
    let mut areas = [0.0_f64; FACE_COUNT];
    let mut counts = [0usize; FACE_COUNT];
    for triangle in &mesh.triangles {
        let [a, b, c] = triangle.map(|index| mesh.positions[index as usize]);
        let cross = (b - a).cross(c - a);
        let magnitude = cross.magnitude();
        if !magnitude.is_finite() || magnitude <= 0.0 {
            return None;
        }
        let normal = cross / magnitude;
        let area = magnitude * 0.5;
        let dots = [
            axes[0].dot_vector(normal),
            axes[1].dot_vector(normal),
            axes[2].dot_vector(normal),
        ];
        let mut axis = 0;
        for candidate in 1..3 {
            if dots[candidate].abs() > dots[axis].abs() {
                axis = candidate;
            }
        }
        if dots[axis].abs() < cos_tolerance {
            return None;
        }
        for other in 0..3 {
            if other != axis && dots[other].abs() > ANGULAR_TOLERANCE {
                return None;
            }
        }
        let outward = dots[axis] * winding;
        let slot = axis * 2 + usize::from(outward < 0.0);
        let plane = if outward > 0.0 { high[axis] } else { low[axis] };
        let (u, v) = match axis {
            0 => (1, 2),
            1 => (2, 0),
            _ => (0, 1),
        };
        for point in [a, b, c] {
            let at = axes[axis].dot_vector(point.to_vector());
            if (at - plane).abs() > length_tol {
                return None;
            }
            for other in [u, v] {
                let along = axes[other].dot_vector(point.to_vector());
                if along < low[other] - length_tol || along > high[other] + length_tol {
                    return None;
                }
            }
        }
        areas[slot] += area;
        counts[slot] += 1;
    }
    if counts.iter().any(|&count| count == 0) {
        return None;
    }
    for axis in 0..3 {
        let (u, v) = match axis {
            0 => (1, 2),
            1 => (2, 0),
            _ => (0, 1),
        };
        let expected = extents[u] * extents[v];
        let tolerance = expected * 1e-9 + length_tol * (extents[u] + extents[v]) * 4.0;
        for sign in 0..2 {
            let slot = axis * 2 + sign;
            if (areas[slot] - expected).abs() > tolerance {
                return None;
            }
        }
    }
    if !volume_matches(mesh, extents, length_tol) {
        return None;
    }

    let origin = Point::ORIGIN
        + axes[0].vector() * low[0]
        + axes[1].vector() * low[1]
        + axes[2].vector() * low[2];
    let frame = Frame::from_axes(origin, axes[0], axes[1], axes[2], tol).ok()?;
    let mut document = Document::new();
    let built = make_box(
        document.model_mut(),
        frame,
        (extents[0], extents[1], extents[2]),
        tol,
    )
    .ok()?;
    let (document, solid) = wrap(document, built.shape, mesh.triangles.len(), FACE_COUNT, 0);
    Some(("box", document, solid))
}

/// The diagonal of the mesh's bounding box, or `None` when it is degenerate.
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
    (diagonal.is_finite() && diagonal > 0.0).then_some(diagonal)
}

/// Weld the mesh's vertices to its eight corners, at `reach`.
///
/// The returned points are the corner positions and the triangles index them.
/// More than eight corners means the mesh is not a plain box: an extra
/// tessellation vertex, a chamfer, or a hole all land here.
fn corners(mesh: &Triangulation, reach: f64) -> Option<(Vec<Point>, Vec<[u32; 3]>)> {
    let mut used: Vec<u32> = mesh.triangles.iter().flatten().copied().collect();
    used.sort_unstable();
    used.dedup();
    if used.len() < CORNER_COUNT {
        return None;
    }

    let mut sums: Vec<Vector> = Vec::with_capacity(CORNER_COUNT);
    let mut counts: Vec<usize> = Vec::with_capacity(CORNER_COUNT);
    let mut index = vec![u32::MAX; mesh.positions.len()];
    for &vertex in &used {
        let point = mesh.positions[vertex as usize];
        let mut at = None;
        for candidate in 0..sums.len() {
            let centroid = Point::ORIGIN + sums[candidate] / counts[candidate] as f64;
            if point.distance(centroid) <= reach {
                at = Some(candidate);
                break;
            }
        }
        let corner = match at {
            Some(corner) => corner,
            None => {
                if sums.len() == CORNER_COUNT {
                    return None;
                }
                sums.push(Vector::ZERO);
                counts.push(0);
                sums.len() - 1
            }
        };
        sums[corner] += point.to_vector();
        counts[corner] += 1;
        index[vertex as usize] = corner as u32;
    }
    if sums.len() != CORNER_COUNT {
        return None;
    }

    let points: Vec<Point> = sums
        .iter()
        .zip(&counts)
        .map(|(sum, &count)| Point::ORIGIN + *sum / count as f64)
        .collect();
    for &vertex in &used {
        let point = mesh.positions[vertex as usize];
        let corner = points[index[vertex as usize] as usize];
        if point.distance(corner) > reach * 2.0 {
            return None;
        }
    }
    let triangles = mesh
        .triangles
        .iter()
        .map(|triangle| triangle.map(|vertex| index[vertex as usize]))
        .collect();
    Some((points, triangles))
}

/// True when every undirected edge is used by exactly two triangles that
/// traverse it in opposite directions.
fn edges_are_manifold(triangles: &[[u32; 3]]) -> bool {
    let mut uses: HashMap<(u32, u32), (usize, i64)> = HashMap::new();
    for triangle in triangles {
        for step in 0..3 {
            let (a, b) = (triangle[step], triangle[(step + 1) % 3]);
            let (key, direction) = if a < b { ((a, b), 1) } else { ((b, a), -1) };
            let entry = uses.entry(key).or_insert((0, 0));
            entry.0 += 1;
            entry.1 += direction;
        }
    }
    uses.len() == 18
        && uses
            .values()
            .all(|&(count, balance)| count == 2 && balance == 0)
}

/// Three mutually perpendicular directions, one per pair of box faces.
///
/// The largest triangle fixes the first axis; the largest triangle square to
/// it fixes the second. The third follows. Fitting axes to single triangles
/// is safe here because every triangle on a box face has the same normal.
fn box_axes(normals: &[(Vector, f64)], tol: Tolerances) -> Option<[Direction; 3]> {
    let mut order: Vec<usize> = (0..normals.len()).collect();
    order.sort_by(|&a, &b| normals[b].1.total_cmp(&normals[a].1));

    let (first, _) = normals[*order.first()?];
    let second = order
        .iter()
        .map(|&index| normals[index].0)
        .find(|normal| normal.dot(first).abs() < 0.5)?;
    let first = Direction::new(first, tol).ok()?;
    let second = Direction::new(second - first.vector() * first.dot_vector(second), tol).ok()?;
    let third = Direction::new(first.cross_vector(second), tol).ok()?;
    Some([first, second, third])
}

/// Put every triangle on exactly one of the six planes. A box face carries
/// two triangles; anything else is not a plain box.
fn group_faces(
    normals: &[(Vector, f64)],
    axes: &[Direction; 3],
    winding: f64,
) -> Option<[Face; FACE_COUNT]> {
    let cos_tolerance = 1.0 - 0.5 * ANGULAR_TOLERANCE * ANGULAR_TOLERANCE;
    let mut groups: [Vec<usize>; FACE_COUNT] = std::array::from_fn(|_| Vec::new());
    for (index, (normal, _)) in normals.iter().enumerate() {
        let dots = [
            axes[0].dot_vector(*normal),
            axes[1].dot_vector(*normal),
            axes[2].dot_vector(*normal),
        ];
        let mut axis = 0;
        for candidate in 1..3 {
            if dots[candidate].abs() > dots[axis].abs() {
                axis = candidate;
            }
        }
        if dots[axis].abs() < cos_tolerance {
            return None;
        }
        for other in 0..3 {
            if other != axis && dots[other].abs() > ANGULAR_TOLERANCE {
                return None;
            }
        }
        let outward = dots[axis] * winding;
        let slot = axis * 2 + usize::from(outward < 0.0);
        groups[slot].push(index);
    }
    if groups.iter().any(|group| group.len() != 2) {
        return None;
    }
    Some(std::array::from_fn(|slot| Face {
        axis: slot / 2,
        sign: if slot % 2 == 0 { 1.0 } else { -1.0 },
        triangles: [groups[slot][0], groups[slot][1]],
    }))
}

/// Verify that each face's two triangles lie on one plane, split the face's
/// rectangle along a diagonal, and cover the face's area. Returns the two
/// offsets along each axis.
fn verify_faces(
    points: &[Point],
    triangles: &[[u32; 3]],
    faces: &[Face; FACE_COUNT],
    axes: &[Direction; 3],
    length_tol: f64,
) -> Option<([f64; 3], [f64; 3])> {
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for point in points {
        for axis in 0..3 {
            let at = axes[axis].dot_vector(point.to_vector());
            low[axis] = low[axis].min(at);
            high[axis] = high[axis].max(at);
        }
    }

    let mut covered = [false; TRIANGLE_COUNT];
    for face in faces {
        let plane = if face.sign > 0.0 {
            high[face.axis]
        } else {
            low[face.axis]
        };
        for &index in &face.triangles {
            if covered[index] {
                return None;
            }
            covered[index] = true;
            for &vertex in &triangles[index] {
                let at = axes[face.axis].dot_vector(points[vertex as usize].to_vector());
                if (at - plane).abs() > length_tol {
                    return None;
                }
            }
        }

        let first = triangles[face.triangles[0]];
        let second = triangles[face.triangles[1]];
        let mut union: Vec<u32> = first.iter().chain(second.iter()).copied().collect();
        union.sort_unstable();
        union.dedup();
        if union.len() != 4 {
            return None;
        }
        let shared: Vec<u32> = first
            .iter()
            .filter(|vertex| second.contains(vertex))
            .copied()
            .collect();
        if shared.len() != 2 {
            return None;
        }

        let (u, v) = match face.axis {
            0 => (1, 2),
            1 => (2, 0),
            _ => (0, 1),
        };
        let midpoint = |axis: usize| 0.5 * (low[axis] + high[axis]);
        let coordinate =
            |vertex: u32, axis: usize| axes[axis].dot_vector(points[vertex as usize].to_vector());
        let (a, b) = (shared[0], shared[1]);
        let same_side_u = (coordinate(a, u) > midpoint(u)) == (coordinate(b, u) > midpoint(u));
        let same_side_v = (coordinate(a, v) > midpoint(v)) == (coordinate(b, v) > midpoint(v));
        if same_side_u || same_side_v {
            return None;
        }

        let area = triangle_area(points, first) + triangle_area(points, second);
        let rectangle = (high[u] - low[u]) * (high[v] - low[v]);
        let area_tolerance = length_tol * (high[u] - low[u] + high[v] - low[v]) * 2.0;
        if !area.is_finite() || (area - rectangle).abs() > area_tolerance {
            return None;
        }
    }
    if covered.iter().any(|&used| !used) {
        return None;
    }
    Some((low, high))
}

/// Check that the eight welded corners are exactly the eight combinations of
/// the fitted box's low and high planes.
fn verify_corners(
    points: &[Point],
    axes: &[Direction; 3],
    low: [f64; 3],
    high: [f64; 3],
    corner_tol: f64,
) -> Option<()> {
    let mut seen = [false; CORNER_COUNT];
    for point in points {
        let mut corner = 0;
        for axis in 0..3 {
            let at = axes[axis].dot_vector(point.to_vector());
            let at_low = (at - low[axis]).abs() <= corner_tol;
            let at_high = (at - high[axis]).abs() <= corner_tol;
            if at_low == at_high {
                return None;
            }
            if at_high {
                corner |= 1 << axis;
            }
        }
        if seen[corner] {
            return None;
        }
        seen[corner] = true;
    }
    seen.iter().all(|&found| found).then_some(())
}

/// The signed volume must be the fitted box's volume. This catches a surface
/// that folds over itself while still using the eight corners and twelve
/// triangles.
fn volume_matches(mesh: &Triangulation, extents: [f64; 3], length_tol: f64) -> bool {
    let expected = extents[0] * extents[1] * extents[2];
    let area = extents[0] * extents[1] + extents[1] * extents[2] + extents[2] * extents[0];
    let tolerance = expected * 1e-5 + length_tol * area * 4.0;
    let actual = mesh.volume().abs();
    actual.is_finite() && (actual - expected).abs() <= tolerance
}

fn triangle_area(points: &[Point], triangle: [u32; 3]) -> f64 {
    let [a, b, c] = triangle.map(|index| points[index as usize]);
    (b - a).cross(c - a).magnitude() * 0.5
}

#[cfg(test)]
mod tests {
    use super::*;
    use ogeom::algo::{
        Built, make_cylinder, make_polyhedron, make_sphere, make_torus, volume_properties,
    };
    use ogeom::geom::SurfaceGeometry;
    use ogeom::mesh::{Deflection, triangulate};
    use ogeom::topo::{Model, ShapeType, explore_unique};

    fn tol() -> Tolerances {
        Tolerances::millimetres()
    }

    fn mesh_of(build: impl FnOnce(&mut Model) -> Built) -> Triangulation {
        let mut document = Document::new();
        let built = build(document.model_mut());
        triangulate(document.model(), &built.shape, Deflection::default(), tol()).unwrap()
    }

    fn box_mesh(frame: Frame, size: (f64, f64, f64)) -> Triangulation {
        mesh_of(|model| make_box(model, frame, size, tol()).unwrap())
    }

    /// The twelve-triangle box with every face split into a grid, to stand
    /// in for a dense export of the same six planes.
    fn dense_box_mesh(frame: Frame) -> Triangulation {
        let mesh = box_mesh(frame, (40.0, 30.0, 20.0));
        let steps = 4usize;
        let mut positions = Vec::new();
        let mut triangles = Vec::new();
        for triangle in &mesh.triangles {
            let [a, b, c] = triangle.map(|index| mesh.positions[index as usize]);
            let mut ids = vec![vec![0u32; steps + 1]; steps + 1];
            for i in 0..=steps {
                for j in 0..=(steps - i) {
                    #[allow(clippy::cast_precision_loss)]
                    let along_b = i as f64 / steps as f64;
                    #[allow(clippy::cast_precision_loss)]
                    let along_c = j as f64 / steps as f64;
                    let point = a + (b - a) * along_b + (c - a) * along_c;
                    ids[i][j] = positions.len() as u32;
                    positions.push(point);
                }
            }
            for i in 0..steps {
                for j in 0..=(steps - i) {
                    if i + j < steps {
                        triangles.push([ids[i][j], ids[i + 1][j], ids[i][j + 1]]);
                    }
                    if i + j + 1 < steps {
                        triangles.push([ids[i + 1][j], ids[i + 1][j + 1], ids[i][j + 1]]);
                    }
                }
            }
        }
        Triangulation {
            positions,
            triangles,
            ..Triangulation::default()
        }
        .welded(tol())
    }

    #[test]
    fn detects_a_dense_box() {
        let mesh = dense_box_mesh(Frame::WORLD);
        assert!(mesh.triangles.len() > TRIANGLE_COUNT);
        let (kind, document, solid) = detect(&mesh, tol()).expect("dense box is detected");
        assert_eq!(kind, "box");
        assert_eq!(solid.report.faces, 6);
        assert_eq!(solid.report.triangles, mesh.triangles.len());
        let mass = volume_properties(document.model(), &solid.shape, Deflection::default(), tol())
            .unwrap()
            .mass;
        assert!((mass - 24_000.0).abs() < 1e-6, "{mass}");
    }

    #[test]
    fn detects_a_rotated_dense_box() {
        let z = Direction::from_coords(1.0, 2.0, 3.0, tol()).unwrap();
        let frame = Frame::new(Point::new(7.0, -4.0, 3.0), z, Direction::X, tol()).unwrap();
        let mesh = dense_box_mesh(frame);
        let (kind, _document, solid) = detect(&mesh, tol()).expect("rotated dense box");
        assert_eq!(kind, "box");
        assert_eq!(solid.report.faces, 6);
        assert_eq!(solid.report.triangles, mesh.triangles.len());
    }

    #[test]
    fn a_dense_box_with_a_missing_triangle_is_not_a_box() {
        let mut mesh = dense_box_mesh(Frame::WORLD);
        mesh.triangles.pop();
        assert!(detect(&mesh, tol()).is_none());
    }

    fn assert_built_box(mesh: &Triangulation, volume: f64) {
        let (kind, document, solid) = detect(mesh, tol()).expect("box is detected");
        assert_eq!(kind, "box");
        assert!(solid.closed);
        assert_eq!(solid.report.faces, 6);
        assert_eq!(solid.report.curved_faces, 0);
        assert_eq!(solid.report.triangles, 12);

        let faces = explore_unique(document.model(), &solid.shape, ShapeType::Face).unwrap();
        assert_eq!(faces.len(), 6);
        let mut planes = 0;
        for face in &faces {
            let Some(data) = document
                .model()
                .node(face)
                .and_then(|node| node.data().as_face())
            else {
                continue;
            };
            if matches!(
                document.model().geometry().surface(data.surface),
                Some(SurfaceGeometry::Plane(_))
            ) {
                planes += 1;
            }
        }
        assert_eq!(planes, 6);

        let mass = volume_properties(document.model(), &solid.shape, Deflection::default(), tol())
            .unwrap()
            .mass;
        assert!((mass - volume).abs() < volume * 1e-9, "{mass}");
    }

    #[test]
    fn detects_axis_aligned_box() {
        let mesh = box_mesh(Frame::WORLD, (40.0, 30.0, 20.0));
        assert_eq!(mesh.triangles.len(), 12);
        assert_eq!(mesh.positions.len(), 8);
        assert_built_box(&mesh, 24_000.0);
    }

    #[test]
    fn detects_translated_and_rotated_box() {
        let z = Direction::from_coords(1.0, 2.0, 3.0, tol()).unwrap();
        let frame = Frame::new(Point::new(7.0, -4.0, 3.0), z, Direction::X, tol()).unwrap();
        let mesh = box_mesh(frame, (40.0, 30.0, 20.0));
        assert_eq!(mesh.positions.len(), 8);
        assert_built_box(&mesh, 24_000.0);
    }

    #[test]
    fn detects_inside_out_box() {
        let mut mesh = box_mesh(Frame::WORLD, (40.0, 30.0, 20.0));
        for triangle in &mut mesh.triangles {
            triangle.swap(1, 2);
        }
        assert!(mesh.is_closed());
        assert_built_box(&mesh, 24_000.0);
    }

    #[test]
    fn rejects_sphere_cylinder_and_torus() {
        let sphere = mesh_of(|model| {
            make_sphere(
                model,
                Frame::about(Point::new(2.0, 3.0, 4.0), Direction::Z),
                10.0,
                tol(),
            )
            .unwrap()
        });
        let cylinder =
            mesh_of(|model| make_cylinder(model, Frame::WORLD, 10.0, 20.0, tol()).unwrap());
        let torus = mesh_of(|model| make_torus(model, Frame::WORLD, 12.0, 4.0, tol()).unwrap());
        for (name, mesh) in [("sphere", sphere), ("cylinder", cylinder), ("torus", torus)] {
            assert!(mesh.is_closed(), "the {name} mesh is closed");
            assert!(detect(&mesh, tol()).is_none(), "{name} is not a box");
        }
    }

    #[test]
    fn rejects_perturbed_box() {
        let mut mesh = box_mesh(Frame::WORLD, (40.0, 30.0, 20.0));
        let corner = mesh.positions[0];
        mesh.positions[0] = Point::new(corner.x + 0.4, corner.y, corner.z);
        assert!(mesh.is_closed());
        assert!(detect(&mesh, tol()).is_none());
    }

    #[test]
    fn rejects_box_with_cut_corners() {
        let mesh = truncated_box_mesh();
        assert!(mesh.is_closed());
        assert!(detect(&mesh, tol()).is_none());
    }

    /// A box with every corner cut: twenty-four vertices, eight corner
    /// triangles and six octagonal faces. It is closed, convex and nearly a
    /// box, but it is not one.
    fn truncated_box_mesh() -> Triangulation {
        let (a, b, c, cut) = (20.0, 15.0, 10.0, 2.0);
        let mut points = Vec::with_capacity(24);
        for corner in 0..8 {
            let sx = if corner & 1 == 0 { -1.0 } else { 1.0 };
            let sy = if corner & 2 == 0 { -1.0 } else { 1.0 };
            let sz = if corner & 4 == 0 { -1.0 } else { 1.0 };
            points.push(Point::new(sx * (a - cut), sy * b, sz * c));
            points.push(Point::new(sx * a, sy * (b - cut), sz * c));
            points.push(Point::new(sx * a, sy * b, sz * (c - cut)));
        }

        let mut rings = Vec::new();
        for corner in 0..8 {
            rings.push(vec![corner * 3, corner * 3 + 1, corner * 3 + 2]);
        }
        for axis in 0..3 {
            for sign in [-1.0, 1.0] {
                let extent = [a, b, c][axis];
                let mut face: Vec<usize> = (0..24)
                    .filter(|&index| {
                        let at = [points[index].x, points[index].y, points[index].z][axis];
                        (at - sign * extent).abs() <= 1e-12
                    })
                    .collect();
                let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                let centre = |component: usize| {
                    face.iter()
                        .map(|&index| {
                            [points[index].x, points[index].y, points[index].z][component]
                        })
                        .sum::<f64>()
                        / face.len() as f64
                };
                let (cu, cv) = (centre(u), centre(v));
                face.sort_by(|&i, &j| {
                    let pi = [points[i].x, points[i].y, points[i].z];
                    let pj = [points[j].x, points[j].y, points[j].z];
                    (pi[v] - cv)
                        .atan2(pi[u] - cu)
                        .total_cmp(&(pj[v] - cv).atan2(pj[u] - cu))
                });
                rings.push(face);
            }
        }

        let mut document = Document::new();
        let built = make_polyhedron(document.model_mut(), &points, &rings, tol()).unwrap();
        triangulate(document.model(), &built.shape, Deflection::default(), tol()).unwrap()
    }
}
