//! Recognise a plate pierced by a boss, bored through and rounded where the
//! boss leaves the plate: the `cad_tube_fillet` family.
//!
//! The detector measures the solid from the mesh alone. It finds the plate's
//! two large parallel faces and their rectangular rims, reads the boss and
//! bore from the two annular end faces (both rims are circles), recovers the
//! rolling-ball radius of the two joints from the cylinder band's lowest
//! tangent circle, and then checks every mesh vertex against that
//! construction. Only after the whole mesh agrees does it build the plate
//! box, the boss cylinder and the bore with the public `ogeom` builders,
//! fuse/cut them, and round the two joints with `fillet_faces`.
//!
//! Nothing is taken from a world axis or from a fixture's dimensions: the
//! plate frame, the boss axis, the radii, the thickness and the joint radius
//! are all fitted to the mesh. A mesh that is not exactly this construction
//! (a plain plate, a plate with a hole but no boss, a rounded plate edge, a
//! different joint radius on the two sides) fails a check and returns
//! `None`, leaving general recognition as it was.

use std::collections::HashMap;

use ogeom::algo::{
    MeshSolid, face_normal, is_shell_closed, make_box, make_cylinder, make_solid, sew,
    volume_properties,
};
use ogeom::boolean::{cut, cut_fuzzy, cut_seated, fuse};
use ogeom::core::Tolerances;
use ogeom::doc::Document;
use ogeom::fillet::fillet_faces;
use ogeom::geom::SurfaceGeometry;
use ogeom::math::{Direction, Frame, Point, Vector};
use ogeom::mesh::Deflection;
use ogeom::topo::{Shape, ShapeType, Triangulation, explore_unique};

use super::{ShapeKind, wrap};

type Vec3 = [f64; 3];
type Vec2 = [f64; 2];

/// How far a vertex may stand off a fitted surface, as a share of the mesh's
/// bounding-box diagonal. Binary STL stores single-precision coordinates.
const LINEAR_SHARE: f64 = 1e-5;

/// Single precision is relative to the largest coordinate, not the part's own
/// size.
const ENCODING_SHARE: f64 = 2e-7;

/// How many measured tolerances a check may use.
const SLACK: f64 = 4.0;

/// The fewest facets this construction can have: two plate caps, four plate
/// sides, two boss bands, two end annuli and two bore bands.
const LEAST_TRIANGLES: usize = 40;

/// The fewest vertices: a handful on each of the above.
const LEAST_VERTICES: usize = 24;

/// How many plane patches the grouping keeps for inspection. A dense
/// tessellation makes many small planar facets on a cylinder; only the large
/// patches (plate faces, end annuli, plate sides) can matter here.
const MOST_PATCHES: usize = 8192;

/// The most faces the built solid may have. The expected count is 13; allow
/// the kernel to split a seam without calling the result a fast path.
const MOST_FACES: usize = 64;

/// The fewest points a fitted circle may have.
const LEAST_CIRCLE_POINTS: usize = 8;

/// The most points one boundary loop may have.
const MOST_LOOP_POINTS: usize = 4096;

/// A joint radius must be at least this share of the boss radius.
const LEAST_JOINT_SHARE: f64 = 1e-3;

/// The two joints must agree within this share of their mean.
const JOINT_AGREEMENT: f64 = 0.02;

/// The measured solid's volume must match the mesh within this share.
const VOLUME_SHARE: f64 = 0.01;

/// The right angle a plate corner may miss by.
const RIGHT_ANGLE_SIN: f64 = 2e-3;

/// A triangle's outward unit normal and area.
struct Facet {
    normal: Vec3,
    area: f64,
}

/// One coplanar group of facets, with its boundary read later.
struct Patch {
    normal: Vec3,
    offset: f64,
    area: f64,
    triangles: Vec<usize>,
}

/// Everything the mesh says about the part.
pub(crate) struct Tube {
    /// The plate box's bottom corner and unit axes. `plate_z` is the outward
    /// normal of the plate's top face.
    plate_origin: Point,
    plate_x: Vector,
    plate_y: Vector,
    plate_z: Vector,
    plate_size: (f64, f64, f64),
    /// A point on the boss axis at the lower end, the unit axis from the
    /// lower to the upper end, and the axial span.
    axis_point: Point,
    axis: Vector,
    span: f64,
    boss_radius: f64,
    bore_radius: f64,
    /// The outward normal and plane offset of the two plate faces.
    top_normal: Vector,
    top_offset: f64,
    bottom_normal: Vector,
    bottom_offset: f64,
    /// The rolling-ball radius of the two joints.
    joint_radius: f64,
}

pub(crate) fn detect(
    mesh: &Triangulation,
    tol: Tolerances,
) -> Option<(ShapeKind, Document, MeshSolid)> {
    if !mesh.is_closed()
        || mesh.triangles.len() < LEAST_TRIANGLES
        || mesh.positions.len() < LEAST_VERTICES
    {
        return None;
    }
    if mesh
        .positions
        .iter()
        .any(|point| !point.x.is_finite() || !point.y.is_finite() || !point.z.is_finite())
        || mesh
            .triangles
            .iter()
            .flatten()
            .any(|&index| index as usize >= mesh.positions.len())
    {
        return None;
    }
    // The detector builds the solid from the mesh's own winding.
    let volume = mesh.volume();
    if !volume.is_finite() || volume <= 0.0 {
        return None;
    }
    if !one_component(mesh) {
        return None;
    }

    let (low, high) = bounds(mesh)?;
    let diagonal = norm3(sub3(high, low));
    if !diagonal.is_finite() || diagonal <= 0.0 {
        return None;
    }
    let largest = low
        .iter()
        .chain(high.iter())
        .fold(0.0_f64, |acc, value| acc.max(value.abs()));
    let linear = (diagonal * LINEAR_SHARE)
        .max(largest * ENCODING_SHARE)
        .max(tol.confusion());
    if !linear.is_finite() || linear <= 0.0 {
        return None;
    }
    let angular = (8.0 * linear / diagonal).clamp(1e-6, 1e-2);
    let cos_parallel = angular.cos();

    let facets = facet_data(mesh)?;
    let plate = measure(mesh, &facets, linear, diagonal, cos_parallel, tol)?;
    build(mesh, tol, &plate, linear, diagonal, cos_parallel)
}

