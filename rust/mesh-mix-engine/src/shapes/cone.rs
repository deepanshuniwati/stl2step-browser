//! Exact cone and frustum fast path.
//!
//! A cone's cap normals give its axis; the cap rim gives a circle centre and
//! radius; the far end is either the other circle or the apex. Every vertex
//! and facet is then checked against that one surface before anything is
//! built, and the exact B-rep is made only from the fitted numbers.

use std::collections::{HashMap, HashSet};
use std::f64::consts::TAU;

use ogeom::algo::{MeshSolid, make_cone};
use ogeom::core::Tolerances;
use ogeom::doc::Document;
use ogeom::math::{Direction, Frame, Point, Vector};
use ogeom::topo::Triangulation;

use super::{ShapeKind, wrap};

/// Facet normals within this angle are one face normal. It is wide enough for
/// the rounding of an STL's single-precision corners and far narrower than
/// the angle between neighbouring facets of a real cone.
const NORMAL_CLUSTER_ANGLE: f64 = 0.01;

/// A cap rim must go most of the way round. A square or triangular pyramid
/// gets this far (its corners sit on a circle) but not past this check.
const MAX_CAP_GAP: f64 = TAU / 6.0 + 1e-6;

/// How far a flat lateral facet's centre may sit inside the exact cone,
/// as a share of the cone's radius. A 64-sided mesh sits about 0.1% inside;
/// a square or octagonal pyramid sits 20% or 5% inside.
const FACET_RADIUS_FRACTION: f64 = 0.02;

/// How far a lateral facet's normal may turn from the exact cone's normal.
/// A coarse pyramid fails the radius check above long before this one, and
/// a real facetted cone stays well within it.
const FACET_NORMAL_ANGLE: f64 = 10.0 * std::f64::consts::PI / 180.0;

/// Detectors are allowed to refuse a mesh they are not sure of; `None` here
/// only means the general recogniser runs as before.
pub(crate) fn detect(
    mesh: &Triangulation,
    tol: Tolerances,
) -> Option<(ShapeKind, Document, MeshSolid)> {
    if mesh.triangles.len() < 4 || !mesh.is_closed() {
        return None;
    }
    // A closed, consistently wound shell with positive signed volume has its
    // triangles facing outward.
    if !(mesh.volume() > 0.0) {
        return None;
    }
    let size = diagonal(mesh);
    if !size.is_finite() || size <= 0.0 {
        return None;
    }

    let plane_tol = (size * 1e-6).max(tol.approximation());
    let radius_tol = (size * 1e-5).max(tol.approximation());
    let circle_tol = radius_tol;
    let apex_tol = radius_tol;

    let facets = facets(mesh, size);
    let clusters = clusters(&facets);
    let caps = cap_candidates(mesh, &clusters, plane_tol, radius_tol, circle_tol);

    for cap in caps {
        let Some(verified) = verify(mesh, &cap, tol, plane_tol, radius_tol, circle_tol, apex_tol)
        else {
            continue;
        };
        let direction = Direction::new(verified.axis, tol).ok()?;
        let frame = Frame::new(
            verified.centre,
            direction,
            direction.any_perpendicular(),
            tol,
        )
        .ok()?;
        let mut document = Document::new();
        let built = make_cone(
            document.model_mut(),
            frame,
            verified.low_radius,
            verified.high_radius,
            verified.height,
            tol,
        )
        .ok()?;
        // One conical face; a cap at each end that has a radius. `make_cone`
        // omits the cap at an apex.
        let faces = if verified.high_radius > 0.0 { 3 } else { 2 };
        let (document, solid) = wrap(document, built.shape, mesh.triangles.len(), faces, 1);
        return Some(("cone", document, solid));
    }
    None
}

/// The mesh's overall size, used to turn the detector's relative margins into
/// distances. Every vertex came from the same file, so this scales the
/// rounding allowance the same way for all of them.
fn diagonal(mesh: &Triangulation) -> f64 {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for point in &mesh.positions {
        for (axis, value) in [point.x, point.y, point.z].into_iter().enumerate() {
            lo[axis] = lo[axis].min(value);
            hi[axis] = hi[axis].max(value);
        }
    }
    ((hi[0] - lo[0]).powi(2) + (hi[1] - lo[1]).powi(2) + (hi[2] - lo[2]).powi(2)).sqrt()
}

