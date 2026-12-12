//! Recognize a mesh that is one closed cylinder, caps included.
//!
//! The detector works from geometry alone, never from a hint: it finds the
//! axis, fits the radius and the two end planes, and then verifies every
//! vertex, every triangle and the enclosed volume. A mesh that is even
//! slightly more than a cylinder (a taper, a chamfer, a cap that is not
//! flat) leaves the fast path rather than being approximated by one.

use std::collections::{HashMap, HashSet};
use std::f64::consts::{PI, TAU};

use ogeom::algo::{MeshSolid, make_cylinder};
use ogeom::core::Tolerances;
use ogeom::doc::Document;
use ogeom::math::{Direction, Frame, Point, Vector};
use ogeom::topo::Triangulation;

use super::{ShapeKind, wrap};

type Vec3 = [f64; 3];

/// How far a vertex may sit off the ideal surface, relative to the part's
/// diagonal. STL coordinates are single precision (about `1e-7` relative at
/// the largest coordinate), so this leaves room for encoding without letting
/// a real feature through.
const LINEAR_SHARE: f64 = 1e-5;

/// Two normals closer than this are one direction (about `1.4e-4` rad).
const CLUSTER_COS: f64 = 1.0 - 1e-8;

/// How many distinct normals are tried directly as an axis, and how many of
/// the largest take part in cross products. A cylinder's cap normals give the
/// axis directly; a pair of different side normals spans it.
const AXIS_CLUSTERS: usize = 32;
const PAIR_CLUSTERS: usize = 16;

/// The least volume a cylinder may enclose, as a share of `pi r^2 h`.
///
/// A regular polygon with `n` sides standing in for a circle has
/// `(n / 2 pi) sin(2 pi / n)` of the circle's area: 0.961 at 13 sides, 0.827
/// at 6, 0.757 at 5, 0.637 at 4. Requiring 0.8 keeps 6-sided and finer
/// cylinders, and rejects boxes, cones (1/3), spheres (2/3) and tori.
const LEAST_VOLUME_SHARE: f64 = 0.8;

/// An upper bound too: an inscribed faceted cylinder cannot enclose more than
/// the ideal one, and a mesh that does is not what it claims.
const MOST_VOLUME_SHARE: f64 = 1.02;

pub(crate) fn detect(
    mesh: &Triangulation,
    tol: Tolerances,
) -> Option<(ShapeKind, Document, MeshSolid)> {
    if !mesh.is_closed() || mesh.positions.len() < 6 || mesh.triangles.len() < 8 {
        return None;
    }
    let (lo, hi) = bounds(mesh)?;
    let diagonal = norm(sub(hi, lo));
    let largest = lo
        .iter()
        .chain(hi.iter())
        .fold(0.0_f64, |acc, value| acc.max(value.abs()));
    if !diagonal.is_finite() || diagonal <= 0.0 {
        return None;
    }
    // The encoding term matters for a small part placed far from the origin:
    // single precision is relative to the largest coordinate, not the size.
    let linear = (diagonal * LINEAR_SHARE)
        .max(largest * 5e-7)
        .max(tol.confusion());
    let faces = face_data(mesh)?;
    let clusters = normal_clusters(&faces, linear);
    if clusters.is_empty() {
        return None;
    }

    let mut axes: Vec<Vec3> = Vec::new();
    for cluster in clusters.iter().take(AXIS_CLUSTERS) {
        push_axis(&mut axes, cluster.direction);
    }
    let paired = clusters.len().min(PAIR_CLUSTERS);
    for i in 0..paired {
        for j in (i + 1)..paired {
            let span = cross(clusters[i].direction, clusters[j].direction);
            if norm(span) < 1e-3 {
                continue;
            }
            if let Some(axis) = unit(span) {
                push_axis(&mut axes, axis);
            }
        }
    }

    let reference = scale(add(lo, hi), 0.5);
    for candidate in axes {
        let Some(fit) = fit(mesh, &faces, candidate, linear, reference) else {
            continue;
        };
        let Ok(direction) = Direction::new(Vector::from_array(fit.axis), tol) else {
            continue;
        };
        let frame = Frame::about(Point::from_array(fit.base), direction);
        let mut document = Document::new();
        let Ok(built) = make_cylinder(document.model_mut(), frame, fit.radius, fit.height, tol)
        else {
            continue;
        };
        let (document, solid) = wrap(document, built.shape, mesh.triangles.len(), 3, 1);
        return Some(("cylinder", document, solid));
    }
    None
}