/// Read the plate, boss, bore and joint radius from the mesh.
fn measure(
    mesh: &Triangulation,
    facets: &[Facet],
    linear: f64,
    diagonal: f64,
    cos_parallel: f64,
    tol: Tolerances,
) -> Option<Tube> {
    let cap_slack = linear * SLACK;
    let area_floor = (linear * linear).max(diagonal * diagonal * 1e-9);
    let patches = plane_patches(mesh, facets, area_floor, cap_slack, cos_parallel);
    if patches.is_empty() || patches.len() > MOST_PATCHES {
        return None;
    }

    // The boss axis and the two radii come from the annular end faces. Both
    // rims of an end face are circles about the same centre; the tube's ends
    // are the pair of such faces farthest apart.
    let mut annuli = Vec::new();
    for (index, patch) in patches.iter().enumerate() {
        let Some(loops) = patch_loops(mesh, patch) else {
            continue;
        };
        if loops.len() != 2 {
            continue;
        }
        let ex = and_perpendiculars(patch.normal);
        let ey = cross(patch.normal, ex);
        let origin = patch.offset_point();
        let mut circles = Vec::new();
        for rim in &loops {
            if rim.len() < LEAST_CIRCLE_POINTS || rim.len() > MOST_LOOP_POINTS {
                break;
            }
            let points: Option<Vec<Vec2>> = rim
                .iter()
                .map(|&vertex| {
                    mesh.positions
                        .get(vertex as usize)
                        .map(|p| chart(*p, origin, ex, ey))
                })
                .collect();
            let points = points?;
            let Some(circle) = fit_circle(&points, cap_slack) else {
                break;
            };
            circles.push(circle);
        }
        if circles.len() != 2 {
            continue;
        }
        let [a, b] = [circles[0], circles[1]];
        let (outer, inner) = if a.2 > b.2 { (a, b) } else { (b, a) };
        if inner.2 <= linear || outer.2 <= inner.2 {
            continue;
        }
        // The two rims must be concentric on the face's own plane.
        if ((outer.0 - inner.0).powi(2) + (outer.1 - inner.1).powi(2)).sqrt() > cap_slack {
            continue;
        }
        annuli.push(Annulus {
            patch: index,
            center: Point::from_array(add3(origin, add3(scale3(ex, outer.0), scale3(ey, outer.1)))),
            outer: outer.2,
            inner: inner.2,
            normal: patch.normal,
        });
    }
    let (low_end, high_end) = farthest_pair(&annuli, linear, cos_parallel)?;
    let span = norm3(sub3(point(high_end.center), point(low_end.center)));
    let axis = unit3(sub3(point(high_end.center), point(low_end.center)))?;
    if dot3(low_end.normal, axis) > -cos_parallel || dot3(high_end.normal, axis) < cos_parallel {
        return None;
    }
    let boss_radius = 0.5 * (low_end.outer + high_end.outer);
    let bore_radius = 0.5 * (low_end.inner + high_end.inner);
    if (low_end.outer - high_end.outer).abs() > boss_radius * 1e-2
        || (low_end.inner - high_end.inner).abs() > bore_radius * 1e-2
        || !(0.0 < bore_radius && bore_radius < boss_radius)
    {
        return None;
    }
    if !(span.is_finite() && span > boss_radius * 0.5) {
        return None;
    }

    // The plate's two faces are the largest coplanar patches with opposite
    // normals. Each has one rectangular outer rim and one inner hole.
    let (top_patch, bottom_patch) = plate_faces(&patches, &annuli, axis, cos_parallel)?;
    let top_corners = rectangle(&patches[top_patch], mesh, cap_slack)?;
    let bottom_corners = rectangle(&patches[bottom_patch], mesh, cap_slack)?;
    let top_normal = Vector::from_array(patches[top_patch].normal);
    let bottom_normal = Vector::from_array(patches[bottom_patch].normal);
    let top_offset = patches[top_patch].offset;
    let bottom_offset = patches[bottom_patch].offset;

    // The top rectangle, in order about its outward normal. The boundary
    // walk follows the cap's triangles, so it is already counter-clockwise
    // about `top_normal`; check it rather than assume.
    let (origin_corner, x_axis, y_axis, size_x, size_y) =
        rectangle_frame(&top_corners, &top_normal, linear, tol)?;
    let thickness = top_offset + bottom_offset;
    if !(thickness.is_finite() && thickness > linear) {
        return None;
    }
    // The bottom face must be the top one moved by exactly the thickness, so
    // the plate is a right prism rather than a wedge.
    let shift = top_normal * -thickness;
    for corner in &top_corners {
        let moved = *corner + shift;
        if !bottom_corners
            .iter()
            .any(|other| other.distance(moved) <= cap_slack * 2.0)
        {
            return None;
        }
    }

    // The boss must pass right through the plate, not merely touch a face.
    for corner in &top_corners {
        let to_corner = sub3(point(*corner), point(low_end.center));
        let along = dot3(to_corner, axis);
        if !(along > cap_slack && along < span - cap_slack) {
            return None;
        }
    }

    // The rolling-ball radius of each joint. The tangent circle on the boss
    // is the lowest curve of the upper cylinder band; its height above the
    // plate face is r * (1 - sin(alpha) * cos(phi)), where phi is measured
    // from the face normal's horizontal component. Every vertex on the boss
    // is at or above that circle, so the smallest ratio is the radius,
    // up to the tessellation's last step before tangency.
    let top_joint = joint_radius(
        mesh,
        axis,
        low_end.center,
        boss_radius,
        top_normal,
        top_offset,
        linear,
    )?;
    let bottom_joint = joint_radius(
        mesh,
        axis,
        low_end.center,
        boss_radius,
        bottom_normal,
        bottom_offset,
        linear,
    )?;
    if (top_joint - bottom_joint).abs() > joint_agreement(top_joint, bottom_joint) {
        return None;
    }
    let joint_radius = 0.5 * (top_joint + bottom_joint);
    if !(joint_radius.is_finite()
        && joint_radius > boss_radius * LEAST_JOINT_SHARE
        && joint_radius < boss_radius)
    {
        return None;
    }

    // The plate's inner rim is the joint's contact curve on the plate face.
    // Its half-width across the boss is the boss radius plus the joint
    // radius. This is an independent check on the radius just measured.
    if !hole_width_matches(
        mesh,
        &patches[top_patch],
        axis,
        low_end.center,
        boss_radius + joint_radius,
        linear,
    )? {
        return None;
    }
    if !hole_width_matches(
        mesh,
        &patches[bottom_patch],
        axis,
        low_end.center,
        boss_radius + joint_radius,
        linear,
    )? {
        return None;
    }

    let plate = Tube {
        plate_origin: origin_corner + top_normal * -thickness,
        plate_x: x_axis,
        plate_y: y_axis,
        plate_z: top_normal,
        plate_size: (size_x, size_y, thickness),
        axis_point: low_end.center,
        axis: Vector::from_array(axis),
        span,
        boss_radius,
        bore_radius,
        top_normal,
        top_offset,
        bottom_normal,
        bottom_offset,
        joint_radius,
    };

    if !vertices_match(mesh, &plate, axis, linear, diagonal) {
        return None;
    }
    // A sharp (or chamfered) joint still lies on the plate and the boss
    // everywhere, so the vertex test alone would accept it. A rolling-ball
    // joint must also have mesh vertices strictly between the plate contact
    // and the boss contact, away from both surfaces.
    let top_axis_dot = dot3(top_normal.to_array(), axis);
    let bottom_axis_dot = dot3(bottom_normal.to_array(), axis);
    let top_sin = (1.0 - top_axis_dot * top_axis_dot).max(0.0).sqrt();
    let bottom_sin = (1.0 - bottom_axis_dot * bottom_axis_dot).max(0.0).sqrt();
    if !joint_band_present(mesh, &plate, axis, top_normal, top_offset, top_sin, linear)
        || !joint_band_present(
            mesh,
            &plate,
            axis,
            bottom_normal,
            bottom_offset,
            bottom_sin,
            linear,
        )
    {
        return None;
    }
    Some(plate)
}

/// Whether the mesh carries a real band of rolling-ball surface on one side
/// of the plate. The band must be off both the plate face and the boss by
/// more than a tessellation step, and on the ball's spine.
fn joint_band_present(
    mesh: &Triangulation,
    tube: &Tube,
    axis: Vec3,
    normal: Vector,
    offset: f64,
    sin_alpha: f64,
    linear: f64,
) -> bool {
    let n = normal.to_array();
    let reach = tube.joint_radius * (1.0 + sin_alpha);
    let low = (linear * 8.0).max(tube.joint_radius * 0.1);
    let high = reach - low;
    if high <= low {
        return false;
    }
    let axis_point = point(tube.axis_point);
    let mut count = 0usize;
    for position in &mesh.positions {
        let p = point(*position);
        let height = dot3(n, p) - offset;
        if height <= low || height >= high {
            continue;
        }
        let from_axis = sub3(p, axis_point);
        let along = dot3(from_axis, axis);
        let radial = sub3(from_axis, scale3(axis, along));
        if (norm3(radial) - tube.boss_radius).abs() <= low {
            continue;
        }
        let Some(residual) = joint_surface_distance(tube, axis, n, sin_alpha, offset, p, linear)
        else {
            continue;
        };
        if residual <= (linear * SLACK).max(tube.joint_radius * 0.02) {
            count += 1;
        }
    }
    count >= 4
}