fn unit(vector: Vector) -> Option<Vector> {
    let length = vector.magnitude();
    if !length.is_finite() || length <= 0.0 {
        return None;
    }
    Some(vector / length)
}

/// Any unit vector perpendicular to `vector`, deterministically.
fn perpendicular(vector: Vector) -> Option<Vector> {
    let reference = if vector.x.abs() <= vector.y.abs() && vector.x.abs() <= vector.z.abs() {
        Vector::X
    } else if vector.y.abs() <= vector.z.abs() {
        Vector::Y
    } else {
        Vector::Z
    };
    unit(vector.cross(reference))
}

struct Facet {
    normal: Vector,
    area: f64,
}

/// Unit normals and areas, `None` for triangles too small to have a reliable
/// normal. A cone's caps are the only large groups of one normal, so the
/// degenerate slivers of a fine mesh must not join those groups.
fn facets(mesh: &Triangulation, size: f64) -> Vec<Option<Facet>> {
    let tiny = size * size * 1e-10;
    let mut out = Vec::with_capacity(mesh.triangles.len());
    for triangle in &mesh.triangles {
        let mut points = [Point::ORIGIN; 3];
        let mut valid = true;
        for (slot, &index) in points.iter_mut().zip(triangle) {
            let Some(&point) = mesh.positions.get(index as usize) else {
                valid = false;
                break;
            };
            *slot = point;
        }
        if !valid {
            out.push(None);
            continue;
        }
        let [a, b, c] = points;
        let cross = (b - a).cross(c - a);
        let area = cross.magnitude() * 0.5;
        if !area.is_finite() || area <= tiny {
            out.push(None);
            continue;
        }
        match unit(cross) {
            Some(normal) => out.push(Some(Facet { normal, area })),
            None => out.push(None),
        }
    }
    out
}

struct Cluster {
    normal: Vector,
    weight: f64,
    triangles: Vec<usize>,
}

fn clusters(facets: &[Option<Facet>]) -> Vec<Cluster> {
    let cos = NORMAL_CLUSTER_ANGLE.cos();
    // A grid on the direction sphere keeps this linear on a dense scan. The
    // cell is half the merge angle, and the 27 cells round a point cover
    // every normal that could merge with it.
    let scale = 1.0 / (NORMAL_CLUSTER_ANGLE * 0.5);
    let cell = |normal: Vector| {
        (
            (normal.x * scale).floor() as i32,
            (normal.y * scale).floor() as i32,
            (normal.z * scale).floor() as i32,
        )
    };
    let mut buckets: HashMap<(i32, i32, i32), Vec<usize>> = HashMap::new();
    let mut out: Vec<Cluster> = Vec::new();
    for (index, facet) in facets.iter().enumerate() {
        let Some(facet) = facet else {
            continue;
        };
        let key = cell(facet.normal);
        let mut placed = false;
        'search: for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let Some(candidates) = buckets.get(&(key.0 + dx, key.1 + dy, key.2 + dz))
                    else {
                        continue;
                    };
                    for &cluster in candidates {
                        if out[cluster].normal.dot(facet.normal) < cos {
                            continue;
                        }
                        let weight = out[cluster].weight + facet.area;
                        let sum =
                            out[cluster].normal * out[cluster].weight + facet.normal * facet.area;
                        let Some(normal) = unit(sum) else {
                            continue;
                        };
                        out[cluster].normal = normal;
                        out[cluster].weight = weight;
                        out[cluster].triangles.push(index);
                        placed = true;
                        break 'search;
                    }
                }
            }
        }
        if !placed {
            let cluster = out.len();
            out.push(Cluster {
                normal: facet.normal,
                weight: facet.area,
                triangles: vec![index],
            });
            buckets.entry(key).or_default().push(cluster);
        }
    }
    out
}