/// A cheap necessary-condition check for being a cylinder, in `O(n)` time.
///
/// The full detector clusters face normals, which is fast on a cylinder but
/// minutes on a dense curved mesh with a distinct normal per triangle
/// (measured 38–112 s to reject 500k-triangle spheres and tori, against
/// 0.4 s to accept a dense cylinder). Dense meshes therefore ask this gate
/// first: bucket face areas by quantized unsigned normal direction (a
/// cylinder's caps land in one large bucket and name the axis), then verify
/// every triangle is a cap (normal along the axis, vertices at one end) or
/// lateral (normal across the axis, vertices at one radius, normals spread
/// over at least six azimuths). Passing the gate only earns the full
/// detector, which still verifies everything.
pub(crate) fn could_be_cylinder(mesh: &Triangulation, tol: Tolerances) -> bool {
    if !mesh.is_closed() || mesh.positions.len() < 6 || mesh.triangles.len() < 8 {
        return false;
    }
    let Some((lo, hi)) = bounds(mesh) else {
        return false;
    };
    let diagonal = norm(sub(hi, lo));
    let largest = lo
        .iter()
        .chain(hi.iter())
        .fold(0.0_f64, |acc, value| acc.max(value.abs()));
    if !diagonal.is_finite() || diagonal <= 0.0 {
        return false;
    }
    let linear = (diagonal * LINEAR_SHARE)
        .max(largest * 5e-7)
        .max(tol.confusion());
    let Some(faces) = face_data(mesh) else {
        return false;
    };
    if faces
        .iter()
        .any(|face| face.area <= 0.0 || !face.area.is_finite())
    {
        return false;
    }
    let total_area: f64 = faces.iter().map(|face| face.area).sum();
    if !total_area.is_finite() || total_area <= 0.0 {
        return false;
    }

    let mut buckets: HashMap<(i64, i64, i64), (f64, Vec3)> = HashMap::new();
    for face in &faces {
        let normal = face.normal;
        let sign = match normal.iter().find(|component| component.abs() > 1e-12) {
            Some(component) if *component < 0.0 => -1.0,
            _ => 1.0,
        };
        let direction = scale(normal, sign);
        let key = (
            (direction[0] * 4096.0).round() as i64,
            (direction[1] * 4096.0).round() as i64,
            (direction[2] * 4096.0).round() as i64,
        );
        let entry = buckets.entry(key).or_insert((0.0, [0.0; 3]));
        entry.0 += face.area;
        entry.1 = add(entry.1, scale(direction, face.area));
    }
    let Some(&(best_area, best_sum)) = buckets.values().max_by(|a, b| a.0.total_cmp(&b.0)) else {
        return false;
    };
    // One cap of even a tall cylinder covers far more area than any single
    // direction on a curved surface.
    if best_area < total_area * 0.004 {
        return false;
    }
    let Some(axis) = unit(best_sum) else {
        return false;
    };

    let center = scale(add(lo, hi), 0.5);
    let axis_point = sub(center, scale(axis, dot(center, axis)));
    let frame_of = |point: Vec3| -> (f64, f64) {
        let offset = sub(point, axis_point);
        let along = dot(offset, axis);
        (along, norm(sub(offset, scale(axis, along))))
    };
    let (mut along_lo, mut along_hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for position in &mesh.positions {
        let (along, _) = frame_of(point(*position));
        along_lo = along_lo.min(along);
        along_hi = along_hi.max(along);
    }
    if !along_lo.is_finite() || !along_hi.is_finite() || along_hi - along_lo <= 0.0 {
        return false;
    }

    // ~0.6 degrees of normal slack on top of the encoding share: a faceted
    // cylinder's cap normals are parallel to the axis and its side normals
    // perpendicular to it, up to single-precision coordinates.
    let band = (linear / diagonal).clamp(0.0, 0.01) + 0.01;
    let cap_cos = 1.0 - 0.5 * band * band;
    let axial_tol = (linear * 4.0).max(diagonal * 1e-6);
    // Radius constancy alone passes a box (its corners are concyclic), so
    // also require the side normals to spread around the axis: a cylinder
    // the full detector accepts has at least six sides, a box four.
    let reference = if axis[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let Some(side_u) = unit(cross(axis, reference)) else {
        return false;
    };
    let side_v = cross(axis, side_u);
    let mut lateral_bins: HashSet<i64> = HashSet::new();
    let (mut radial_lo, mut radial_hi) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut lateral, mut caps_lo, mut caps_hi) = (0usize, 0usize, 0usize);
    for (face, triangle) in faces.iter().zip(&mesh.triangles) {
        let mut vertices = [[0.0; 3]; 3];
        for (slot, index) in triangle.iter().enumerate() {
            let Some(position) = mesh.positions.get(*index as usize) else {
                return false;
            };
            vertices[slot] = point(*position);
        }
        let alignment = dot(face.normal, axis).abs();
        if alignment <= band {
            lateral += 1;
            let azimuth = dot(face.normal, side_v).atan2(dot(face.normal, side_u));
            let bin = (((azimuth + PI) / TAU) * 64.0).floor() as i64;
            lateral_bins.insert(bin.rem_euclid(64));
            for vertex in vertices {
                let (_, radius) = frame_of(vertex);
                radial_lo = radial_lo.min(radius);
                radial_hi = radial_hi.max(radius);
            }
        } else if alignment >= cap_cos {
            let (mut near_lo, mut near_hi) = (true, true);
            for vertex in vertices {
                let (along, _) = frame_of(vertex);
                near_lo &= (along - along_lo).abs() <= axial_tol;
                near_hi &= (along - along_hi).abs() <= axial_tol;
            }
            if near_lo && !near_hi {
                caps_lo += 1;
            } else if near_hi && !near_lo {
                caps_hi += 1;
            } else {
                return false;
            }
        } else {
            return false;
        }
    }
    lateral > 0
        && caps_lo > 0
        && caps_hi > 0
        && lateral_bins.len() >= 6
        && radial_hi.is_finite()
        && radial_hi - radial_lo <= 2.0 * axial_tol
}

/// A fitted cylinder: the axis and radius of the lateral surface, the point
/// where the axis meets the bottom cap, and the cap-to-cap height.
struct Fit {
    axis: Vec3,
    base: Vec3,
    radius: f64,
    height: f64,
}

/// A triangle's outward normal, area and centroid.
struct Face {
    normal: Vec3,
    area: f64,
    centroid: Vec3,
}

/// A direction shared by triangles, with the area they cover.
struct Cluster {
    direction: Vec3,
    area: f64,
}

fn face_data(mesh: &Triangulation) -> Option<Vec<Face>> {
    let mut faces = Vec::with_capacity(mesh.triangles.len());
    for triangle in &mesh.triangles {
        let p0 = point(*mesh.positions.get(triangle[0] as usize)?);
        let p1 = point(*mesh.positions.get(triangle[1] as usize)?);
        let p2 = point(*mesh.positions.get(triangle[2] as usize)?);
        let cross = cross(sub(p1, p0), sub(p2, p0));
        let magnitude = norm(cross);
        if !magnitude.is_finite() {
            return None;
        }
        let normal = if magnitude > 0.0 {
            scale(cross, 1.0 / magnitude)
        } else {
            [0.0; 3]
        };
        faces.push(Face {
            normal,
            area: 0.5 * magnitude,
            centroid: scale(add(add(p0, p1), p2), 1.0 / 3.0),
        });
    }
    Some(faces)
}

/// Group face normals that point the same way, ignoring their sign: a
/// cylinder's two caps face opposite ways but share one cluster. The
/// accumulated direction keeps the sign each normal was added with, so the
/// cluster stays a meaningful average instead of cancelling to zero.
fn normal_clusters(faces: &[Face], linear: f64) -> Vec<Cluster> {
    let floor = linear * linear;
    let mut clusters: Vec<Cluster> = Vec::new();
    for face in faces {
        if face.area <= floor {
            continue;
        }
        let mut placed = false;
        for cluster in &mut clusters {
            let alignment = dot(cluster.direction, face.normal);
            if alignment.abs() >= CLUSTER_COS {
                let sign = if alignment >= 0.0 { 1.0 } else { -1.0 };
                let total = cluster.area + face.area;
                let sum = add(
                    scale(cluster.direction, cluster.area),
                    scale(face.normal, sign * face.area),
                );
                if let Some(direction) = unit(sum) {
                    cluster.direction = direction;
                }
                cluster.area = total;
                placed = true;
                break;
            }
        }
        if !placed {
            clusters.push(Cluster {
                direction: face.normal,
                area: face.area,
            });
        }
    }
    clusters.sort_by(|a, b| b.area.total_cmp(&a.area));
    clusters
}

fn push_axis(axes: &mut Vec<Vec3>, direction: Vec3) {
    if !direction.iter().all(|value| value.is_finite()) {
        return;
    }
    if axes
        .iter()
        .any(|other| dot(*other, direction).abs() >= 1.0 - 1e-6)
    {
        return;
    }
    axes.push(direction);
}

/// Test one candidate axis: refine it from the side faces, fit the enclosing
/// circle of the projected vertices, and verify every vertex, triangle and
/// the volume with that axis.
fn fit(
    mesh: &Triangulation,
    faces: &[Face],
    candidate: Vec3,
    linear: f64,
    reference: Vec3,
) -> Option<Fit> {
    let axis = refine_axis(faces, candidate)?;
    let (x, y) = perpendicular_basis(axis);
    // Centre the projection first: a part far from the origin would otherwise
    // lose the circle's small differences to the large absolute coordinates.
    let mut projected: Vec<[f64; 2]> = mesh
        .positions
        .iter()
        .map(|position| {
            let point = point(*position);
            [dot(point, x), dot(point, y)]
        })
        .collect();
    let mut mean = [0.0_f64; 2];
    for point in &projected {
        mean[0] += point[0];
        mean[1] += point[1];
    }
    let count = projected.len() as f64;
    mean[0] /= count;
    mean[1] /= count;
    for point in &mut projected {
        point[0] -= mean[0];
        point[1] -= mean[1];
    }
    let circle = min_enclosing_circle(&projected)?;
    if !circle.radius.is_finite() || circle.radius <= linear {
        return None;
    }
    let radius = circle.radius;
    let centre = add(
        scale(x, mean[0] + circle.centre[0]),
        scale(y, mean[1] + circle.centre[1]),
    );

    let mut low = f64::INFINITY;
    let mut high = f64::NEG_INFINITY;
    for position in &mesh.positions {
        let along = dot(sub(point(*position), centre), axis);
        if !along.is_finite() {
            return None;
        }
        low = low.min(along);
        high = high.max(along);
    }
    let height = high - low;
    if !height.is_finite() || height <= linear {
        return None;
    }

    let radial_tol = linear * 2.0;
    let axial_tol = linear * 2.0;
    let angular_tol = (4.0 * linear / radius).clamp(1e-3, 0.05);
    let parallel = angular_tol.cos();
    let perpendicular = angular_tol.sin();

    struct Vertex {
        along: f64,
        radial: f64,
        angle: f64,
        on_low_cap: bool,
        on_high_cap: bool,
        on_side: bool,
    }

    let mut vertices = Vec::with_capacity(mesh.positions.len());
    for position in &mesh.positions {
        let offset = sub(point(*position), centre);
        let along = dot(offset, axis);
        let radial = norm(sub(offset, scale(axis, along)));
        let on_low_cap = (along - low).abs() <= axial_tol && radial <= radius + radial_tol;
        let on_high_cap = (along - high).abs() <= axial_tol && radial <= radius + radial_tol;
        let on_side = (radial - radius).abs() <= radial_tol
            && along >= low - axial_tol
            && along <= high + axial_tol;
        if !(on_low_cap || on_high_cap || on_side) {
            return None;
        }
        let angle = dot(offset, y).atan2(dot(offset, x));
        vertices.push(Vertex {
            along,
            radial,
            angle,
            on_low_cap,
            on_high_cap,
            on_side,
        });
    }

    // A cylinder's rim is a ring at each cap, and the ring must go round:
    // three points are the fewest that can enclose an area at all, and five
    // angular sectors separate a circle from a box's four corners.
    let mut low_rim = 0;
    let mut high_rim = 0;
    let mut sectors = [false; 24];
    for vertex in &vertices {
        if (vertex.radial - radius).abs() > radial_tol {
            continue;
        }
        if (vertex.along - low).abs() <= axial_tol {
            low_rim += 1;
        }
        if (vertex.along - high).abs() <= axial_tol {
            high_rim += 1;
        }
        let turn = vertex.angle.rem_euclid(TAU) / TAU;
        let sector = ((turn * sectors.len() as f64) as usize).min(sectors.len() - 1);
        sectors[sector] = true;
    }
    if low_rim < 3 || high_rim < 3 {
        return None;
    }
    if sectors.iter().filter(|used| **used).count() < 5 {
        return None;
    }

    for (index, triangle) in mesh.triangles.iter().enumerate() {
        let face = &faces[index];
        let a = &vertices[triangle[0] as usize];
        let b = &vertices[triangle[1] as usize];
        let c = &vertices[triangle[2] as usize];
        let all_low = a.on_low_cap && b.on_low_cap && c.on_low_cap;
        let all_high = a.on_high_cap && b.on_high_cap && c.on_high_cap;
        if all_low || all_high {
            let want = if all_low { -1.0 } else { 1.0 };
            if dot(face.normal, axis) * want < parallel {
                return None;
            }
        } else if a.on_side && b.on_side && c.on_side {
            if dot(face.normal, axis).abs() > perpendicular {
                return None;
            }
            let offset = sub(face.centroid, centre);
            let along = dot(offset, axis);
            let radial = sub(offset, scale(axis, along));
            let distance = norm(radial);
            if distance <= linear {
                return None;
            }
            if dot(scale(radial, 1.0 / distance), face.normal) <= 0.0 {
                return None;
            }
        } else {
            return None;
        }
    }

    let mut six_volume = 0.0;
    for triangle in &mesh.triangles {
        let p0 = sub(point(mesh.positions[triangle[0] as usize]), reference);
        let p1 = sub(point(mesh.positions[triangle[1] as usize]), reference);
        let p2 = sub(point(mesh.positions[triangle[2] as usize]), reference);
        six_volume += dot(p0, cross(p1, p2));
    }
    let volume = six_volume / 6.0;
    let ideal = PI * radius * radius * height;
    if !volume.is_finite() || !ideal.is_finite() || volume <= 0.0 {
        return None;
    }
    let share = volume / ideal;
    if !(LEAST_VOLUME_SHARE..=MOST_VOLUME_SHARE).contains(&share) {
        return None;
    }

    // Use the mean of the rim for the output radius: the enclosing circle is
    // set by three extreme points and can carry their encoding error.
    let mut rim_sum = 0.0;
    let mut rim_count = 0usize;
    for vertex in &vertices {
        if (vertex.radial - radius).abs() <= radial_tol {
            rim_sum += vertex.radial;
            rim_count += 1;
        }
    }
    let fitted_radius = if rim_count >= 3 {
        rim_sum / rim_count as f64
    } else {
        radius
    };
    if !fitted_radius.is_finite() || fitted_radius <= linear {
        return None;
    }

    Some(Fit {
        axis,
        base: add(centre, scale(axis, low)),
        radius: fitted_radius,
        height,
    })
}

/// The direction most nearly perpendicular to all side-like face normals.
///
/// A cylinder's lateral facets all have normals in one plane, so the normal of
/// that plane — the smallest eigenvector of their area-weighted outer
/// products — is the axis. Using every side facet averages away the encoding
/// noise in any one of them.
fn refine_axis(faces: &[Face], candidate: Vec3) -> Option<Vec3> {
    let mut matrix = [[0.0_f64; 3]; 3];
    let mut weight = 0.0_f64;
    for face in faces {
        if face.area <= 0.0 || dot(face.normal, candidate).abs() > 0.5 {
            continue;
        }
        for row in 0..3 {
            for column in 0..3 {
                matrix[row][column] += face.area * face.normal[row] * face.normal[column];
            }
        }
        weight += face.area;
    }
    if weight <= 0.0 {
        return None;
    }
    smallest_eigenvector(matrix)
}

/// The unit eigenvector of a symmetric 3x3 matrix with the smallest
/// eigenvalue, via the closed-form trigonometric solution. A matrix with no
/// preferred direction yields some arbitrary axis; the caller's verification
/// is what turns that into a rejection.
fn smallest_eigenvector(mut matrix: [[f64; 3]; 3]) -> Option<Vec3> {
    // Smith's method for the eigenvalues of a symmetric 3x3 matrix.
    let p1 =
        matrix[0][1] * matrix[0][1] + matrix[0][2] * matrix[0][2] + matrix[1][2] * matrix[1][2];
    let diagonal = [matrix[0][0], matrix[1][1], matrix[2][2]];
    if p1 <= f64::MIN_POSITIVE {
        let (smallest, _) = diagonal
            .iter()
            .enumerate()
            .min_by(|a, b| a.1.total_cmp(b.1))?;
        let mut axis = [0.0; 3];
        axis[smallest] = 1.0;
        return Some(axis);
    }
    let q = (matrix[0][0] + matrix[1][1] + matrix[2][2]) / 3.0;
    let p2 = (matrix[0][0] - q).powi(2)
        + (matrix[1][1] - q).powi(2)
        + (matrix[2][2] - q).powi(2)
        + 2.0 * p1;
    let p = (p2 / 6.0).sqrt();
    if !p.is_finite() || p <= 0.0 {
        return None;
    }
    // B = (A - q I) / p, r = det(B) / 2.
    let b = [
        [(matrix[0][0] - q) / p, matrix[0][1] / p, matrix[0][2] / p],
        [matrix[1][0] / p, (matrix[1][1] - q) / p, matrix[1][2] / p],
        [matrix[2][0] / p, matrix[2][1] / p, (matrix[2][2] - q) / p],
    ];
    let determinant = b[0][0] * (b[1][1] * b[2][2] - b[1][2] * b[2][1])
        - b[0][1] * (b[1][0] * b[2][2] - b[1][2] * b[2][0])
        + b[0][2] * (b[1][0] * b[2][1] - b[1][1] * b[2][0]);
    let r = (determinant / 2.0).clamp(-1.0, 1.0);
    let phi = r.acos() / 3.0;
    let largest = q + 2.0 * p * phi.cos();
    let smallest = q + 2.0 * p * (phi + TAU / 3.0).cos();
    let middle = 3.0 * q - largest - smallest;
    let eigenvalue = smallest.min(middle);
    if !eigenvalue.is_finite() {
        return None;
    }

    // The rows of A - eigenvalue I all lie in the plane perpendicular to the
    // eigenvector, so a cross product of the two best-conditioned rows gives
    // it. Pick the pair with the largest cross product to avoid cancellation.
    matrix[0][0] -= eigenvalue;
    matrix[1][1] -= eigenvalue;
    matrix[2][2] -= eigenvalue;
    let rows = [
        [matrix[0][0], matrix[0][1], matrix[0][2]],
        [matrix[1][0], matrix[1][1], matrix[1][2]],
        [matrix[2][0], matrix[2][1], matrix[2][2]],
    ];
    let pairs = [
        cross(rows[0], rows[1]),
        cross(rows[0], rows[2]),
        cross(rows[1], rows[2]),
    ];
    let (best, magnitude) = pairs
        .iter()
        .map(|value| (*value, norm(*value)))
        .max_by(|a, b| a.1.total_cmp(&b.1))?;
    if magnitude <= 1e-12 {
        return None;
    }
    unit(best)
}

/// Two unit directions perpendicular to `axis` and to each other.
fn perpendicular_basis(axis: Vec3) -> (Vec3, Vec3) {
    let reference = if axis[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let x = unit(sub(reference, scale(axis, dot(reference, axis)))).unwrap_or([1.0, 0.0, 0.0]);
    let y = cross(axis, x);
    (x, y)
}

#[derive(Debug)]
struct Circle {
    centre: [f64; 2],
    radius: f64,
}

/// The smallest circle enclosing every point, by Welzl's incremental
/// algorithm in a deterministic shuffled order so it stays linear in practice.
fn min_enclosing_circle(points: &[[f64; 2]]) -> Option<Circle> {
    let first = *points.first()?;
    let mut order: Vec<usize> = (0..points.len()).collect();
    let mut state = 0x2545_F491_4F6C_DD1D_u64;
    for i in (1..order.len()).rev() {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let j = (state % (i as u64 + 1)) as usize;
        order.swap(i, j);
    }
    let mut circle = Circle {
        centre: first,
        radius: 0.0,
    };
    for (i, &index) in order.iter().enumerate().skip(1) {
        if inside(&circle, points[index]) {
            continue;
        }
        circle = Circle {
            centre: points[index],
            radius: 0.0,
        };
        for (j, &earlier) in order[..i].iter().enumerate() {
            if inside(&circle, points[earlier]) {
                continue;
            }
            circle = pair_circle(points[index], points[earlier]);
            for &oldest in &order[..j] {
                if inside(&circle, points[oldest]) {
                    continue;
                }
                circle = triple_circle(points[index], points[earlier], points[oldest])
                    .unwrap_or_else(|| {
                        widest_pair_circle(points[index], points[earlier], points[oldest])
                    });
            }
        }
    }
    Some(circle)
}

fn inside(circle: &Circle, p: [f64; 2]) -> bool {
    let dx = p[0] - circle.centre[0];
    let dy = p[1] - circle.centre[1];
    dx * dx + dy * dy <= (circle.radius + 1e-12).powi(2)
}

fn pair_circle(a: [f64; 2], b: [f64; 2]) -> Circle {
    let centre = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
    Circle {
        centre,
        radius: ((a[0] - centre[0]).powi(2) + (a[1] - centre[1]).powi(2)).sqrt(),
    }
}

fn triple_circle(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> Option<Circle> {
    let determinant = 2.0 * (a[0] * (b[1] - c[1]) + b[0] * (c[1] - a[1]) + c[0] * (a[1] - b[1]));
    let scale =
        a[0].powi(2) + a[1].powi(2) + b[0].powi(2) + b[1].powi(2) + c[0].powi(2) + c[1].powi(2);
    if determinant.abs() <= 1e-14 * scale.max(1.0) {
        return None;
    }
    let a2 = a[0].powi(2) + a[1].powi(2);
    let b2 = b[0].powi(2) + b[1].powi(2);
    let c2 = c[0].powi(2) + c[1].powi(2);
    let centre = [
        (a2 * (b[1] - c[1]) + b2 * (c[1] - a[1]) + c2 * (a[1] - b[1])) / determinant,
        (a2 * (c[0] - b[0]) + b2 * (a[0] - c[0]) + c2 * (b[0] - a[0])) / determinant,
    ];
    let radius = ((a[0] - centre[0]).powi(2) + (a[1] - centre[1]).powi(2)).sqrt();
    if !centre[0].is_finite() || !centre[1].is_finite() || !radius.is_finite() {
        return None;
    }
    Some(Circle { centre, radius })
}

fn widest_pair_circle(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> Circle {
    let ab = pair_circle(a, b);
    let ac = pair_circle(a, c);
    let bc = pair_circle(b, c);
    let mut best = ab;
    if ac.radius > best.radius {
        best = ac;
    }
    if bc.radius > best.radius {
        best = bc;
    }
    best
}

fn bounds(mesh: &Triangulation) -> Option<(Vec3, Vec3)> {
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    let mut any = false;
    for position in &mesh.positions {
        if !position.is_finite() {
            return None;
        }
        any = true;
        for (axis, value) in position.to_array().into_iter().enumerate() {
            low[axis] = low[axis].min(value);
            high[axis] = high[axis].max(value);
        }
    }
    any.then_some((low, high))
}

fn point(value: Point) -> Vec3 {
    [value.x, value.y, value.z]
}

fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: Vec3, factor: f64) -> Vec3 {
    [a[0] * factor, a[1] * factor, a[2] * factor]
}

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn norm(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}

fn unit(a: Vec3) -> Option<Vec3> {
    let magnitude = norm(a);
    if !magnitude.is_finite() || magnitude <= 0.0 {
        return None;
    }
    Some(scale(a, 1.0 / magnitude))
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;

    use ogeom::algo::{make_box, make_cone, make_sphere, volume_properties};
    use ogeom::mesh::Deflection;
    use ogeom::topo::{Model, Shape};

    use super::*;

    fn tolerance() -> Tolerances {
        Tolerances::millimetres()
    }

    fn triangulated(build: impl FnOnce(&mut Model) -> Shape) -> Triangulation {
        let mut document = Document::new();
        let shape = build(document.model_mut());
        ogeom::mesh::triangulate(document.model(), &shape, Deflection::default(), tolerance())
            .expect("the primitive triangulates")
    }

    fn frame(origin: [f64; 3], axis: [f64; 3], reference: [f64; 3]) -> Frame {
        let tol = tolerance();
        Frame::new(
            Point::from_array(origin),
            Direction::new(Vector::from_array(axis), tol).expect("axis"),
            Direction::new(Vector::from_array(reference), tol).expect("reference"),
            tol,
        )
        .expect("frame")
    }

    fn cylinder_mesh(origin: [f64; 3], axis: [f64; 3], reference: [f64; 3]) -> Triangulation {
        triangulated(|model| {
            make_cylinder(
                model,
                frame(origin, axis, reference),
                10.0,
                20.0,
                tolerance(),
            )
            .expect("cylinder")
            .shape
        })
    }

    /// The same rounding an STL's single-precision coordinates apply.
    fn quantize(mesh: &mut Triangulation) {
        for position in &mut mesh.positions {
            *position = Point::new(
                position.x as f32 as f64,
                position.y as f32 as f64,
                position.z as f32 as f64,
            );
        }
    }

    fn accepted(mesh: &Triangulation, radius: f64, height: f64, centre: [f64; 3]) {
        let (kind, document, solid) =
            detect(mesh, tolerance()).expect("the cylinder is recognised");
        assert_eq!(kind, "cylinder");
        assert!(solid.closed);
        assert_eq!(solid.report.faces, 3);
        assert_eq!(solid.report.curved_faces, 1);
        assert_eq!(solid.report.triangles, mesh.triangles.len());
        let properties = volume_properties(
            document.model(),
            &solid.shape,
            Deflection::default(),
            tolerance(),
        )
        .expect("the built solid measures");
        let expected = PI * radius * radius * height;
        // Quantising the rim to single precision moves the mean radius by a
        // few parts in a million; still far tighter than any real feature.
        assert!(
            (properties.mass - expected).abs() / expected < 1e-6,
            "volume {} should be {expected}",
            properties.mass
        );
        for (got, want) in properties.centre.to_array().into_iter().zip(centre) {
            assert!((got - want).abs() < 1e-6, "centre {got} should be {want}");
        }
    }

    #[test]
    fn exact_cylinder_is_accepted() {
        let mesh = cylinder_mesh([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        accepted(&mesh, 10.0, 20.0, [0.0, 0.0, 10.0]);
    }

    #[test]
    fn rotated_translated_quantized_cylinder_is_accepted() {
        let axis = [1.0, 2.0, 3.0];
        let length = norm(axis);
        let direction = scale(axis, 1.0 / length);
        let origin = [7.0, -4.0, 3.0];
        let mut mesh = cylinder_mesh(origin, axis, [0.0, 0.0, 1.0]);
        quantize(&mut mesh);
        let centre = add(origin, scale(direction, 10.0));
        accepted(&mesh, 10.0, 20.0, centre);
    }

    #[test]
    fn far_from_origin_cylinder_is_accepted() {
        let axis = [1.0, 2.0, 3.0];
        let direction = scale(axis, 1.0 / norm(axis));
        let origin = [1.0e6, -2.0e6, 3.0e6];
        let mesh = cylinder_mesh(origin, axis, [0.0, 0.0, 1.0]);
        let centre = add(origin, scale(direction, 10.0));
        accepted(&mesh, 10.0, 20.0, centre);
    }

    #[test]
    fn sphere_is_rejected() {
        let mesh = triangulated(|model| {
            make_sphere(
                model,
                Frame::about(Point::ORIGIN, Direction::Z),
                10.0,
                tolerance(),
            )
            .expect("sphere")
            .shape
        });
        assert!(detect(&mesh, tolerance()).is_none());
    }

    #[test]
    fn cylinder_gate_accepts_cylinders_and_rejects_sphere_box_and_cone() {
        let mut cylinder = cylinder_mesh([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        quantize(&mut cylinder);
        assert!(could_be_cylinder(&cylinder, tolerance()));

        let mut tilted = cylinder_mesh([3.0, -2.0, 5.0], [1.0, 2.0, 3.0], [0.0, 1.0, 0.0]);
        quantize(&mut tilted);
        assert!(could_be_cylinder(&tilted, tolerance()));

        let mut sphere = triangulated(|model| {
            make_sphere(
                model,
                Frame::about(Point::ORIGIN, Direction::Z),
                10.0,
                tolerance(),
            )
            .expect("sphere")
            .shape
        });
        quantize(&mut sphere);
        assert!(!could_be_cylinder(&sphere, tolerance()));

        let mut cone = triangulated(|model| {
            make_cone(
                model,
                frame([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
                10.0,
                0.0,
                20.0,
                tolerance(),
            )
            .expect("cone")
            .shape
        });
        quantize(&mut cone);
        assert!(!could_be_cylinder(&cone, tolerance()));

        let mut bx = triangulated(|model| {
            make_box(
                model,
                frame([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
                (40.0, 30.0, 20.0),
                tolerance(),
            )
            .expect("box")
            .shape
        });
        quantize(&mut bx);
        assert!(!could_be_cylinder(&bx, tolerance()));
    }

    #[test]
    fn box_is_rejected() {
        let mesh = triangulated(|model| {
            make_box(
                model,
                frame([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
                (40.0, 30.0, 20.0),
                tolerance(),
            )
            .expect("box")
            .shape
        });
        assert!(detect(&mesh, tolerance()).is_none());
    }

    #[test]
    fn cone_is_rejected() {
        let mesh = triangulated(|model| {
            make_cone(
                model,
                frame([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
                10.0,
                0.0,
                20.0,
                tolerance(),
            )
            .expect("cone")
            .shape
        });
        assert!(detect(&mesh, tolerance()).is_none());
    }

    #[test]
    fn inward_wound_cylinder_is_rejected() {
        let mut mesh = cylinder_mesh([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        for triangle in &mut mesh.triangles {
            triangle.swap(1, 2);
        }
        assert!(detect(&mesh, tolerance()).is_none());
    }

    #[test]
    fn perturbed_cylinder_is_rejected() {
        let mut mesh = cylinder_mesh([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let position = &mut mesh.positions[0];
        let offset = [position.x, position.y, 0.0];
        let direction = unit(offset).expect("a rim point");
        *position = Point::new(
            position.x + direction[0] * 0.05,
            position.y + direction[1] * 0.05,
            position.z,
        );
        assert!(detect(&mesh, tolerance()).is_none());
    }

    #[test]
    fn enclosing_circle_is_the_smallest() {
        // A deterministic cloud, plus the exact rim of a 13-gon: the fit is
        // checked against a brute-force search over every pair and triple.
        let mut state = 0x1234_5678_9ABC_DEF0_u64;
        let mut points = Vec::new();
        for index in 0..12 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let angle = TAU * index as f64 / 13.0;
            let jitter = (state % 1000) as f64 * 1e-5;
            points.push([10.0 * angle.cos() + jitter, 10.0 * angle.sin() - jitter]);
        }
        let circle = min_enclosing_circle(&points).expect("a circle");
        for p in &points {
            assert!(inside(&circle, *p), "{p:?} outside {circle:?}");
        }
        let mut best = f64::INFINITY;
        for i in 0..points.len() {
            for j in (i + 1)..points.len() {
                let candidate = pair_circle(points[i], points[j]);
                if points.iter().all(|p| inside(&candidate, *p)) {
                    best = best.min(candidate.radius);
                }
                for k in (j + 1)..points.len() {
                    let Some(candidate) = triple_circle(points[i], points[j], points[k]) else {
                        continue;
                    };
                    if points.iter().all(|p| inside(&candidate, *p)) {
                        best = best.min(candidate.radius);
                    }
                }
            }
        }
        assert!(
            (circle.radius - best).abs() < 1e-9,
            "found {} but brute force found {best}",
            circle.radius
        );
    }
}