/// A circle on a planar patch: 2D centre and radius in the patch's chart.
struct Annulus {
    patch: usize,
    center: Point,
    outer: f64,
    inner: f64,
    normal: Vec3,
}

impl Patch {
    fn offset_point(&self) -> Vec3 {
        // Any point in the plane: the offset along the normal from the
        // origin. The chart only needs a point, not a centroid.
        scale3(self.normal, self.offset)
    }
}

/// The two plate faces: the largest pair of opposite, parallel coplanar
/// patches whose normals follow the boss axis, with one of them facing the
/// upper end.
fn plate_faces(
    patches: &[Patch],
    annuli: &[Annulus],
    axis: Vec3,
    cos_parallel: f64,
) -> Option<(usize, usize)> {
    let mut order: Vec<usize> = (0..patches.len()).collect();
    order.sort_unstable_by(|&a, &b| patches[b].area.total_cmp(&patches[a].area));
    let annular: Vec<usize> = annuli.iter().map(|a| a.patch).collect();
    let mut best: Option<(usize, usize)> = None;
    for &a in order.iter().take(16) {
        if annular.contains(&a) {
            continue;
        }
        for &b in order.iter().take(16) {
            if a == b || annular.contains(&b) {
                continue;
            }
            let dot = dot3(patches[a].normal, patches[b].normal);
            if dot > -cos_parallel {
                continue;
            }
            // The plate's faces are large; a side wall is not one, and the
            // opposite-normal requirement already removes coplanar slivers.
            let score = patches[a].area.min(patches[b].area);
            if best.is_none_or(|(x, y)| score > patches[x].area.min(patches[y].area)) {
                best = Some((a, b));
            }
        }
    }
    let (a, b) = best?;
    // Order the pair so the first faces the upper end.
    if dot3(patches[a].normal, axis) > 0.0 {
        Some((a, b))
    } else {
        Some((b, a))
    }
}

/// The plate rim's four corners from a face patch, in the patch's walk order,
/// after removing points that only subdivide a straight side.
fn rectangle(patch: &Patch, mesh: &Triangulation, tolerance: f64) -> Option<Vec<Point>> {
    let loops = patch_loops(mesh, patch)?;
    let ex = and_perpendiculars(patch.normal);
    let ey = cross(patch.normal, ex);
    let origin = patch.offset_point();
    let mut best: Option<(f64, Vec<u32>)> = None;
    for rim in &loops {
        if rim.len() < 4 || rim.len() > MOST_LOOP_POINTS {
            continue;
        }
        let points: Option<Vec<Vec2>> = rim
            .iter()
            .map(|&vertex| {
                mesh.positions
                    .get(vertex as usize)
                    .map(|p| chart(*p, origin, ex, ey))
            })
            .collect();
        let Some(points) = points else { continue };
        let area = signed_area(&points).abs();
        let Some(reduced) = reduce_collinear_2d(points, tolerance) else {
            continue;
        };
        if reduced.len() != 4 || !is_rectangle(&reduced, tolerance) {
            continue;
        }
        if best.as_ref().is_none_or(|(other, _)| area > *other) {
            best = Some((area, rim.clone()));
        }
    }
    let (_, rim_points) = best?;
    let mut corners: Vec<Point> = rim_points
        .iter()
        .filter_map(|&vertex| mesh.positions.get(vertex as usize).copied())
        .collect();
    // Collapse the walk to the four corners, keeping the order.
    let reduced = reduce_collinear_3d(&corners, tolerance);
    if reduced.len() == 4 {
        corners = reduced;
    }
    (corners.len() == 4).then_some(corners)
}

/// The box frame from the top rim: a corner, the two side directions and
/// their lengths. The walk is counter-clockwise about `normal`.
fn rectangle_frame(
    corners: &[Point],
    normal: &Vector,
    tolerance: f64,
    tol: Tolerances,
) -> Option<(Point, Vector, Vector, f64, f64)> {
    let origin = corners[0];
    let first = corners[1] - origin;
    let second = corners[3] - origin;
    let x = Direction::new(first, tol).ok()?.vector();
    let y = normal.cross(x);
    let size_x = first.dot(x);
    let size_y = second.dot(y);
    if !(size_x.is_finite() && size_y.is_finite() && size_x > tolerance && size_y > tolerance) {
        return None;
    }
    // The opposite corner has to close the rectangle.
    let opposite = origin + x * size_x + y * size_y;
    if opposite.distance(corners[2]) > tolerance * SLACK {
        return None;
    }
    let fourth = origin + y * size_y;
    if fourth.distance(corners[3]) > tolerance * SLACK {
        return None;
    }
    Some((origin, x, y, size_x, size_y))
}

/// The joint radius on one plate face.
fn joint_radius(
    mesh: &Triangulation,
    axis: Vec3,
    axis_point: Point,
    boss_radius: f64,
    normal: Vector,
    offset: f64,
    linear: f64,
) -> Option<f64> {
    let n = normal.to_array();
    let axis_dot = dot3(n, axis);
    let sin_alpha = (1.0 - axis_dot * axis_dot).max(0.0).sqrt();
    if sin_alpha <= 1e-3 {
        // The plate is square to the boss: the joint is a torus and the
        // height formula degenerates. This detector does not claim it.
        return None;
    }
    let horizontal = sub3(n, scale3(axis, axis_dot));
    let w = unit3(horizontal)?;
    let radial_tolerance = (linear * SLACK).max(boss_radius * 1e-6);
    let mut least = f64::INFINITY;
    let mut used = vec![false; mesh.positions.len()];
    for triangle in &mesh.triangles {
        for &vertex in triangle {
            used[vertex as usize] = true;
        }
    }
    for (index, position) in mesh.positions.iter().enumerate() {
        if !used[index] {
            continue;
        }
        let p = point(*position);
        let from_axis = sub3(p, point(axis_point));
        let along = dot3(from_axis, axis);
        let radial = sub3(from_axis, scale3(axis, along));
        let radius = norm3(radial);
        if (radius - boss_radius).abs() > radial_tolerance {
            continue;
        }
        let height = dot3(n, p) - offset;
        if height <= 0.0 {
            continue;
        }
        let cos_phi = dot3(scale3(radial, 1.0 / radius), w);
        let denominator = 1.0 - sin_alpha * cos_phi;
        if denominator <= 0.05 {
            continue;
        }
        let ratio = height / denominator;
        if ratio.is_finite() && ratio < least {
            least = ratio;
        }
    }
    least.is_finite().then_some(least)
}

fn joint_agreement(a: f64, b: f64) -> f64 {
    JOINT_AGREEMENT * (0.5 * (a + b)).abs().max(1e-9)
}