struct Cap {
    normal: Vector,
    centre: Point,
    radius: f64,
    weight: f64,
}

/// Candidate end caps: a coplanar group of at least three facets whose rim is
/// one closed circle. The cap's plane is the plane to measure the solid from.
fn cap_candidates(
    mesh: &Triangulation,
    clusters: &[Cluster],
    plane_tol: f64,
    radius_tol: f64,
    circle_tol: f64,
) -> Vec<Cap> {
    let mut out = Vec::new();
    for cluster in clusters {
        if cluster.triangles.len() < 3 {
            continue;
        }
        // A cheap planarity test first: on a dense curved mesh, many normals
        // land in one cell, and allocating a vertex set per cell would be
        // quadratic. Only a coplanar group is worth looking at further.
        let mut sum = Vector::ZERO;
        let mut corners = 0usize;
        let mut valid = true;
        for &triangle in &cluster.triangles {
            for &index in &mesh.triangles[triangle] {
                let Some(point) = mesh.positions.get(index as usize) else {
                    valid = false;
                    break;
                };
                sum = sum + point.to_vector();
                corners += 1;
            }
            if !valid {
                break;
            }
        }
        if !valid || corners < 3 {
            continue;
        }
        let mean = Point::from_vector(sum / corners as f64);
        if cluster.triangles.iter().any(|&triangle| {
            mesh.triangles[triangle].iter().any(|&index| {
                mesh.positions
                    .get(index as usize)
                    .is_none_or(|point| (*point - mean).dot(cluster.normal).abs() > plane_tol)
            })
        }) {
            continue;
        }

        let mut vertices = HashSet::new();
        for &triangle in &cluster.triangles {
            for &index in &mesh.triangles[triangle] {
                vertices.insert(index);
            }
        }
        if vertices.len() < 3 {
            continue;
        }

        let mut edges: HashMap<(u32, u32), u32> = HashMap::new();
        for &triangle in &cluster.triangles {
            let corners = mesh.triangles[triangle];
            for corner in 0..3 {
                let a = corners[corner];
                let b = corners[(corner + 1) % 3];
                let key = if a <= b { (a, b) } else { (b, a) };
                *edges.entry(key).or_default() += 1;
            }
        }
        let mut rim = HashSet::new();
        for (&(a, b), &count) in &edges {
            if count == 1 {
                rim.insert(a);
                rim.insert(b);
            }
        }
        if rim.len() < 3 {
            continue;
        }

        let Some(x) = perpendicular(cluster.normal) else {
            continue;
        };
        let y = cluster.normal.cross(x);
        let points: Vec<(f64, f64)> = rim
            .iter()
            .filter_map(|&index| mesh.positions.get(index as usize))
            .map(|point| {
                let relative = *point - mean;
                (relative.dot(x), relative.dot(y))
            })
            .collect();
        let Some((a, b, radius)) = fit_circle(&points) else {
            continue;
        };
        if !radius.is_finite() || radius <= radius_tol {
            continue;
        }
        if points
            .iter()
            .any(|&(px, py)| ((px - a).hypot(py - b) - radius).abs() > circle_tol)
        {
            continue;
        }
        if !one_full_turn(&points, (a, b)) {
            continue;
        }
        out.push(Cap {
            normal: cluster.normal,
            centre: mean + x * a + y * b,
            radius,
            weight: cluster.weight,
        });
    }
    out.sort_by(|left, right| right.weight.total_cmp(&left.weight));
    out
}