/// Whether the plate face's inner rim reaches `wanted` across the boss. The
/// rim is the joint's contact curve; across the untilted direction it is
/// exactly the boss radius plus the joint radius.
fn hole_width_matches(
    mesh: &Triangulation,
    patch: &Patch,
    axis: Vec3,
    axis_point: Point,
    wanted: f64,
    linear: f64,
) -> Option<bool> {
    let loops = patch_loops(mesh, patch)?;
    let axis_dot = dot3(patch.normal, axis);
    let horizontal = sub3(patch.normal, scale3(axis, axis_dot));
    let uphill = unit3(horizontal)?;
    // The untilted horizontal direction: the hole's half-width along it is
    // the boss radius plus the joint radius.
    let across = cross(axis, uphill);
    let origin = patch.offset_point();
    let ex = and_perpendiculars(patch.normal);
    let ey = cross(patch.normal, ex);
    let mut widest: Option<f64> = None;
    for rim in &loops {
        if rim.len() < LEAST_CIRCLE_POINTS {
            continue;
        }
        let points: Option<Vec<Vec2>> = rim
            .iter()
            .map(|&vertex| {
                mesh.positions
                    .get(vertex as usize)
                    .map(|p| chart(*p, origin, ex, ey))
            })
            .collect();
        let Some(points) = points else { continue };
        // The rectangle has four corners after reduction; skip it.
        let Some(reduced) = reduce_collinear_2d(points.clone(), linear) else {
            continue;
        };
        if reduced.len() == 4 && is_rectangle(&reduced, linear) {
            continue;
        }
        // The hole is the loop around the axis. Its half-width along the
        // untilted horizontal direction is measured from the axis.
        let mut extent = 0.0_f64;
        for &vertex in rim {
            let world = point(*mesh.positions.get(vertex as usize)?);
            let from_axis = sub3(world, point(axis_point));
            let along = dot3(from_axis, axis);
            let radial = sub3(from_axis, scale3(axis, along));
            extent = extent.max(dot3(radial, across).abs());
        }
        widest = Some(widest.map_or(extent, |old: f64| old.min(extent)));
    }
    let Some(measured) = widest else {
        return Some(false);
    };
    Some((measured - wanted).abs() <= wanted * 0.05)
}

/// Every used mesh vertex must lie on the measured construction.
fn vertices_match(
    mesh: &Triangulation,
    tube: &Tube,
    axis: Vec3,
    linear: f64,
    diagonal: f64,
) -> bool {
    let plate_slack = (linear * 8.0).max(diagonal * 1e-5);
    let cylinder_slack = (linear * SLACK).max(diagonal * 1e-6);
    let joint_slack = (linear * SLACK).max(tube.joint_radius * 0.01);
    let axis_point = point(tube.axis_point);
    let plate_origin = point(tube.plate_origin);
    let ex = tube.plate_x.to_array();
    let ey = tube.plate_y.to_array();
    let ez = tube.plate_z.to_array();
    let top = tube.top_normal.to_array();
    let bottom = tube.bottom_normal.to_array();
    let top_sin = (1.0 - dot3(top, axis) * dot3(top, axis)).max(0.0).sqrt();
    let bottom_sin = (1.0 - dot3(bottom, axis) * dot3(bottom, axis))
        .max(0.0)
        .sqrt();
    let (size_x, size_y, size_z) = tube.plate_size;

    let mut used = vec![false; mesh.positions.len()];
    for triangle in &mesh.triangles {
        for &vertex in triangle {
            used[vertex as usize] = true;
        }
    }
    for (index, position) in mesh.positions.iter().enumerate() {
        if !used[index] {
            continue;
        }
        let p = point(*position);
        let from_plate = sub3(p, plate_origin);
        let u = dot3(from_plate, ex);
        let v = dot3(from_plate, ey);
        let w = dot3(from_plate, ez);
        let on_box = (u >= -plate_slack
            && u <= size_x + plate_slack
            && v >= -plate_slack
            && v <= size_y + plate_slack
            && w >= -plate_slack
            && w <= size_z + plate_slack)
            && ((u - 0.0).abs() <= plate_slack
                || (u - size_x).abs() <= plate_slack
                || (v - 0.0).abs() <= plate_slack
                || (v - size_y).abs() <= plate_slack
                || (w - 0.0).abs() <= plate_slack
                || (w - size_z).abs() <= plate_slack);
        let from_axis = sub3(p, axis_point);
        let along = dot3(from_axis, axis);
        let radial = sub3(from_axis, scale3(axis, along));
        let radius = norm3(radial);
        let on_boss = (radius - tube.boss_radius).abs() <= cylinder_slack
            && along >= -cylinder_slack
            && along <= tube.span + cylinder_slack;
        let on_bore = (radius - tube.bore_radius).abs() <= cylinder_slack
            && along >= -cylinder_slack
            && along <= tube.span + cylinder_slack;
        let on_end = (along.abs() <= cylinder_slack || (along - tube.span).abs() <= cylinder_slack)
            && radius >= tube.bore_radius - cylinder_slack
            && radius <= tube.boss_radius + cylinder_slack;
        let on_joint = joint_surface_distance(tube, axis, top, top_sin, tube.top_offset, p, linear)
            .is_some_and(|residual| residual <= joint_slack)
            || joint_surface_distance(
                tube,
                axis,
                bottom,
                bottom_sin,
                tube.bottom_offset,
                p,
                linear,
            )
            .is_some_and(|residual| residual <= joint_slack);
        if !(on_box || on_boss || on_bore || on_end || on_joint) {
            return false;
        }
    }
    true
}

/// How far `p` stands from the joint's rolling-ball spine, less the radius.
/// The spine is where the ball centre runs: distance `radius` from the plate
/// face, `boss_radius + radius` from the axis.
#[allow(clippy::too_many_arguments)]
fn joint_surface_distance(
    tube: &Tube,
    axis: Vec3,
    normal: Vec3,
    sin_alpha: f64,
    offset: f64,
    p: Vec3,
    linear: f64,
) -> Option<f64> {
    let height = dot3(normal, p) - offset;
    if height < -linear || height > tube.joint_radius * (1.0 + sin_alpha) + linear {
        return None;
    }
    let rho = tube.boss_radius + tube.joint_radius;
    let e1 = and_perpendiculars3(axis);
    let e2 = cross(axis, e1);
    let axis_point = point(tube.axis_point);
    // The spine's plane is the plate face offset by the radius into the
    // material's empty side: normal . c = offset + radius.
    let target = offset + tube.joint_radius;
    let mut least = f64::INFINITY;
    const SAMPLES: usize = 2048;
    for k in 0..SAMPLES {
        #[allow(clippy::cast_precision_loss)]
        let t = std::f64::consts::TAU * k as f64 / SAMPLES as f64;
        let (sin_t, cos_t) = t.sin_cos();
        let center = add3(
            axis_point,
            add3(scale3(e1, rho * cos_t), scale3(e2, rho * sin_t)),
        );
        // Solve the axial coordinate so the centre sits on the offset plane.
        let base = dot3(normal, center) - offset;
        let a = dot3(normal, axis);
        if a.abs() <= 1e-9 {
            continue;
        }
        let along = (target - offset - base) / a;
        let candidate = add3(center, scale3(axis, along));
        let distance = norm3(sub3(p, candidate));
        if distance < least {
            least = distance;
        }
    }
    least
        .is_finite()
        .then_some((least - tube.joint_radius).abs())
}

/// Build the measured solid and verify it against the mesh.
fn build(
    mesh: &Triangulation,
    tol: Tolerances,
    tube: &Tube,
    linear: f64,
    diagonal: f64,
    cos_parallel: f64,
) -> Option<(ShapeKind, Document, MeshSolid)> {
    let mut document = Document::new();
    let model = document.model_mut();
    let z = Direction::new(tube.plate_z, tol).ok()?;
    let x = Direction::new(tube.plate_x, tol).ok()?;
    let frame = Frame::new(tube.plate_origin, z, x, tol).ok()?;
    let plate = make_box(model, frame, tube.plate_size, tol).ok()?.shape;

    let axis = Direction::new(tube.axis, tol).ok()?;
    let x_reference = Direction::new(
        Vector::from_array(and_perpendiculars3(tube.axis.to_array())),
        tol,
    )
    .ok()?;
    let outer_frame = Frame::new(tube.axis_point, axis, x_reference, tol).ok()?;
    let outer = make_cylinder(model, outer_frame, tube.boss_radius, tube.span, tol)
        .ok()?
        .shape;
    let fused = fuse(model, &plate, &outer, tol).ok()?.shape;

    let margin = (tube.span * 0.1)
        .max(tube.bore_radius * 2.0)
        .max(linear * 100.0);
    let bore_origin = tube.axis_point + tube.axis * -margin;
    let bore_frame = Frame::new(bore_origin, axis, x_reference, tol).ok()?;
    let bore = make_cylinder(
        model,
        bore_frame,
        tube.bore_radius,
        tube.span + 2.0 * margin,
        tol,
    )
    .ok()?
    .shape;
    let base = cut_base(model, &fused, &bore, tol)?;

    // Find the four faces the joints replace.
    let all = explore_unique(model, &base, ShapeType::Face).ok()?;
    let mut top: Option<Shape> = None;
    let mut bottom: Option<Shape> = None;
    let mut boss_faces: Vec<Shape> = Vec::new();
    for face in &all {
        let data = model.node(face)?.data().as_face()?;
        match model.geometry().surface(data.surface) {
            Some(SurfaceGeometry::Plane(_)) => {
                let (_, normal) = face_normal(model, face, tol).ok()?;
                if normal.dot(tube.top_normal) > cos_parallel {
                    top = Some(face.clone());
                } else if normal.dot(tube.bottom_normal) > cos_parallel {
                    bottom = Some(face.clone());
                }
            }
            Some(SurfaceGeometry::Cylinder(cylinder))
                if (cylinder.cylinder().radius() - tube.boss_radius).abs()
                    <= tube.boss_radius * 1e-6 =>
            {
                boss_faces.push(face.clone());
            }
            _ => {}
        }
    }
    let top = top?;
    let bottom = bottom?;
    if boss_faces.len() != 2 {
        return None;
    }
    let axial = |face: &Shape| -> Option<f64> {
        let vertices = explore_unique(model, face, ShapeType::Vertex).ok()?;
        let mut sum = 0.0;
        let mut count = 0usize;
        for vertex in &vertices {
            let p = model.node(vertex)?.data().as_vertex()?.point;
            sum += (p - tube.axis_point).dot(tube.axis);
            count += 1;
        }
        (count > 0).then(|| sum / count as f64)
    };
    let (upper, lower) = if axial(&boss_faces[0])? > axial(&boss_faces[1])? {
        (boss_faces[0].clone(), boss_faces[1].clone())
    } else {
        (boss_faces[1].clone(), boss_faces[0].clone())
    };

    let upper_round = fillet_faces(model, &upper, &top, tube.joint_radius, true, tol).ok()?;
    let lower_round = fillet_faces(model, &lower, &bottom, tube.joint_radius, true, tol).ok()?;
    let replaced = [&top, &bottom, &upper, &lower];
    let mut assembled: Vec<Shape> = all
        .iter()
        .filter(|face| !replaced.iter().any(|other| face.is_same(other)))
        .cloned()
        .collect();
    assembled.extend(explore_unique(model, &upper_round.shape, ShapeType::Face).ok()?);
    assembled.extend(explore_unique(model, &lower_round.shape, ShapeType::Face).ok()?);
    let sewn = sew(model, &assembled, tol).ok()?;
    if sewn.shells.len() != 1 || !sewn.free_edges.is_empty() {
        return None;
    }
    let made = make_solid(model, &sewn.shells).ok()?.shape;
    let shells = explore_unique(model, &made, ShapeType::Shell).ok()?;
    if shells.len() != 1 || !is_shell_closed(model, &shells[0]).ok()? {
        return None;
    }
    let faces = explore_unique(model, &made, ShapeType::Face).ok()?;
    if faces.len() < 3 || faces.len() > MOST_FACES {
        return None;
    }
    let mut curved = 0usize;
    for face in &faces {
        let data = model.node(face)?.data().as_face()?;
        match model.geometry().surface(data.surface) {
            Some(SurfaceGeometry::Plane(_)) => {}
            Some(_) => curved += 1,
            None => return None,
        }
    }
    if curved == 0 {
        return None;
    }
    let properties = volume_properties(model, &made, Deflection::default(), tol).ok()?;
    let mesh_volume = mesh.volume();
    let expected = mesh_volume;
    let tolerance = expected * VOLUME_SHARE + linear * diagonal * diagonal;
    if !properties.mass.is_finite()
        || properties.mass <= 0.0
        || (properties.mass - expected).abs() > tolerance
    {
        return None;
    }
    let (document, solid) = wrap(document, made, mesh.triangles.len(), faces.len(), curved);
    Some(("tube", document, solid))
}

fn cut_base(
    model: &mut ogeom::topo::Model,
    solid: &Shape,
    tool: &Shape,
    tol: Tolerances,
) -> Option<Shape> {
    if let Ok(built) = cut_seated(model, solid, tool, tol) {
        return Some(built.shape);
    }
    if let Ok(built) = cut_fuzzy(model, solid, tool, 1e-4, tol) {
        return Some(built.shape);
    }
    cut(model, solid, tool, tol).ok().map(|built| built.shape)
}

/// Group the facets into coplanar patches. Facets are visited largest first,
/// so a patch's normal and offset come from its largest triangle rather than
/// from a tiny sliver whose coordinates are noisier.
fn plane_patches(
    mesh: &Triangulation,
    facets: &[Facet],
    area_floor: f64,
    slack: f64,
    cos_parallel: f64,
) -> Vec<Patch> {
    let mut order: Vec<usize> = (0..facets.len())
        .filter(|&index| facets[index].area > area_floor)
        .collect();
    order.sort_unstable_by(|&a, &b| facets[b].area.total_cmp(&facets[a].area));
    let mut patches: Vec<Patch> = Vec::new();
    for index in order {
        let normal = facets[index].normal;
        let triangle = mesh.triangles[index];
        let Some(p0) = mesh.positions.get(triangle[0] as usize) else {
            continue;
        };
        let offset = dot3(normal, point(*p0));
        let mut found = None;
        for (patch_index, patch) in patches.iter().enumerate() {
            if dot3(normal, patch.normal) < cos_parallel {
                continue;
            }
            if (offset - patch.offset).abs() > slack {
                continue;
            }
            found = Some(patch_index);
            break;
        }
        match found {
            Some(slot) => {
                patches[slot].triangles.push(index);
                patches[slot].area += facets[index].area;
            }
            None => patches.push(Patch {
                normal,
                offset,
                area: facets[index].area,
                triangles: vec![index],
            }),
        }
    }
    // Refine every patch from its own facets.
    for patch in &mut patches {
        let mut normal = [0.0; 3];
        let mut area = 0.0;
        for &index in &patch.triangles {
            let facet = &facets[index];
            let sign = if dot3(facet.normal, patch.normal) < 0.0 {
                -1.0
            } else {
                1.0
            };
            normal = add3(normal, scale3(facet.normal, sign * facet.area));
            area += facet.area;
        }
        if let Some(unit) = unit3(normal) {
            patch.normal = unit;
        }
        patch.area = area;
        let mut sum = 0.0;
        let mut count = 0usize;
        for &index in &patch.triangles {
            let triangle = mesh.triangles[index];
            if let Some(p) = mesh.positions.get(triangle[0] as usize) {
                sum += dot3(patch.normal, point(*p));
                count += 1;
            }
        }
        if count > 0 {
            patch.offset = sum / count as f64;
        }
    }
    patches
}