/// The least-squares circle through 2-D points, as `(centre, radius)`.
///
/// This is the algebraic (Kåsa) fit: it is exact for points on a circle and
/// does not iterate, which is all a cap rim needs before its residual is
/// checked. A nearly collinear set has no stable answer and returns `None`.
fn fit_circle(points: &[(f64, f64)]) -> Option<(f64, f64, f64)> {
    let count = points.len() as f64;
    if points.len() < 3 {
        return None;
    }
    let (mut sxx, mut sxy, mut syy) = (0.0, 0.0, 0.0);
    let (mut sx, mut sy) = (0.0, 0.0);
    let (mut bx, mut by, mut b) = (0.0, 0.0, 0.0);
    for &(x, y) in points {
        let r2 = x * x + y * y;
        sxx += x * x;
        sxy += x * y;
        syy += y * y;
        sx += x;
        sy += y;
        bx += x * r2;
        by += y * r2;
        b += r2;
    }
    // x² + y² = 2a x + 2b y + c, solved for (2a, 2b, c).
    let solution = solve3(
        [[sxx, sxy, sx, bx], [sxy, syy, sy, by], [sx, sy, count, b]],
        radius_scale(points),
    )?;
    let (a, b, c) = (solution[0] * 0.5, solution[1] * 0.5, solution[2]);
    let square = c + a * a + b * b;
    if !square.is_finite() || square <= 0.0 {
        return None;
    }
    Some((a, b, square.sqrt()))
}

/// A scale for deciding whether `solve3`'s pivot is zero: the spread of the
/// points, not the absolute size of their coordinates.
fn radius_scale(points: &[(f64, f64)]) -> f64 {
    let mut lo = (f64::INFINITY, f64::INFINITY);
    let mut hi = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for &(x, y) in points {
        lo = (lo.0.min(x), lo.1.min(y));
        hi = (hi.0.max(x), hi.1.max(y));
    }
    (hi.0 - lo.0).abs().max((hi.1 - lo.1).abs()).max(1.0)
}

/// Gaussian elimination with partial pivoting on a 3 by 4 augmented matrix.
fn solve3(mut rows: [[f64; 4]; 3], scale: f64) -> Option<[f64; 3]> {
    let threshold = (scale * scale) * 1e-14;
    for column in 0..3 {
        let mut pivot = column;
        for row in (column + 1)..3 {
            if rows[row][column].abs() > rows[pivot][column].abs() {
                pivot = row;
            }
        }
        if !rows[pivot][column].is_finite() || rows[pivot][column].abs() <= threshold {
            return None;
        }
        rows.swap(column, pivot);
        let divisor = rows[column][column];
        for value in &mut rows[column][column..] {
            *value /= divisor;
        }
        for row in 0..3 {
            if row == column {
                continue;
            }
            let factor = rows[row][column];
            for index in column..4 {
                rows[row][index] -= factor * rows[column][index];
            }
        }
    }
    Some([rows[0][3], rows[1][3], rows[2][3]])
}

/// Whether the points go once round the centre with no gap a cap could hide.
fn one_full_turn(points: &[(f64, f64)], centre: (f64, f64)) -> bool {
    let mut angles: Vec<f64> = points
        .iter()
        .map(|&(x, y)| (y - centre.1).atan2(x - centre.0))
        .collect();
    angles.sort_by(f64::total_cmp);
    let mut worst = 0.0_f64;
    for index in 0..angles.len() {
        let next = if index + 1 < angles.len() {
            angles[index + 1]
        } else {
            angles[0] + TAU
        };
        worst = worst.max(next - angles[index]);
    }
    worst <= MAX_CAP_GAP
}

struct Verified {
    centre: Point,
    axis: Vector,
    low_radius: f64,
    high_radius: f64,
    height: f64,
}