/// The boundary loops of one patch, as ordered vertex indices.
fn patch_loops(mesh: &Triangulation, patch: &Patch) -> Option<Vec<Vec<u32>>> {
    let mut uses: HashMap<(u32, u32), (usize, (u32, u32))> = HashMap::new();
    for &index in &patch.triangles {
        let triangle = *mesh.triangles.get(index)?;
        for step in 0..3 {
            let (a, b) = (triangle[step], triangle[(step + 1) % 3]);
            let key = if a < b { (a, b) } else { (b, a) };
            let entry = uses.entry(key).or_insert((0, (a, b)));
            entry.0 += 1;
            if entry.0 > 2 {
                return None;
            }
        }
    }
    let mut next: HashMap<u32, u32> = HashMap::new();
    let mut boundary = 0usize;
    for &(count, (a, b)) in uses.values() {
        if count == 1 {
            boundary += 1;
            if next.insert(a, b).is_some() {
                return None;
            }
        } else if count != 2 {
            return None;
        }
    }
    if boundary < 3 {
        return None;
    }
    let mut loops = Vec::new();
    let mut visited = 0usize;
    let mut seen: std::collections::HashSet<u32> = std::collections::HashSet::new();
    let mut starts: Vec<u32> = next.keys().copied().collect();
    starts.sort_unstable();
    for start in starts {
        if seen.contains(&start) {
            continue;
        }
        let mut loop_vertices = Vec::new();
        let mut current = start;
        loop {
            if next.contains_key(&current) {
                loop_vertices.push(current);
                seen.insert(current);
                visited += 1;
                current = *next.get(&current)?;
                if current == start {
                    break;
                }
            } else {
                return None;
            }
            if loop_vertices.len() > boundary {
                return None;
            }
        }
        loops.push(loop_vertices);
    }
    (visited == boundary).then_some(loops)
}

/// The two annular end faces farthest apart, ordered low end first.
fn farthest_pair(annuli: &[Annulus], linear: f64, cos_parallel: f64) -> Option<(Annulus, Annulus)> {
    let mut best: Option<(f64, usize, usize)> = None;
    for i in 0..annuli.len() {
        for j in (i + 1)..annuli.len() {
            let distance = annuli[i].center.distance(annuli[j].center);
            if distance <= linear || !distance.is_finite() {
                continue;
            }
            if (annuli[i].outer - annuli[j].outer).abs() > annuli[i].outer * 0.02
                || (annuli[i].inner - annuli[j].inner).abs() > annuli[i].inner * 0.02
            {
                continue;
            }
            let direction = sub3(point(annuli[j].center), point(annuli[i].center));
            let Some(unit) = unit3(direction) else {
                continue;
            };
            if dot3(annuli[i].normal, unit).abs() < cos_parallel
                || dot3(annuli[j].normal, unit).abs() < cos_parallel
            {
                continue;
            }
            if best.is_none_or(|(other, _, _)| distance > other) {
                best = Some((distance, i, j));
            }
        }
    }
    let (_, i, j) = best?;
    if annuli[i]
        .normal
        .iter()
        .zip(annuli[j].normal)
        .map(|(a, b)| a * b)
        .sum::<f64>()
        > -0.999
    {
        return None;
    }
    let direction = sub3(point(annuli[j].center), point(annuli[i].center));
    let dir = unit3(direction)?;
    // The outward normal of an end points away from the other end. With
    // `dir` running from i to j, the end whose normal points against `dir`
    // is the one at the far side of `dir`, hence the high end along the
    // axis that runs the other way.
    let (low, high) = if dot3(annuli[i].normal, dir) < 0.0 {
        (annuli[j].clone(), annuli[i].clone())
    } else {
        (annuli[i].clone(), annuli[j].clone())
    };
    let axis = unit3(sub3(point(high.center), point(low.center)))?;
    if dot3(high.normal, axis) < cos_parallel || dot3(low.normal, axis) > -cos_parallel {
        return None;
    }
    Some((low, high))
}

impl Clone for Annulus {
    fn clone(&self) -> Self {
        Annulus {
            patch: self.patch,
            center: self.center,
            outer: self.outer,
            inner: self.inner,
            normal: self.normal,
        }
    }
}

/// The least-squares circle through 2D points: `(cx, cy, radius)`.
fn fit_circle(points: &[Vec2], tolerance: f64) -> Option<(f64, f64, f64)> {
    if points.len() < 3 {
        return None;
    }
    // x^2 + y^2 = 2 a x + 2 b y + c
    let mut normal = [[0.0_f64; 3]; 3];
    let mut rhs = [0.0_f64; 3];
    for point in points {
        let row = [2.0 * point[0], 2.0 * point[1], 1.0];
        let value = point[0] * point[0] + point[1] * point[1];
        for i in 0..3 {
            rhs[i] += row[i] * value;
            for j in 0..3 {
                normal[i][j] += row[i] * row[j];
            }
        }
    }
    let solution = solve3(normal, rhs)?;
    let (cx, cy) = (solution[0], solution[1]);
    let radius = (solution[2] + cx * cx + cy * cy).max(0.0).sqrt();
    if !(radius.is_finite() && radius > tolerance) {
        return None;
    }
    let mut residual = 0.0_f64;
    for point in points {
        let distance = ((point[0] - cx).powi(2) + (point[1] - cy).powi(2)).sqrt();
        residual = residual.max((distance - radius).abs());
    }
    (residual <= tolerance).then_some((cx, cy, radius))
}

fn solve3(mut matrix: [[f64; 3]; 3], mut rhs: [f64; 3]) -> Option<[f64; 3]> {
    for column in 0..3 {
        let mut pivot = column;
        for row in (column + 1)..3 {
            if matrix[row][column].abs() > matrix[pivot][column].abs() {
                pivot = row;
            }
        }
        if matrix[pivot][column].abs() <= 1e-18 {
            return None;
        }
        matrix.swap(column, pivot);
        rhs.swap(column, pivot);
        let lead = matrix[column][column];
        for item in &mut matrix[column] {
            *item /= lead;
        }
        rhs[column] /= lead;
        for row in 0..3 {
            if row == column {
                continue;
            }
            let factor = matrix[row][column];
            for k in 0..3 {
                matrix[row][k] -= factor * matrix[column][k];
            }
            rhs[row] -= factor * rhs[column];
        }
    }
    Some(rhs)
}

/// Whether a closed 4-point walk is a rectangle, to a small angular slack.
fn is_rectangle(points: &[Vec2], tolerance: f64) -> bool {
    if points.len() != 4 {
        return false;
    }
    for index in 0..4 {
        let a = points[index];
        let b = points[(index + 1) % 4];
        let c = points[(index + 2) % 4];
        let first = [b[0] - a[0], b[1] - a[1]];
        let second = [c[0] - b[0], c[1] - b[1]];
        let scale = (first[0] * first[0] + first[1] * first[1]).sqrt()
            * (second[0] * second[0] + second[1] * second[1]).sqrt();
        if scale <= tolerance * tolerance {
            return false;
        }
        let cosine = (first[0] * second[0] + first[1] * second[1]) / scale;
        if cosine.abs() > RIGHT_ANGLE_SIN {
            return false;
        }
    }
    true
}

fn reduce_collinear_2d(points: Vec<Vec2>, tolerance: f64) -> Option<Vec<Vec2>> {
    let mut loop_points = points;
    while loop_points.len() > 3 {
        let count = loop_points.len();
        let mut redundant = None;
        for index in 0..count {
            let previous = loop_points[(index + count - 1) % count];
            let current = loop_points[index];
            let next = loop_points[(index + 1) % count];
            if between_on_straight_line_2d(previous, current, next, tolerance) {
                redundant = Some(index);
                break;
            }
        }
        match redundant {
            Some(index) => {
                loop_points.remove(index);
            }
            None => break,
        }
    }
    (loop_points.len() >= 3).then_some(loop_points)
}