/// Measure the whole mesh against one candidate cap's plane and, if every
/// vertex and facet agrees, return the exact cone's numbers.
fn verify(
    mesh: &Triangulation,
    cap: &Cap,
    tol: Tolerances,
    plane_tol: f64,
    radius_tol: f64,
    circle_tol: f64,
    apex_tol: f64,
) -> Option<Verified> {
    let mut axis = cap.normal;
    let mut along: Vec<f64> = mesh
        .positions
        .iter()
        .map(|point| (*point - cap.centre).dot(axis))
        .collect();
    let farthest = along.iter().copied().fold(0.0_f64, |best, value| {
        if value.abs() > best.abs() {
            value
        } else {
            best
        }
    });
    if farthest < 0.0 {
        axis = -axis;
        for value in &mut along {
            *value = -*value;
        }
    }
    let low = along.iter().copied().fold(f64::INFINITY, f64::min);
    let high = along.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    // The chosen cap must be an end cap, not some flat shelf inside the mesh.
    if low < -plane_tol || high <= plane_tol {
        return None;
    }

    let mut high_indices = Vec::new();
    for (index, &value) in along.iter().enumerate() {
        if value >= high - plane_tol {
            high_indices.push(index);
        }
    }
    if high_indices.is_empty() {
        return None;
    }
    let mut high_sum = Vector::ZERO;
    for &index in &high_indices {
        high_sum = high_sum + mesh.positions[index].to_vector();
    }
    let high_mean = Point::from_vector(high_sum / high_indices.len() as f64);
    let spread = high_indices
        .iter()
        .map(|&index| mesh.positions[index].distance(high_mean))
        .fold(0.0_f64, f64::max);

    let apex = spread <= apex_tol;
    let high_radius = if apex {
        0.0
    } else {
        let x = perpendicular(axis)?;
        let y = axis.cross(x);
        let points: Vec<(f64, f64)> = high_indices
            .iter()
            .map(|&index| {
                let relative = mesh.positions[index] - high_mean;
                (relative.dot(x), relative.dot(y))
            })
            .collect();
        let (mut cx, mut cy) = (0.0, 0.0);
        for &(px, py) in &points {
            cx += px;
            cy += py;
        }
        cx /= points.len() as f64;
        cy /= points.len() as f64;
        let farthest_ring = points
            .iter()
            .map(|&(px, py)| (px - cx).hypot(py - cy))
            .fold(0.0_f64, f64::max);
        if farthest_ring <= apex_tol {
            0.0
        } else {
            // A cap's rim is its outermost points; an interior fan vertex or
            // two must not drag the fitted circle in.
            let ring: Vec<(f64, f64)> = points
                .iter()
                .copied()
                .filter(|&(px, py)| (px - cx).hypot(py - cy) >= 0.9 * farthest_ring)
                .collect();
            let (a, b, radius) = fit_circle(&ring)?;
            if !radius.is_finite() || radius <= 0.0 {
                return None;
            }
            if ring
                .iter()
                .any(|&(px, py)| ((px - a).hypot(py - b) - radius).abs() > circle_tol)
            {
                return None;
            }
            if !one_full_turn(&ring, (a, b)) {
                return None;
            }
            let centre = high_mean + x * a + y * b;
            let offset = centre - cap.centre;
            let radial_offset = offset - axis * offset.dot(axis);
            if radial_offset.magnitude() > circle_tol {
                return None;
            }
            for &index in &high_indices {
                let relative = mesh.positions[index] - cap.centre;
                let radial = relative - axis * relative.dot(axis);
                if radial.magnitude() > radius + radius_tol {
                    return None;
                }
            }
            if radius <= apex_tol { 0.0 } else { radius }
        }
    };

    if (cap.radius - high_radius).abs() <= radius_tol.max(tol.confusion()) {
        // Equal radii are a cylinder, which is a different surface and a
        // different fast path.
        return None;
    }
    if cap.radius <= radius_tol && high_radius <= radius_tol {
        return None;
    }

    let height = high;
    let slope = (high_radius - cap.radius) / height;
    let max_radius = cap.radius.max(high_radius);
    let facet_tol = radius_tol.max(max_radius * FACET_RADIUS_FRACTION);
    let cap_normal_cos = NORMAL_CLUSTER_ANGLE.cos();
    let facet_normal_cos = FACET_NORMAL_ANGLE.cos();

    for (index, point) in mesh.positions.iter().enumerate() {
        let value = along[index];
        if value < -plane_tol || value > high + plane_tol {
            return None;
        }
        let relative = *point - cap.centre;
        let radial = relative - axis * value;
        let radius = radial.magnitude();
        if value <= plane_tol {
            if radius > cap.radius + radius_tol {
                return None;
            }
        } else if value >= high - plane_tol {
            if apex {
                if radius > apex_tol {
                    return None;
                }
            } else if radius > high_radius + radius_tol {
                return None;
            }
        } else {
            let expected = cap.radius + slope * value;
            if (radius - expected).abs() > radius_tol {
                return None;
            }
        }
    }

    for triangle in &mesh.triangles {
        let [ia, ib, ic] = *triangle;
        let (Some(&a), Some(&b), Some(&c)) = (
            mesh.positions.get(ia as usize),
            mesh.positions.get(ib as usize),
            mesh.positions.get(ic as usize),
        ) else {
            return None;
        };
        let Some(normal) = unit((b - a).cross(c - a)) else {
            // A zero-area triangle has no normal to verify. It is not a
            // reason to reject the rest of an otherwise exact mesh.
            continue;
        };
        let (ta, tb, tc) = (along[ia as usize], along[ib as usize], along[ic as usize]);
        if ta <= plane_tol && tb <= plane_tol && tc <= plane_tol {
            // The near cap faces away from the body.
            if normal.dot(axis) > -cap_normal_cos {
                return None;
            }
            continue;
        }
        if ta >= high - plane_tol && tb >= high - plane_tol && tc >= high - plane_tol {
            if normal.dot(axis) < cap_normal_cos {
                return None;
            }
            continue;
        }

        let centre = Point::from_vector((a.to_vector() + b.to_vector() + c.to_vector()) / 3.0);
        let centre_along = (ta + tb + tc) / 3.0;
        if centre_along < -plane_tol || centre_along > high + plane_tol {
            return None;
        }
        let relative = centre - cap.centre;
        let radial = relative - axis * centre_along;
        let radius = radial.magnitude();
        let expected = cap.radius + slope * centre_along;
        if (radius - expected).abs() > facet_tol {
            return None;
        }
        if radius > radius_tol {
            let outward = radial / radius;
            let Some(cone_normal) = unit(outward - axis * slope) else {
                return None;
            };
            if normal.dot(cone_normal) < facet_normal_cos {
                return None;
            }
        }
    }

    Some(Verified {
        centre: cap.centre,
        axis,
        low_radius: cap.radius,
        high_radius,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ogeom::algo::{check, make_box, make_cone, make_cylinder, make_sphere};
    use ogeom::math::{Axis, Transform};
    use ogeom::mesh::{Deflection, triangulate};
    use ogeom::topo::{Model, Shape};

    const T: Tolerances = Tolerances::millimetres();

    fn mesh_of(model: &Model, shape: &Shape) -> Triangulation {
        triangulate(
            model,
            shape,
            Deflection::with_chord(0.01).expect("a legal deflection"),
            T,
        )
        .expect("the primitive meshes")
    }

    fn assert_exact(document: &Document, solid: &MeshSolid) {
        let diagnosis = check(document.model(), &solid.shape, T).expect("the built cone checks");
        assert!(diagnosis.is_valid(), "{diagnosis}");
    }

    #[test]
    fn detects_a_pointed_cone() {
        let mut model = Model::new();
        let cone = make_cone(&mut model, Frame::WORLD, 3.0, 0.0, 4.0, T)
            .expect("cone")
            .shape;
        let mesh = mesh_of(&model, &cone);
        let (kind, document, solid) = detect(&mesh, T).expect("a cone is recognised");
        assert_eq!(kind, "cone");
        assert_eq!(solid.report.faces, 2, "one conical side and one cap");
        assert_eq!(solid.report.curved_faces, 1);
        assert!(solid.closed);
        assert_exact(&document, &solid);

        // The same shape built the other way up: the cap's outward normal
        // points along the axis and the body lies behind it.
        let upright = make_cone(&mut model, Frame::WORLD, 0.0, 3.0, 4.0, T)
            .expect("cone with its apex at the origin")
            .shape;
        let mesh = mesh_of(&model, &upright);
        let (kind, _, solid) = detect(&mesh, T).expect("the reversed cone is recognised");
        assert_eq!(kind, "cone");
        assert_eq!(solid.report.faces, 2);
    }

    #[test]
    fn detects_a_frustum_at_any_place() {
        let mut model = Model::new();
        let frustum = make_cone(&mut model, Frame::WORLD, 1.5, 4.0, 6.0, T)
            .expect("frustum")
            .shape;
        let mut mesh = mesh_of(&model, &frustum);
        let axis = Direction::new(Vector::new(1.0, 2.0, 3.0), T).expect("axis");
        let transform = Transform::translation(Vector::new(7.0, -4.0, 3.0))
            * Transform::rotation(Axis::new(Point::ORIGIN, axis), 0.6);
        for point in &mut mesh.positions {
            *point = transform.apply(*point);
        }

        let (kind, document, solid) = detect(&mesh, T).expect("the moved frustum is recognised");
        assert_eq!(kind, "cone");
        assert_eq!(solid.report.faces, 3, "two caps and the conical side");
        assert_eq!(solid.report.curved_faces, 1);
        assert!(solid.closed);
        assert_exact(&document, &solid);
    }

    #[test]
    fn rejects_cylinders_spheres_and_boxes() {
        let mut model = Model::new();
        let cylinder = make_cylinder(&mut model, Frame::WORLD, 5.0, 10.0, T)
            .expect("cylinder")
            .shape;
        let sphere = make_sphere(&mut model, Frame::WORLD, 5.0, T)
            .expect("sphere")
            .shape;
        let block = make_box(&mut model, Frame::WORLD, (20.0, 30.0, 10.0), T)
            .expect("box")
            .shape;
        for (name, shape) in [
            ("cylinder", &cylinder),
            ("sphere", &sphere),
            ("box", &block),
        ] {
            let mesh = mesh_of(&model, shape);
            assert!(detect(&mesh, T).is_none(), "{name} must not pass as a cone");
        }
    }

    #[test]
    fn rejects_a_perturbed_cone() {
        let mut model = Model::new();
        let cone = make_cone(&mut model, Frame::WORLD, 3.0, 0.0, 4.0, T)
            .expect("cone")
            .shape;
        let mut mesh = mesh_of(&model, &cone);
        let apex = mesh
            .positions
            .iter()
            .enumerate()
            .max_by(|left, right| left.1.z.total_cmp(&right.1.z))
            .map(|(index, _)| index)
            .expect("the cone has an apex");
        // Five per cent of the base radius: far outside single-precision slop.
        mesh.positions[apex].x += 0.15;
        assert!(detect(&mesh, T).is_none(), "a bent cone must not pass");

        // The same, but moving a base rim point: the cap is no longer a
        // circle even though every vertex would still lie on a slightly
        // different cone.
        let mut mesh = mesh_of(&model, &cone);
        let rim = mesh
            .positions
            .iter()
            .enumerate()
            .max_by(|left, right| {
                left.1
                    .x
                    .hypot(left.1.y)
                    .total_cmp(&right.1.x.hypot(right.1.y))
            })
            .map(|(index, _)| index)
            .expect("the cone has a base rim");
        mesh.positions[rim].x += 0.15;
        assert!(detect(&mesh, T).is_none(), "a dented base must not pass");
    }

    #[test]
    fn rejects_a_hexagonal_pyramid_whose_corners_lie_on_the_cone() {
        // Six base corners and an apex all sit exactly on a cone of radius
        // three and height four, but the flat side facets do not follow it.
        let mut positions = Vec::new();
        positions.push(Point::new(0.0, 0.0, 4.0));
        for index in 0..6 {
            let angle = index as f64 * TAU / 6.0;
            positions.push(Point::new(3.0 * angle.cos(), 3.0 * angle.sin(), 0.0));
        }
        positions.push(Point::new(0.0, 0.0, 0.0));
        let mut triangles = Vec::new();
        for index in 0..6_u32 {
            let left = 1 + index;
            let right = 1 + (index + 1) % 6;
            triangles.push([left, right, 0]);
            triangles.push([7, right, left]);
        }
        let mesh = Triangulation {
            positions,
            triangles,
            ..Triangulation::new()
        };
        assert!(mesh.is_closed());
        assert!(detect(&mesh, T).is_none(), "flat facets are not a cone");
    }
}