fn between_on_straight_line_2d(start: Vec2, middle: Vec2, end: Vec2, tolerance: f64) -> bool {
    let forward = [middle[0] - start[0], middle[1] - start[1]];
    let onward = [end[0] - middle[0], end[1] - middle[1]];
    let span = [end[0] - start[0], end[1] - start[1]];
    let length = (span[0] * span[0] + span[1] * span[1]).sqrt();
    if length <= tolerance {
        return true;
    }
    let distance = (forward[0] * span[1] - forward[1] * span[0]).abs() / length;
    distance <= tolerance
        && forward[0] * onward[0] + forward[1] * onward[1] > 0.0
        && forward[0] * span[0] + forward[1] * span[1] > 0.0
        && onward[0] * span[0] + onward[1] * span[1] > 0.0
}

fn reduce_collinear_3d(points: &[Point], tolerance: f64) -> Vec<Point> {
    let mut loop_points = points.to_vec();
    while loop_points.len() > 4 {
        let count = loop_points.len();
        let mut redundant = None;
        for index in 0..count {
            let previous = loop_points[(index + count - 1) % count];
            let current = loop_points[index];
            let next = loop_points[(index + 1) % count];
            if between_on_straight_line_3d(previous, current, next, tolerance) {
                redundant = Some(index);
                break;
            }
        }
        match redundant {
            Some(index) => {
                loop_points.remove(index);
            }
            None => break,
        }
    }
    loop_points
}

fn between_on_straight_line_3d(start: Point, middle: Point, end: Point, tolerance: f64) -> bool {
    let forward = sub3(point(middle), point(start));
    let onward = sub3(point(end), point(middle));
    let span = sub3(point(end), point(start));
    let length = norm3(span);
    if length <= tolerance {
        return true;
    }
    let distance = norm3(cross(forward, span)) / length;
    distance <= tolerance && dot3(forward, onward) > 0.0 && dot3(forward, span) > 0.0
}

fn signed_area(points: &[Vec2]) -> f64 {
    let mut sum = 0.0;
    for index in 0..points.len() {
        let a = points[index];
        let b = points[(index + 1) % points.len()];
        sum += a[0] * b[1] - b[0] * a[1];
    }
    0.5 * sum
}

fn chart(p: Point, origin: Vec3, ex: Vec3, ey: Vec3) -> Vec2 {
    let offset = sub3(point(p), origin);
    [dot3(offset, ex), dot3(offset, ey)]
}

fn facet_data(mesh: &Triangulation) -> Option<Vec<Facet>> {
    let mut facets = Vec::with_capacity(mesh.triangles.len());
    for triangle in &mesh.triangles {
        let p0 = point(*mesh.positions.get(triangle[0] as usize)?);
        let p1 = point(*mesh.positions.get(triangle[1] as usize)?);
        let p2 = point(*mesh.positions.get(triangle[2] as usize)?);
        let cross = cross(sub3(p1, p0), sub3(p2, p0));
        let magnitude = norm3(cross);
        if !magnitude.is_finite() {
            return None;
        }
        facets.push(Facet {
            normal: if magnitude > 0.0 {
                scale3(cross, 1.0 / magnitude)
            } else {
                [0.0; 3]
            },
            area: 0.5 * magnitude,
        });
    }
    Some(facets)
}

fn one_component(mesh: &Triangulation) -> bool {
    let mut parent: Vec<usize> = (0..mesh.triangles.len()).collect();
    let mut owner: HashMap<u32, usize> = HashMap::new();
    for (index, triangle) in mesh.triangles.iter().enumerate() {
        for &vertex in triangle {
            match owner.get(&vertex) {
                Some(&other) => union(&mut parent, index, other),
                None => {
                    owner.insert(vertex, index);
                }
            }
        }
    }
    if mesh.triangles.is_empty() {
        return false;
    }
    let first = find(&mut parent, 0);
    (0..mesh.triangles.len()).all(|index| find(&mut parent, index) == first)
}

fn find(parent: &mut [usize], mut index: usize) -> usize {
    while parent[index] != index {
        parent[index] = parent[parent[index]];
        index = parent[index];
    }
    index
}

fn union(parent: &mut [usize], a: usize, b: usize) {
    let (a, b) = (find(parent, a), find(parent, b));
    if a != b {
        parent[b] = a;
    }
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

/// Two unit directions perpendicular to `axis` and to each other.
fn and_perpendiculars(axis: Vec3) -> Vec3 {
    let reference = if axis[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    unit3(sub3(reference, scale3(axis, dot3(reference, axis)))).unwrap_or([1.0, 0.0, 0.0])
}

fn and_perpendiculars3(axis: Vec3) -> Vec3 {
    and_perpendiculars(axis)
}

fn point(value: Point) -> Vec3 {
    [value.x, value.y, value.z]
}

fn add3(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub3(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale3(a: Vec3, factor: f64) -> Vec3 {
    [a[0] * factor, a[1] * factor, a[2] * factor]
}

fn dot3(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn norm3(a: Vec3) -> f64 {
    dot3(a, a).sqrt()
}

fn unit3(a: Vec3) -> Option<Vec3> {
    let magnitude = norm3(a);
    if !magnitude.is_finite() || magnitude <= 0.0 {
        return None;
    }
    Some(scale3(a, 1.0 / magnitude))
}

#[cfg(test)]
mod tests {
    use ogeom::algo::{face_normal, make_box, make_cylinder, make_solid, sew, volume_properties};
    use ogeom::boolean::{cut_seated, fuse};
    use ogeom::fillet::fillet_faces;
    use ogeom::mesh::{Deflection, triangulate};
    use ogeom::topo::{Shape, ShapeType, explore_unique};

    use super::*;

    fn tolerance() -> Tolerances {
        Tolerances::millimetres()
    }

    fn mesh_deflection() -> Deflection {
        Deflection {
            chord: 0.02,
            angular: 0.2,
            ..Deflection::default()
        }
    }

    /// A plate pierced by a boss, bored, optionally rounded at both joints.
    /// The dimensions are deliberately unlike the fixture's.
    fn synthetic_tube(
        plate: (f64, f64, f64),
        tilt: f64,
        boss: f64,
        bore: f64,
        joint: f64,
        span: f64,
        fillets: bool,
    ) -> (Triangulation, f64) {
        let tol = tolerance();
        let (sx, sy, thickness) = plate;
        let (s, c) = tilt.sin_cos();
        let top_normal = Vector::new(0.0, -s, c);
        let x_axis = Vector::new(1.0, 0.0, 0.0);
        let y_axis = top_normal.cross(x_axis);
        let origin =
            Point::ORIGIN + x_axis * (-sx / 2.0) + y_axis * (-sy / 2.0) + top_normal * (-thickness);
        let mut document = Document::new();
        let model = document.model_mut();
        let plate = make_box(
            model,
            Frame::new(
                origin,
                Direction::new(top_normal, tol).unwrap(),
                Direction::new(x_axis, tol).unwrap(),
                tol,
            )
            .unwrap(),
            plate,
            tol,
        )
        .unwrap()
        .shape;
        let outer = make_cylinder(
            model,
            Frame::new(
                Point::new(0.0, 0.0, -span / 2.0),
                Direction::Z,
                Direction::X,
                tol,
            )
            .unwrap(),
            boss,
            span,
            tol,
        )
        .unwrap()
        .shape;
        let fused = fuse(model, &plate, &outer, tol).unwrap().shape;
        let margin = span * 0.1 + bore;
        let bore_tool = make_cylinder(
            model,
            Frame::new(
                Point::new(0.0, 0.0, -span / 2.0 - margin),
                Direction::Z,
                Direction::X,
                tol,
            )
            .unwrap(),
            bore,
            span + 2.0 * margin,
            tol,
        )
        .unwrap()
        .shape;
        let base = match cut_seated(model, &fused, &bore_tool, tol) {
            Ok(built) => built.shape,
            Err(error) => panic!("the synthetic bore does not cut: {error}"),
        };
        let made = if fillets {
            let all = explore_unique(model, &base, ShapeType::Face).unwrap();
            let mut top: Option<Shape> = None;
            let mut bottom: Option<Shape> = None;
            let mut boss_faces: Vec<Shape> = Vec::new();
            for face in &all {
                let data = model.node(face).unwrap().data().as_face().unwrap();
                match model.geometry().surface(data.surface) {
                    Some(SurfaceGeometry::Plane(_)) => {
                        let (_, normal) = face_normal(model, face, tol).unwrap();
                        if normal.dot(top_normal) > 0.999 {
                            top = Some(face.clone());
                        } else if normal.dot(-top_normal) > 0.999 {
                            bottom = Some(face.clone());
                        }
                    }
                    Some(SurfaceGeometry::Cylinder(cylinder))
                        if (cylinder.cylinder().radius() - boss).abs() < 1e-6 =>
                    {
                        boss_faces.push(face.clone());
                    }
                    _ => {}
                }
            }
            let top = top.expect("the plate has a top face");
            let bottom = bottom.expect("the plate has a bottom face");
            assert_eq!(boss_faces.len(), 2);
            let axial = |face: &Shape| -> f64 {
                let vertices = explore_unique(model, face, ShapeType::Vertex).unwrap();
                let mut sum = 0.0;
                for vertex in &vertices {
                    let p = model
                        .node(vertex)
                        .unwrap()
                        .data()
                        .as_vertex()
                        .unwrap()
                        .point;
                    sum += p.z;
                }
                sum / vertices.len() as f64
            };
            let (upper, lower) = if axial(&boss_faces[0]) > axial(&boss_faces[1]) {
                (boss_faces[0].clone(), boss_faces[1].clone())
            } else {
                (boss_faces[1].clone(), boss_faces[0].clone())
            };
            let upper_round = fillet_faces(model, &upper, &top, joint, true, tol)
                .expect("the upper joint rounds")
                .shape;
            let lower_round = fillet_faces(model, &lower, &bottom, joint, true, tol)
                .expect("the lower joint rounds")
                .shape;
            let replaced = [&top, &bottom, &upper, &lower];
            let mut assembled: Vec<Shape> = all
                .iter()
                .filter(|face| !replaced.iter().any(|other| face.is_same(other)))
                .cloned()
                .collect();
            assembled.extend(explore_unique(model, &upper_round, ShapeType::Face).unwrap());
            assembled.extend(explore_unique(model, &lower_round, ShapeType::Face).unwrap());
            let sewn = sew(model, &assembled, tol).unwrap();
            assert_eq!(sewn.shells.len(), 1);
            assert!(sewn.free_edges.is_empty());
            make_solid(model, &sewn.shells).unwrap().shape
        } else {
            base
        };
        let volume = volume_properties(model, &made, Deflection::default(), tol)
            .unwrap()
            .mass;
        let mesh = triangulate(model, &made, mesh_deflection(), tol).unwrap();
        (mesh, volume)
    }

    fn measure_mesh(mesh: &Triangulation) -> Option<Tube> {
        let tol = tolerance();
        let (low, high) = bounds(mesh)?;
        let diagonal = norm3(sub3(high, low));
        let largest = low
            .iter()
            .chain(high.iter())
            .fold(0.0_f64, |acc, value| acc.max(value.abs()));
        let linear = (diagonal * LINEAR_SHARE)
            .max(largest * ENCODING_SHARE)
            .max(tol.confusion());
        let angular = (8.0 * linear / diagonal).clamp(1e-6, 1e-2);
        let facets = facet_data(mesh)?;
        measure(mesh, &facets, linear, diagonal, angular.cos(), tol)
    }

    struct Case {
        plate: (f64, f64, f64),
        tilt: f64,
        boss: f64,
        bore: f64,
        joint: f64,
        span: f64,
    }

    const CASE: Case = Case {
        plate: (32.0, 22.0, 2.2),
        tilt: 0.663_225_722_268_959_4, // 38 degrees
        boss: 5.0,
        bore: 2.2,
        joint: 1.1,
        span: 26.0,
    };

    #[test]
    fn measures_and_builds_a_generic_plate_and_boss() {
        let (mesh, expected_volume) = synthetic_tube(
            CASE.plate, CASE.tilt, CASE.boss, CASE.bore, CASE.joint, CASE.span, true,
        );
        assert!(mesh.is_closed());
        let measured = measure_mesh(&mesh).expect("the synthetic tube measures");
        eprintln!(
            "measured plate={:?} boss={} bore={} joint={} normal={:?} axis={:?}",
            measured.plate_size,
            measured.boss_radius,
            measured.bore_radius,
            measured.joint_radius,
            measured.top_normal,
            measured.axis
        );
        // The rim walk may start on either side, so the two in-plane widths
        // are compared as a set.
        let mut measured_widths = [measured.plate_size.0, measured.plate_size.1];
        measured_widths.sort_by(f64::total_cmp);
        let mut wanted_widths = [CASE.plate.0, CASE.plate.1];
        wanted_widths.sort_by(f64::total_cmp);
        assert!((measured_widths[0] - wanted_widths[0]).abs() < 2e-3);
        assert!((measured_widths[1] - wanted_widths[1]).abs() < 2e-3);
        assert!((measured.plate_size.2 - CASE.plate.2).abs() < 2e-3);
        assert!((measured.boss_radius - CASE.boss).abs() < 5e-3);
        assert!((measured.bore_radius - CASE.bore).abs() < 5e-3);
        assert!(
            (measured.joint_radius - CASE.joint).abs() < CASE.joint * 0.02,
            "joint radius {} should be {}",
            measured.joint_radius,
            CASE.joint
        );
        assert!(measured.axis.dot(Vector::Z) > 0.999_999);
        let expected_top = Vector::new(0.0, -CASE.tilt.sin(), CASE.tilt.cos());
        assert!(measured.top_normal.dot(expected_top) > 0.999_999);

        let (kind, document, solid) =
            detect(&mesh, tolerance()).expect("the synthetic tube is recognised");
        assert_eq!(kind, "tube");
        assert_eq!(solid.report.faces, 13);
        assert!(solid.report.curved_faces > 0);
        let properties = volume_properties(
            document.model(),
            &solid.shape,
            Deflection::default(),
            tolerance(),
        )
        .expect("the built solid measures");
        assert!(
            (properties.mass - expected_volume).abs() <= expected_volume * 0.01,
            "built volume {} against {expected_volume}",
            properties.mass
        );
        assert!(
            (properties.mass - mesh.volume()).abs() <= mesh.volume().abs() * 0.01,
            "built volume {} against mesh {}",
            properties.mass,
            mesh.volume()
        );
    }

    #[test]
    fn rejects_the_same_part_with_sharp_joints() {
        let (mesh, _) = synthetic_tube(
            CASE.plate, CASE.tilt, CASE.boss, CASE.bore, CASE.joint, CASE.span, false,
        );
        assert!(mesh.is_closed());
        assert!(detect(&mesh, tolerance()).is_none());
    }

    #[test]
    fn rejects_a_plain_box() {
        let mut document = Document::new();
        let model = document.model_mut();
        let shape = make_box(model, Frame::WORLD, (40.0, 30.0, 20.0), tolerance())
            .unwrap()
            .shape;
        let mesh = triangulate(model, &shape, mesh_deflection(), tolerance()).unwrap();
        assert!(detect(&mesh, tolerance()).is_none());
    }
}
