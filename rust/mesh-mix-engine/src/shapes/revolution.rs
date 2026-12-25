//! Recognize a mesh that is one full solid of revolution.
//!
//! The detector never assumes a profile: it finds the axis, projects every
//! vertex onto the meridian half-plane, joins the projected points by the
//! triangles that span them, and reads the profile off that graph. A mesh is
//! accepted only when its meridian accounts for every triangle, the profile
//! is sampled all the way round, and the revolved solid matches the mesh.
//! Straight profiles produce analytic faces. A tube with planar ends, a
//! cylindrical wall and a smooth opposite wall can use a spline meridian.
//!
//! The profile is built as a planar face and revolved a full turn with
//! `ogeom`, so a stepped shaft becomes a handful of exact planes and
//! cylinders instead of thousands of facets. A profile that narrows as it
//! rises is left to general recognition: it would sweep a cone with a
//! negative half angle, which STEP cannot encode as the positive
//! `CONICAL_SURFACE` semi-angle OpenCascade reads.

use std::collections::HashMap;
use std::f64::consts::{PI, TAU};

use ogeom::algo::{
    MeshSolid, make_edge, make_face, make_polygon, make_revolution, make_wire_welded,
    volume_properties,
};
use ogeom::core::Tolerances;
use ogeom::doc::Document;
use ogeom::geom::{BSplineCurve, Curve, Curve3d, LineCurve, PlaneSurface, SurfaceGeometry};
use ogeom::math::{Axis, Direction, Frame, Plane, Point, Vector};
use ogeom::mesh::Deflection;
use ogeom::topo::{Model, Shape, ShapeType, Triangulation, explore_unique};

use super::{ShapeKind, wrap};

type Vec3 = [f64; 3];
type Vec2 = [f64; 2];

/// How far a vertex may sit off the ideal surface, relative to the part's
/// diagonal. STL coordinates are single precision (about `1e-7` relative at
/// the largest coordinate), so this leaves room for encoding without letting
/// a real feature through.
const LINEAR_SHARE: f64 = 1e-5;

/// How close two vertices must be in the meridian plane to be the same
/// profile point. This is twice [`LINEAR_SHARE`], so the points a single
/// circle of vertices makes still collapse after the axis fit has moved
/// them by its own small error.
const CLUSTER_SHARE: f64 = 2e-5;

/// Normals this close (in direction grid cells) are collected together when
/// looking for flat caps to seed the axis.
const NORMAL_CELL: f64 = 1e-2;

/// The largest number of normal directions tried as axis candidates.
const NORMAL_CANDIDATES: usize = 4;

/// A profile corner must appear in at least this many distinct angular
/// directions before it is believed. A full turn is sampled all the way
/// round; a single moved vertex, or a four-cornered prism, is not.
const LEAST_ANGLES: usize = 5;

/// The largest angular gap between a profile point's copies may be this many
/// times the even spacing its count implies.
const GAP_SHARE: f64 = 1.5;

/// The mesh and the revolved profile may differ only by the chords that
/// stand in for the surface. An inscribed faceting always loses a little
/// volume; a concave profile's chords can add a little. Outside this band the
/// profile is not the mesh.
const LEAST_VOLUME_SHARE: f64 = 0.90;
const MOST_VOLUME_SHARE: f64 = 1.05;

/// A profile with more corners than this is left to general recognition:
/// revolving it would cost more than the fast path saves.
const MOST_CORNERS: usize = 2048;

/// The mesh's profile points, after near-duplicates have been merged.
const MOST_CLUSTERS: usize = 8192;

/// A revolved surface's normal is perpendicular to the circle tangent at
/// every point, so it lies in the meridian plane of the axis. The largest
/// out-of-plane share allowed before a candidate axis is abandoned: a coarse
/// faceted sphere's chords reach about 0.18, while a perturbed surface that
/// is not a revolution is much larger. This is only a rejection gate; every
/// surviving axis still goes through the full profile fit and verification.
const MAX_MERIDIAN_TANGENT: f64 = 0.35;

/// Whether every substantial face's normal lies near the meridian plane of
/// `axis` through `reference`. Cheap enough to reject a non-revolution axis
/// with one pass over the faces instead of the full profile fit.
fn meridian_tangent_fits(faces: &[Face], axis: Vec3, reference: Vec3, linear: f64) -> bool {
    let floor = linear * linear;
    for face in faces {
        if face.area <= floor {
            continue;
        }
        let arm = sub(face.centroid, reference);
        let radial = sub(arm, scale(axis, dot(arm, axis)));
        let tangent = cross(axis, radial);
        let length = norm(tangent);
        if length <= linear * 1e-6 {
            continue;
        }
        if dot(face.normal, tangent).abs() > MAX_MERIDIAN_TANGENT * length {
            return false;
        }
    }
    true
}

pub(crate) fn detect(
    mesh: &Triangulation,
    tol: Tolerances,
) -> Option<(ShapeKind, Document, MeshSolid)> {
    if !mesh.is_closed() || mesh.positions.len() < 6 || mesh.triangles.len() < 8 {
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
    // An inward-wound shell encloses the same region with a negative sign.
    // The detector may only claim a solid whose outside faces out.
    let mesh_volume = mesh.volume();
    if !mesh_volume.is_finite() || mesh_volume <= 0.0 {
        return None;
    }
    let (low, high) = bounds(mesh)?;
    let diagonal = norm(sub(high, low));
    if !diagonal.is_finite() || diagonal <= 0.0 {
        return None;
    }
    let largest = low
        .iter()
        .chain(high.iter())
        .fold(0.0_f64, |acc, value| acc.max(value.abs()));
    let linear = (diagonal * LINEAR_SHARE)
        .max(largest * 5e-7)
        .max(tol.confusion());
    let cluster = (diagonal * CLUSTER_SHARE).max(linear * 2.0);
    let faces = face_data(mesh)?;
    let reference = scale(add(low, high), 0.5);

    // A full turn has two equal spreads across its axis, so the vertices'
    // principal axes already name it. Try those first; flat-cap normals are
    // the fallback when a part's proportions make that fit ambiguous.
    for candidate in principal_axes(mesh) {
        if let Some(found) = try_axis(
            mesh,
            tol,
            &faces,
            candidate,
            linear,
            cluster,
            reference,
            mesh_volume,
        ) {
            return Some(found);
        }
    }
    for candidate in normal_axes(&faces, linear) {
        if let Some(found) = try_axis(
            mesh,
            tol,
            &faces,
            candidate,
            linear,
            cluster,
            reference,
            mesh_volume,
        ) {
            return Some(found);
        }
    }
    None
}

/// Try one axis, first where the normals refine it and then as given.
fn try_axis(
    mesh: &Triangulation,
    tol: Tolerances,
    faces: &[Face],
    candidate: Vec3,
    linear: f64,
    cluster: f64,
    reference: Vec3,
    mesh_volume: f64,
) -> Option<(ShapeKind, Document, MeshSolid)> {
    let candidate = unit(candidate)?;
    if !meridian_tangent_fits(faces, candidate, reference, linear) {
        return None;
    }
    if let Some(refined) = refine_axis(faces, candidate, reference, linear)
        && dot(refined, candidate).abs() < 1.0 - 1e-9
        && let Some(found) = try_direction(
            mesh,
            tol,
            faces,
            refined,
            linear,
            cluster,
            reference,
            mesh_volume,
        )
    {
        return Some(found);
    }
    try_direction(
        mesh,
        tol,
        faces,
        candidate,
        linear,
        cluster,
        reference,
        mesh_volume,
    )
}

fn try_direction(
    mesh: &Triangulation,
    tol: Tolerances,
    faces: &[Face],
    axis: Vec3,
    linear: f64,
    cluster: f64,
    reference: Vec3,
    mesh_volume: f64,
) -> Option<(ShapeKind, Document, MeshSolid)> {
    if !meridian_tangent_fits(faces, axis, reference, linear) {
        return None;
    }
    let profile = profile_about(mesh, faces, axis, linear, cluster, mesh_volume)?;
    build_and_verify(mesh, tol, faces, &profile, linear)
}

/// A triangle's outward normal, area and centroid.
struct Face {
    normal: Vec3,
    area: f64,
    centroid: Vec3,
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
        faces.push(Face {
            normal: if magnitude > 0.0 {
                scale(cross, 1.0 / magnitude)
            } else {
                [0.0; 3]
            },
            area: 0.5 * magnitude,
            centroid: scale(add(add(p0, p1), p2), 1.0 / 3.0),
        });
    }
    Some(faces)
}

/// The eigenvectors of the vertices' covariance, the direction of a full
/// turn's axis first.
fn principal_axes(mesh: &Triangulation) -> Vec<Vec3> {
    let count = mesh.positions.len() as f64;
    let mut mean = [0.0_f64; 3];
    for position in &mesh.positions {
        mean = add(mean, point(*position));
    }
    mean = scale(mean, 1.0 / count);
    let mut covariance = [[0.0_f64; 3]; 3];
    for position in &mesh.positions {
        let offset = sub(point(*position), mean);
        for row in 0..3 {
            for column in 0..3 {
                covariance[row][column] += offset[row] * offset[column];
            }
        }
    }
    for row in &mut covariance {
        for value in row {
            *value /= count;
        }
    }
    let Some((values, vectors)) = symmetric_eigen(covariance) else {
        return Vec::new();
    };
    // A solid of revolution spreads equally in the two directions across its
    // axis, so the axis is the eigenvector whose eigenvalue is unlike the
    // other two. Try the most distinct one first.
    let mut order = [0, 1, 2];
    order.sort_by(|&a, &b| isolation(&values, b).total_cmp(&isolation(&values, a)));
    let mut axes = Vec::new();
    for index in order {
        push_axis(&mut axes, column(&vectors, index));
    }
    axes
}

fn isolation(values: &[f64; 3], index: usize) -> f64 {
    (values[index] - values[(index + 1) % 3])
        .abs()
        .min((values[index] - values[(index + 2) % 3]).abs())
}

/// The strongest normal directions, and the directions their cross products
/// give. A flat cap supplies the axis directly; two side facets enclose it.
fn normal_axes(faces: &[Face], linear: f64) -> Vec<Vec3> {
    let floor = linear * linear;
    let mut cells: HashMap<(i32, i32, i32), (Vec3, f64)> = HashMap::new();
    for face in faces {
        if face.area <= floor {
            continue;
        }
        let key = (
            (face.normal[0] / NORMAL_CELL).round() as i32,
            (face.normal[1] / NORMAL_CELL).round() as i32,
            (face.normal[2] / NORMAL_CELL).round() as i32,
        );
        let entry = cells.entry(key).or_insert(([0.0; 3], 0.0));
        entry.0 = add(entry.0, scale(face.normal, face.area));
        entry.1 += face.area;
    }
    let mut ranked: Vec<(Vec3, f64)> = cells.into_values().collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut directions = Vec::new();
    for (sum, _) in ranked.iter().take(NORMAL_CANDIDATES) {
        if let Some(direction) = unit(*sum) {
            push_axis(&mut directions, direction);
        }
    }
    let mut axes = Vec::new();
    for direction in &directions {
        push_axis(&mut axes, *direction);
    }
    for i in 0..directions.len() {
        for j in (i + 1)..directions.len() {
            let span = cross(directions[i], directions[j]);
            if norm(span) > 0.1
                && let Some(direction) = unit(span)
            {
                push_axis(&mut axes, direction);
            }
        }
    }
    axes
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

/// Move the candidate axis so that every face's normal and its offset from
/// the reference point span a meridian plane. The direction perpendicular to
/// all those planes is the axis. The matrix is flat for a sphere and
/// isotropic for a box; both leave the candidate alone.
fn refine_axis(faces: &[Face], candidate: Vec3, reference: Vec3, linear: f64) -> Option<Vec3> {
    let floor = linear * linear;
    let mut matrix = [[0.0_f64; 3]; 3];
    let mut weight = 0.0_f64;
    for face in faces {
        if face.area <= floor {
            continue;
        }
        let arm = cross(face.normal, sub(face.centroid, reference));
        for row in 0..3 {
            for column in 0..3 {
                matrix[row][column] += face.area * arm[row] * arm[column];
            }
        }
        weight += face.area;
    }
    if weight <= 0.0 {
        return None;
    }
    let (values, vectors) = symmetric_eigen(matrix)?;
    let axis = unit(column(&vectors, 0))?;
    if dot(axis, candidate).abs() < 0.99 {
        return None;
    }
    // Only believe the fit when the null direction is clearly much smaller
    // than the two spread directions. A sphere's matrix is all noise; a
    // box's is isotropic.
    if !(values[1] > 0.0) || values[0] > values[1] * 1e-6 {
        return None;
    }
    Some(axis)
}

fn bounds(mesh: &Triangulation) -> Option<(Vec3, Vec3)> {
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    let mut any = false;
    for position in &mesh.positions {
        any = true;
        for (axis, value) in position.to_array().into_iter().enumerate() {
            low[axis] = low[axis].min(value);
            high[axis] = high[axis].max(value);
        }
    }
    any.then_some((low, high))
}

/// A possible profile point: where it is in the meridian plane, which mesh
/// vertices map to it, and the angular directions those vertices cover.
struct ProfileCluster {
    r: f64,
    z: f64,
    members: Vec<u32>,
    angles: Vec<f64>,
}

/// A fitted solid of revolution, before it is built.
struct Profile {
    axis: Vec3,
    origin: Vec3,
    x: Vec3,
    points: Vec<Vec2>,
    volume: f64,
    swept_faces: usize,
    curved_faces: usize,
    /// The profile only narrows as it rises, so it is built with the axis
    /// reversed and its heights negated: the same world geometry, but with
    /// cone half angles STEP and OpenCascade can carry.
    flip: bool,
    spline: Option<SplineTube>,
    clusters: Vec<ProfileCluster>,
    vertex_cluster: Vec<usize>,
}

struct SplineTube {
    wall: Vec<Vec2>,
    cylinder_radius: f64,
}

impl SplineTube {
    fn wire(
        &self,
        model: &mut Model,
        origin: Point,
        axial: Vector,
        radial: Vector,
        linear: f64,
        tol: Tolerances,
    ) -> Option<Shape> {
        let world = |p: Point| origin + radial * p.x + axial * p.z;
        let samples: Vec<_> = self
            .wall
            .iter()
            .map(|&[r, z]| Point::new(r, 0.0, z))
            .collect();
        let heights: Vec<_> = samples.iter().map(|p| p.z).collect();
        let fit =
            ogeom::geom::fit::fit_points_at(&heights, &samples, 3, linear * 0.125, tol).ok()?;
        if !fit.met {
            return None;
        }
        let controls = fit.curve.control_points();
        let first = *samples.first()?;
        let last = *samples.last()?;
        let side = (first.x - self.cylinder_radius).signum();
        if controls.len() > 64
            || controls.iter().any(|p| {
                p.point().x <= linear || (p.point().x - self.cylinder_radius) * side <= linear
            })
            || controls
                .windows(2)
                .any(|pair| pair[0].point().z >= pair[1].point().z)
        {
            return None;
        }
        let curve = Curve::from(
            BSplineCurve::new(
                fit.curve.knots().clone(),
                controls.iter().map(|p| world(p.point())).collect(),
                tol,
            )
            .ok()?,
        );
        let domain = curve.domain();
        let mut edges = vec![make_edge(model, curve, domain, tol).ok()?.shape];
        let ends = [
            last,
            Point::new(self.cylinder_radius, 0.0, last.z),
            Point::new(self.cylinder_radius, 0.0, first.z),
            first,
        ];
        for pair in ends.windows(2) {
            let curve = Curve::Line(LineCurve::segment(world(pair[0]), world(pair[1]), tol).ok()?);
            let domain = curve.domain();
            edges.push(make_edge(model, curve, domain, tol).ok()?.shape);
        }
        Some(
            make_wire_welded(model, &edges, tol.confusion(), tol)
                .ok()?
                .shape,
        )
    }
}

impl ProfileCluster {
    fn point(&self) -> Vec2 {
        [self.r, self.z]
    }
}

/// Fit an axis, read the meridian profile, and check every property that does
/// not need the B-rep.
fn profile_about(
    mesh: &Triangulation,
    faces: &[Face],
    candidate: Vec3,
    linear: f64,
    cluster_tol: f64,
    mesh_volume: f64,
) -> Option<Profile> {
    let axis = unit(candidate)?;
    let (x, y) = perpendicular_basis(axis);

    // The enclosing circle of the projected vertices is centred on the axis:
    // the outermost profile radius is a full ring. Centre the projection
    // first so a part far from the origin does not lose the circle to the
    // large absolute coordinates.
    let mut mean = [0.0_f64; 3];
    for position in &mesh.positions {
        mean = add(mean, point(*position));
    }
    mean = scale(mean, 1.0 / mesh.positions.len() as f64);
    let mut projected = Vec::with_capacity(mesh.positions.len());
    for position in &mesh.positions {
        let offset = sub(point(*position), mean);
        projected.push([dot(offset, x), dot(offset, y)]);
    }
    let circle = min_enclosing_circle(&projected)?;
    if !circle.radius.is_finite() || circle.radius <= linear {
        return None;
    }
    let centre = add(
        mean,
        add(scale(x, circle.centre[0]), scale(y, circle.centre[1])),
    );
    // Keep the z origin near the part so profile heights stay small.
    let origin = add(centre, scale(axis, dot(sub(mean, centre), axis)));

    let (clusters, vertex_cluster) =
        cluster_vertices(&mesh.positions, origin, axis, x, y, cluster_tol)?;
    if clusters.len() < 3 || clusters.len() > MOST_CLUSTERS {
        return None;
    }
    let adjacency = profile_graph(mesh, &clusters, &vertex_cluster, linear)?;
    let path = walk_profile(&adjacency)?;
    let closed = adjacency.iter().all(|neighbours| neighbours.len() == 2);
    if closed && let Some(spline) = spline_tube(&path, &clusters, linear) {
        let points: Vec<_> = path.iter().map(|&id| clusters[id].point()).collect();
        let volume = pappus_volume(&points);
        if (LEAST_VOLUME_SHARE..=MOST_VOLUME_SHARE).contains(&(mesh_volume / volume)) {
            // Check the original positions against their rings, as the spline
            // is fitted to all ring centres rather than every azimuth copy.
            let rings_match = mesh.positions.iter().zip(&vertex_cluster).all(|(&p, &id)| {
                let (r, z, _) = profile_coordinates(p, origin, axis, x, y);
                squared([r, z], clusters[id].point()) <= (linear * 0.5).powi(2)
            });
            if rings_match {
                return Some(Profile {
                    axis,
                    origin,
                    x,
                    points: Vec::new(),
                    volume,
                    swept_faces: 4,
                    curved_faces: 2,
                    flip: false,
                    spline: Some(spline),
                    clusters,
                    vertex_cluster,
                });
            }
        }
    }
    let path = simplify_path(&path, &clusters, cluster_tol, closed);
    if path.len() > MOST_CORNERS {
        return None;
    }
    let (mut points, polygon_clusters) = close_profile(
        &path,
        &clusters,
        &adjacency,
        faces,
        origin,
        axis,
        linear,
        cluster_tol,
    )?;
    if points.len() < 3 || !snap_profile(&mut points, cluster_tol) {
        return None;
    }
    // A wall that narrows as it rises sweeps a cone with a negative half
    // angle. ogeom can carry that surface, but STEP requires a positive
    // CONICAL_SURFACE semi-angle and OpenCascade refuses a negative one,
    // reading the face back as a near-cylinder. A profile that only narrows
    // is built with the axis reversed and its heights negated, which is the
    // same world geometry with positive half angles. One that both widens
    // and narrows needs both signs at once; it is left to general
    // recognition rather than written as a different solid.
    let mut widens = false;
    let mut narrows = false;
    for index in 0..points.len() {
        let a = points[index];
        let b = points[(index + 1) % points.len()];
        let slope = (b[0] - a[0]) * (b[1] - a[1]);
        if slope > 0.0 {
            widens = true;
        } else if slope < 0.0 {
            narrows = true;
        }
    }
    if widens && narrows {
        return None;
    }
    let flip = narrows;

    let volume = pappus_volume(&points);
    if !volume.is_finite() || volume <= 0.0 {
        return None;
    }
    let share = mesh_volume / volume;
    if !(LEAST_VOLUME_SHARE..=MOST_VOLUME_SHARE).contains(&share) {
        return None;
    }
    // A meridian profile that is one circle is a sphere, torus, cone or
    // cylinder in disguise. Those have their own exact primitives, and a
    // polyline stand-in would be a worse solid than the one they build.
    if circle_profile(&points, linear) {
        return None;
    }
    check_coverage(&clusters, &polygon_clusters, linear)?;
    if self_intersects(&points, linear) {
        return None;
    }
    // Every cluster, including the ones left out as collinear, must lie on
    // the polygon that is about to be revolved.
    for cluster in &clusters {
        if point_polygon_distance(cluster.point(), &points) > cluster_tol * 2.0 {
            return None;
        }
    }
    let mut swept_faces = 0;
    let mut curved_faces = 0;
    for index in 0..points.len() {
        let a = points[index];
        let b = points[(index + 1) % points.len()];
        let on_axis = a[0] <= cluster_tol && b[0] <= cluster_tol;
        if on_axis {
            continue;
        }
        swept_faces += 1;
        if (b[1] - a[1]).abs() > cluster_tol {
            curved_faces += 1;
        }
    }
    if swept_faces == 0 {
        return None;
    }
    Some(Profile {
        axis,
        origin,
        x,
        points,
        volume,
        swept_faces,
        curved_faces,
        flip,
        spline: None,
        clusters,
        vertex_cluster,
    })
}

/// Read two planar ends and two axially monotone walls from a closed meridian.
/// The straight wall must be a cylinder. Its radius also bounds the spline
/// control polygon, so the two revolved walls cannot cross.
fn spline_tube(path: &[usize], clusters: &[ProfileCluster], linear: f64) -> Option<SplineTube> {
    // Bound the work of fitting and verifying a single smooth profile.
    if !(12..=512).contains(&path.len()) {
        return None;
    }
    let points: Vec<_> = path.iter().map(|&id| clusters[id].point()).collect();
    let low = points.iter().map(|p| p[1]).reduce(f64::min)?;
    let high = points.iter().map(|p| p[1]).reduce(f64::max)?;
    if high - low <= 2.0 * linear || points.iter().any(|p| p[0] <= linear) {
        return None;
    }
    let count = points.len();
    let cap_edge = |index: usize| {
        let a = points[index][1];
        let b = points[(index + 1) % count][1];
        a.max(b) <= low + linear || a.min(b) >= high - linear
    };
    let corners: Vec<_> = (0..count)
        .filter(|&i| cap_edge(i) != cap_edge((i + count - 1) % count))
        .collect();
    if corners.len() != 4 {
        return None;
    }

    let mut cylinder_radius = None;
    let mut wall = None;
    for i in 0..corners.len() {
        let start = corners[i];
        let end = corners[(i + 1) % corners.len()];
        let mut run: Vec<_> = points
            .iter()
            .copied()
            .cycle()
            .skip(start)
            .take((end + count - start) % count + 1)
            .collect();
        if cap_edge(start) {
            let [a, b] = [run.first()?[0], run.last()?[0]];
            if run.iter().any(|p| p[0] < a.min(b) || p[0] > a.max(b)) {
                return None;
            }
            continue;
        }
        if run.first()?[1] > run.last()?[1] {
            run.reverse();
        }
        if run[0][1] > low + linear
            || run.last()?[1] < high - linear
            || run.windows(2).any(|pair| pair[0][1] >= pair[1][1])
        {
            return None;
        }
        let first = run[0];
        let last = *run.last()?;
        let radius = (first[0] + last[0]) * 0.5;
        if run.iter().all(|p| (p[0] - radius).abs() <= linear * 0.5) {
            cylinder_radius = Some(radius);
        } else {
            // A straight sloped wall belongs to analytic cone recognition.
            if run.len() < 8
                || run
                    .iter()
                    .all(|&p| point_line_distance(p, first, last) <= linear)
                || run.windows(3).any(|points| {
                    let a = sub2(points[1], points[0]);
                    let b = sub2(points[2], points[1]);
                    // A sharp crease needs its own CAD edge.
                    a[0] * b[0] + a[1] * b[1] < 0.94 * a[0].hypot(a[1]) * b[0].hypot(b[1])
                })
            {
                return None;
            }
            run[0][1] = low;
            run.last_mut()?[1] = high;
            wall = Some(run);
        }
    }
    let wall = wall?;
    let cylinder_radius = cylinder_radius?;
    // Check every ring, including those inside the smooth wall.
    let owners: Vec<_> = path.iter().copied().map(Some).collect();
    check_coverage(clusters, &owners, linear)?;
    Some(SplineTube {
        wall,
        cylinder_radius,
    })
}

/// Project a point to (radius, height) about an axis.
fn profile_coordinates(
    position: Point,
    origin: Vec3,
    axis: Vec3,
    x: Vec3,
    y: Vec3,
) -> (f64, f64, f64) {
    let offset = sub(point(position), origin);
    let z = dot(offset, axis);
    let radial = sub(offset, scale(axis, z));
    let r = norm(radial);
    let angle = dot(radial, y).atan2(dot(radial, x));
    (r, z, angle)
}

/// Merge projected vertices that are the same profile point.
fn cluster_vertices(
    positions: &[Point],
    origin: Vec3,
    axis: Vec3,
    x: Vec3,
    y: Vec3,
    tolerance: f64,
) -> Option<(Vec<ProfileCluster>, Vec<usize>)> {
    let tolerance = tolerance.max(1e-12);
    struct Raw {
        members: Vec<u32>,
        sum_r: f64,
        sum_z: f64,
    }
    let mut raw: Vec<Raw> = Vec::new();
    let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (index, position) in positions.iter().enumerate() {
        let (r, z, _) = profile_coordinates(*position, origin, axis, x, y);
        if !r.is_finite() || !z.is_finite() {
            return None;
        }
        let key = (
            (r / tolerance).floor() as i64,
            (z / tolerance).floor() as i64,
        );
        let mut found = None;
        'search: for du in -1..=1 {
            for dv in -1..=1 {
                let Some(ids) = grid.get(&(key.0 + du, key.1 + dv)) else {
                    continue;
                };
                for &id in ids {
                    let count = raw[id].members.len() as f64;
                    let dr = r - raw[id].sum_r / count;
                    let dz = z - raw[id].sum_z / count;
                    if dr * dr + dz * dz <= tolerance * tolerance {
                        found = Some(id);
                        break 'search;
                    }
                }
            }
        }
        let id = if let Some(id) = found {
            id
        } else {
            let id = raw.len();
            raw.push(Raw {
                members: Vec::new(),
                sum_r: 0.0,
                sum_z: 0.0,
            });
            grid.entry(key).or_default().push(id);
            id
        };
        raw[id].members.push(index as u32);
        raw[id].sum_r += r;
        raw[id].sum_z += z;
    }
    if raw.is_empty() || raw.len() > MOST_CLUSTERS {
        return None;
    }

    // A vertex may have straddled a grid cell boundary and started its own
    // point; merge the representatives that are really the same one.
    let mut parent: Vec<usize> = (0..raw.len()).collect();
    let means: Vec<Vec2> = raw
        .iter()
        .map(|point| {
            let count = point.members.len() as f64;
            [point.sum_r / count, point.sum_z / count]
        })
        .collect();
    let mut rep_grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (index, point) in means.iter().enumerate() {
        let key = (
            (point[0] / tolerance).floor() as i64,
            (point[1] / tolerance).floor() as i64,
        );
        rep_grid.entry(key).or_default().push(index);
    }
    for (index, point) in means.iter().enumerate() {
        let key = (
            (point[0] / tolerance).floor() as i64,
            (point[1] / tolerance).floor() as i64,
        );
        for du in -1..=1 {
            for dv in -1..=1 {
                let Some(ids) = rep_grid.get(&(key.0 + du, key.1 + dv)) else {
                    continue;
                };
                for &other in ids {
                    if other <= index {
                        continue;
                    }
                    let dr = point[0] - means[other][0];
                    let dz = point[1] - means[other][1];
                    if dr * dr + dz * dz <= tolerance * tolerance {
                        union(&mut parent, index, other);
                    }
                }
            }
        }
    }

    let mut root_index: HashMap<usize, usize> = HashMap::new();
    let mut clusters: Vec<ProfileCluster> = Vec::new();
    let mut vertex_cluster = vec![0usize; positions.len()];
    for (index, point) in raw.iter().enumerate() {
        let root = find(&mut parent, index);
        let cluster = *root_index.entry(root).or_insert_with(|| {
            let id = clusters.len();
            clusters.push(ProfileCluster {
                r: 0.0,
                z: 0.0,
                members: Vec::new(),
                angles: Vec::new(),
            });
            id
        });
        clusters[cluster].members.extend_from_slice(&point.members);
    }
    for cluster in &mut clusters {
        let count = cluster.members.len() as f64;
        let mut sum_r = 0.0;
        let mut sum_z = 0.0;
        for &member in &cluster.members {
            let (r, z, angle) = profile_coordinates(positions[member as usize], origin, axis, x, y);
            sum_r += r;
            sum_z += z;
            cluster.angles.push(angle);
        }
        cluster.r = sum_r / count;
        cluster.z = sum_z / count;
        cluster.angles.sort_by(f64::total_cmp);
    }
    // The clusters are grouped; now point every member vertex at its own.
    for (index, cluster) in clusters.iter().enumerate() {
        for &member in &cluster.members {
            vertex_cluster[member as usize] = index;
        }
    }
    Some((clusters, vertex_cluster))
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

/// Join profile points with the segments their triangles span.
fn profile_graph(
    mesh: &Triangulation,
    clusters: &[ProfileCluster],
    vertex_cluster: &[usize],
    linear: f64,
) -> Option<Vec<Vec<usize>>> {
    let count = clusters.len();
    let mut adjacency = vec![Vec::new(); count];
    let floor = linear * linear;
    for triangle in &mesh.triangles {
        let p0 = point(mesh.positions[triangle[0] as usize]);
        let p1 = point(mesh.positions[triangle[1] as usize]);
        let p2 = point(mesh.positions[triangle[2] as usize]);
        if norm(cross(sub(p1, p0), sub(p2, p0))) <= 2.0 * floor {
            continue;
        }
        let mut ids = vec![
            vertex_cluster[triangle[0] as usize],
            vertex_cluster[triangle[1] as usize],
            vertex_cluster[triangle[2] as usize],
        ];
        ids.sort_unstable();
        ids.dedup();
        match ids.len() {
            1 => {}
            2 => add_edge(&mut adjacency, ids[0], ids[1]),
            3 => {
                let points = [
                    clusters[ids[0]].point(),
                    clusters[ids[1]].point(),
                    clusters[ids[2]].point(),
                ];
                let distances = [
                    squared(points[0], points[1]),
                    squared(points[0], points[2]),
                    squared(points[1], points[2]),
                ];
                let (far, middle) = if distances[0] >= distances[1] && distances[0] >= distances[2]
                {
                    ((0, 1), 2)
                } else if distances[1] >= distances[2] {
                    ((0, 2), 1)
                } else {
                    ((1, 2), 0)
                };
                let line = sub2(points[far.1], points[far.0]);
                let length = (line[0] * line[0] + line[1] * line[1]).sqrt();
                if length <= 0.0 {
                    return None;
                }
                let arm = sub2(points[middle], points[far.0]);
                let deviation = (line[0] * arm[1] - line[1] * arm[0]).abs() / length;
                if deviation > linear * 4.0 {
                    return None;
                }
                add_edge(&mut adjacency, ids[middle], ids[far.0]);
                add_edge(&mut adjacency, ids[middle], ids[far.1]);
            }
            _ => return None,
        }
    }
    for neighbours in &mut adjacency {
        neighbours.sort_unstable();
        neighbours.dedup();
    }
    let mut endpoints = 0;
    let mut closed = true;
    for neighbours in &adjacency {
        match neighbours.len() {
            0 => return None,
            1 => {
                endpoints += 1;
                closed = false;
            }
            2 => {}
            _ => return None,
        }
    }
    if closed {
        if count < 3 {
            return None;
        }
    } else if endpoints != 2 {
        return None;
    }
    Some(adjacency)
}

fn add_edge(adjacency: &mut [Vec<usize>], a: usize, b: usize) {
    if a != b {
        adjacency[a].push(b);
        adjacency[b].push(a);
    }
}

/// The single path (or closed ring) through all profile points.
fn walk_profile(adjacency: &[Vec<usize>]) -> Option<Vec<usize>> {
    let count = adjacency.len();
    let closed = adjacency.iter().all(|neighbours| neighbours.len() == 2);
    let start = if closed {
        0
    } else {
        adjacency
            .iter()
            .position(|neighbours| neighbours.len() == 1)?
    };
    let mut path = vec![start];
    let mut visited = vec![false; count];
    visited[start] = true;
    let mut previous = None;
    let mut current = start;
    loop {
        let next = adjacency[current]
            .iter()
            .copied()
            .find(|&next| Some(next) != previous && !visited[next]);
        let Some(next) = next else {
            // A closed ring comes back to the start, which is already
            // visited; accept only the full ring.
            return if path.len() == count {
                Some(path)
            } else {
                None
            };
        };
        if closed && next == start {
            return if path.len() == count {
                Some(path)
            } else {
                None
            };
        }
        path.push(next);
        visited[next] = true;
        previous = Some(current);
        current = next;
        if path.len() > count {
            return None;
        }
    }
}

/// Drop points that sit on the straight segment between their neighbours.
fn simplify_path(
    path: &[usize],
    clusters: &[ProfileCluster],
    tolerance: f64,
    closed: bool,
) -> Vec<usize> {
    let mut keep = vec![true; path.len()];
    let least = if closed { 3 } else { 2 };
    loop {
        let live: Vec<usize> = (0..path.len()).filter(|&index| keep[index]).collect();
        if live.len() <= least {
            break;
        }
        let mut removed = false;
        for (position, &index) in live.iter().enumerate() {
            if !closed && (position == 0 || position + 1 == live.len()) {
                continue;
            }
            let previous = if position == 0 {
                live[live.len() - 1]
            } else {
                live[position - 1]
            };
            let next = if position + 1 == live.len() {
                live[0]
            } else {
                live[position + 1]
            };
            let a = clusters[path[previous]].point();
            let b = clusters[path[index]].point();
            let c = clusters[path[next]].point();
            if point_line_distance(b, a, c) <= tolerance {
                keep[index] = false;
                removed = true;
                break;
            }
        }
        if !removed {
            break;
        }
    }
    path.iter()
        .enumerate()
        .filter(|(index, _)| keep[*index])
        .map(|(_, &index)| index)
        .collect()
}

/// Close an open profile at the axis, or check a ring profile stays clear of
/// it, and turn the path into polygon points.
#[allow(clippy::too_many_arguments)]
fn close_profile(
    path: &[usize],
    clusters: &[ProfileCluster],
    adjacency: &[Vec<usize>],
    faces: &[Face],
    origin: Vec3,
    axis: Vec3,
    linear: f64,
    cluster_tol: f64,
) -> Option<(Vec<Vec2>, Vec<Option<usize>>)> {
    let z_low = clusters
        .iter()
        .fold(f64::INFINITY, |value, point| value.min(point.z));
    let z_high = clusters
        .iter()
        .fold(f64::NEG_INFINITY, |value, point| value.max(point.z));
    let closed = adjacency.iter().all(|neighbours| neighbours.len() == 2);
    let axis_tolerance = cluster_tol;
    let cap_tolerance = (cluster_tol * 4.0).max(linear * 8.0);
    let mut points = Vec::with_capacity(path.len() + 2);
    let mut owners: Vec<Option<usize>> = Vec::with_capacity(path.len() + 2);

    if closed {
        for &index in path.iter() {
            let point = clusters[index].point();
            if point[0] <= axis_tolerance {
                return None;
            }
            points.push(point);
            owners.push(Some(index));
        }
        return Some((points, owners));
    }

    if path.len() < 2 {
        return None;
    }
    let start = path[0];
    let end = *path.last()?;
    let start_axis = clusters[start].r <= axis_tolerance;
    let end_axis = clusters[end].r <= axis_tolerance;
    if (clusters[end].z - clusters[start].z).abs() <= cap_tolerance {
        return None;
    }
    for &index in path.iter().skip(1).take(path.len().saturating_sub(2)) {
        if clusters[index].r <= axis_tolerance {
            return None;
        }
    }
    for (index, on_axis) in [(start, start_axis), (end, end_axis)] {
        let point = clusters[index].point();
        let at_extreme =
            (point[1] - z_low).abs() <= cap_tolerance || (point[1] - z_high).abs() <= cap_tolerance;
        if !at_extreme {
            return None;
        }
        if !on_axis && !has_cap(faces, origin, axis, point[1], cap_tolerance, linear) {
            return None;
        }
    }
    // A profile that is all rim (no axis point) is closed by a cap edge at
    // each end and a segment along the axis. A profile that reaches the axis
    // already only needs the axis segment between its ends.
    for &index in path.iter() {
        let point = clusters[index].point();
        if point[0] <= axis_tolerance {
            points.push([0.0, point[1]]);
        } else {
            points.push(point);
        }
        owners.push(Some(index));
    }
    if !end_axis {
        points.push([0.0, clusters[end].z]);
        owners.push(None);
    }
    if !start_axis {
        points.push([0.0, clusters[start].z]);
        owners.push(None);
    }
    Some((points, owners))
}

/// Straighten edges that are within the mesh's own noise of being horizontal
/// or vertical. A real step's annulus must become an exact plane, not a cone
/// a few thousandths high: the kernel would otherwise build the cone and the
/// face count would no longer be the profile's.
fn snap_profile(points: &mut [Vec2], tolerance: f64) -> bool {
    for _ in 0..8 {
        let mut next = points.to_vec();
        let mut changed = false;
        for index in 0..points.len() {
            let other = (index + 1) % points.len();
            let a = points[index];
            let b = points[other];
            let dz = b[1] - a[1];
            if dz != 0.0 && dz.abs() <= tolerance {
                let z = (a[1] + b[1]) * 0.5;
                next[index][1] = z;
                next[other][1] = z;
                changed = true;
            }
            let dr = b[0] - a[0];
            if dr != 0.0 && dr.abs() <= tolerance {
                let r = (a[0] + b[0]) * 0.5;
                next[index][0] = r;
                next[other][0] = r;
                changed = true;
            }
        }
        if !changed {
            break;
        }
        points.copy_from_slice(&next);
    }
    for index in 0..points.len() {
        let other = (index + 1) % points.len();
        if ((points[index][0] - points[other][0]).powi(2)
            + (points[index][1] - points[other][1]).powi(2))
        .sqrt()
            <= tolerance
        {
            return false;
        }
    }
    true
}

/// Whether the mesh has a flat cap at this height: a horizontal patch whose
/// triangles face along the axis. A profile rim that ends at an extreme
/// height needs one; a rounded end that merely stops at a ring does not.
fn has_cap(
    faces: &[Face],
    origin: Vec3,
    axis: Vec3,
    height: f64,
    tolerance: f64,
    linear: f64,
) -> bool {
    let floor = linear * linear;
    let mut area = 0.0;
    for face in faces {
        if face.area <= floor {
            continue;
        }
        let along = dot(sub(face.centroid, origin), axis);
        if (along - height).abs() > tolerance {
            continue;
        }
        if dot(face.normal, axis).abs() < 0.99 {
            continue;
        }
        area += face.area;
    }
    area > floor
}

/// Whether every profile point that came from the mesh goes all the way
/// round, and no perturbed one-off vertex slipped in.
fn check_coverage(
    clusters: &[ProfileCluster],
    owners: &[Option<usize>],
    linear: f64,
) -> Option<()> {
    for &owner in owners {
        let Some(index) = owner else {
            continue;
        };
        let cluster = &clusters[index];
        if cluster.r <= linear * 4.0 {
            continue;
        }
        let mut angles = cluster.angles.clone();
        angles.sort_by(f64::total_cmp);
        angles.dedup_by(|a, b| (*a - *b).abs() <= 1e-5);
        if angles.len() < LEAST_ANGLES {
            return None;
        }
        let spacing = TAU / angles.len() as f64;
        let mut gap = 0.0_f64;
        for pair in angles.windows(2) {
            gap = gap.max(pair[1] - pair[0]);
        }
        gap = gap.max(angles[0] + TAU - angles[angles.len() - 1]);
        if gap > spacing * GAP_SHARE {
            return None;
        }
    }
    Some(())
}

/// Distance from a point to a closed polyline, zero on a vertex.
fn point_polygon_distance(point: Vec2, polygon: &[Vec2]) -> f64 {
    let mut best = f64::INFINITY;
    for index in 0..polygon.len() {
        let a = polygon[index];
        let b = polygon[(index + 1) % polygon.len()];
        best = best.min(point_segment_distance(point, a, b));
    }
    best
}

fn point_segment_distance(point: Vec2, a: Vec2, b: Vec2) -> f64 {
    let ab = sub2(b, a);
    let length_squared = ab[0] * ab[0] + ab[1] * ab[1];
    if length_squared <= 0.0 {
        return ((point[0] - a[0]).powi(2) + (point[1] - a[1]).powi(2)).sqrt();
    }
    let ap = sub2(point, a);
    let t = ((ap[0] * ab[0] + ap[1] * ab[1]) / length_squared).clamp(0.0, 1.0);
    let nearest = [a[0] + ab[0] * t, a[1] + ab[1] * t];
    ((point[0] - nearest[0]).powi(2) + (point[1] - nearest[1]).powi(2)).sqrt()
}

/// The volume of the solid a closed meridian polygon revolves to.
fn pappus_volume(polygon: &[Vec2]) -> f64 {
    let mut six = 0.0;
    for index in 0..polygon.len() {
        let a = polygon[index];
        let b = polygon[(index + 1) % polygon.len()];
        six += (b[1] - a[1]) * (a[0] * a[0] + a[0] * b[0] + b[0] * b[0]);
    }
    (six * PI / 3.0).abs()
}

/// A least-squares circle through every profile point. A profile that is one
/// circle describes a surface with its own exact primitive (sphere, torus,
/// cone or cylinder); the detector steps aside.
fn circle_profile(points: &[Vec2], linear: f64) -> bool {
    if points.len() < 3 {
        return false;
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
    let Some(solution) = solve3(normal, rhs) else {
        return false;
    };
    let centre = [solution[0], solution[1]];
    let radius_squared = solution[2] + centre[0] * centre[0] + centre[1] * centre[1];
    if !radius_squared.is_finite() || radius_squared <= 0.0 {
        return false;
    }
    let radius = radius_squared.sqrt();
    let allowed = linear * 8.0;
    points.iter().all(|point| {
        let distance = ((point[0] - centre[0]).powi(2) + (point[1] - centre[1]).powi(2)).sqrt();
        (distance - radius).abs() <= allowed
    })
}

fn solve3(mut matrix: [[f64; 3]; 3], mut rhs: [f64; 3]) -> Option<[f64; 3]> {
    let scale = matrix
        .iter()
        .flatten()
        .fold(0.0_f64, |largest, value| largest.max(value.abs()));
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    for column in 0..3 {
        let mut pivot = column;
        for row in column + 1..3 {
            if matrix[row][column].abs() > matrix[pivot][column].abs() {
                pivot = row;
            }
        }
        if matrix[pivot][column].abs() <= scale * 1e-15 {
            return None;
        }
        if pivot != column {
            matrix.swap(column, pivot);
            rhs.swap(column, pivot);
        }
        for row in column + 1..3 {
            let factor = matrix[row][column] / matrix[column][column];
            for other in column..3 {
                matrix[row][other] -= factor * matrix[column][other];
            }
            rhs[row] -= factor * rhs[column];
        }
    }
    let mut answer = [0.0_f64; 3];
    for row in (0..3).rev() {
        let mut value = rhs[row];
        for column in row + 1..3 {
            value -= matrix[row][column] * answer[column];
        }
        answer[row] = value / matrix[row][row];
    }
    answer
        .iter()
        .all(|value| value.is_finite())
        .then_some(answer)
}

/// Whether two non-adjacent edges of the polygon cross. A profile that
/// crosses itself would sweep through itself and is not a solid of
/// revolution.
fn self_intersects(points: &[Vec2], linear: f64) -> bool {
    let count = points.len();
    if count < 4 {
        return false;
    }
    for i in 0..count {
        let a = points[i];
        let b = points[(i + 1) % count];
        for j in (i + 1)..count {
            if j == i || j == (i + 1) % count || (j + 1) % count == i {
                continue;
            }
            let c = points[j];
            let d = points[(j + 1) % count];
            if segments_cross(a, b, c, d, linear) {
                return true;
            }
        }
    }
    false
}

fn segments_cross(a: Vec2, b: Vec2, c: Vec2, d: Vec2, linear: f64) -> bool {
    let ab = sub2(b, a);
    let cd = sub2(d, c);
    let denominator = ab[0] * cd[1] - ab[1] * cd[0];
    if denominator.abs() <= 1e-18 {
        // Parallel or collinear. Overlap is a self-intersection only when
        // the segments actually share more than an end point.
        if point_line_distance(c, a, b) > linear * 2.0 {
            return false;
        }
        let length = (ab[0] * ab[0] + ab[1] * ab[1]).sqrt();
        if length <= 0.0 {
            return false;
        }
        let t0 = ((c[0] - a[0]) * ab[0] + (c[1] - a[1]) * ab[1]) / (length * length);
        let t1 = ((d[0] - a[0]) * ab[0] + (d[1] - a[1]) * ab[1]) / (length * length);
        let low = t0.min(t1);
        let high = t0.max(t1);
        return low < 1.0 - 1e-9 && high > 1e-9;
    }
    let ac = sub2(c, a);
    let t = (ac[0] * cd[1] - ac[1] * cd[0]) / denominator;
    let u = (ac[0] * ab[1] - ac[1] * ab[0]) / denominator;
    (-1e-9..=1.0 + 1e-9).contains(&t) && (-1e-9..=1.0 + 1e-9).contains(&u)
}

/// Build the planar profile face, revolve it a full turn, and check the
/// result face by face and against the mesh.
fn build_and_verify(
    mesh: &Triangulation,
    tol: Tolerances,
    faces: &[Face],
    profile: &Profile,
    linear: f64,
) -> Option<(ShapeKind, Document, MeshSolid)> {
    // Reversing the axis and negating the heights names the same world points
    // but turns a narrowing profile's cone half angles positive.
    let (axis, height_sign) = if profile.flip {
        (scale(profile.axis, -1.0), -1.0)
    } else {
        (profile.axis, 1.0)
    };
    let axis_vector = Vector::from_array(axis);
    let axis_direction = Direction::new(axis_vector, tol).ok()?;
    let x_vector = Vector::from_array(profile.x);
    let x_direction = Direction::new(x_vector, tol).ok()?;
    let normal = unit(cross(profile.x, axis))?;
    let normal_direction = Direction::new(Vector::from_array(normal), tol).ok()?;
    let origin = Point::from_array(profile.origin);
    let frame = Frame::new(origin, normal_direction, x_direction, tol).ok()?;
    let surface = PlaneSurface::new(Plane::new(frame)).into();

    let mut document = Document::new();
    let points: Vec<Point> = profile
        .points
        .iter()
        .map(|point| origin + axis_vector * (point[1] * height_sign) + x_vector * point[0])
        .collect();
    let wire = if let Some(spline) = &profile.spline {
        spline.wire(
            document.model_mut(),
            origin,
            axis_vector,
            x_vector,
            linear,
            tol,
        )?
    } else {
        make_polygon(document.model_mut(), &points, true, tol)
            .ok()?
            .shape
    };
    let face = make_face(document.model_mut(), surface, &[wire], tol)
        .ok()?
        .shape;
    let built = make_revolution(
        document.model_mut(),
        &face,
        Axis::new(origin, axis_direction),
        TAU,
        tol,
    )
    .ok()?;

    if !normals_match(mesh, faces, profile, linear) {
        return None;
    }
    let properties =
        volume_properties(document.model(), &built.shape, Deflection::default(), tol).ok()?;
    if !properties.mass.is_finite() || properties.mass <= 0.0 {
        return None;
    }
    // The polyline integral is exact for straight segments. For a spline it
    // approximates the swept volume between the observed rings.
    let volume_share = if profile.spline.is_some() { 1e-3 } else { 1e-6 };
    if (properties.mass - profile.volume).abs() > profile.volume * volume_share {
        return None;
    }

    let built_faces = explore_unique(document.model(), &built.shape, ShapeType::Face).ok()?;
    if built_faces.len() != profile.swept_faces {
        return None;
    }
    let mut curved = 0;
    for face in &built_faces {
        let data = document.model().node(face)?.data().as_face()?;
        match document.model().geometry().surface(data.surface) {
            Some(SurfaceGeometry::Plane(_)) => {}
            Some(_) => curved += 1,
            None => return None,
        }
    }
    if curved != profile.curved_faces {
        return None;
    }
    let (document, solid) = wrap(
        document,
        built.shape,
        mesh.triangles.len(),
        built_faces.len(),
        curved,
    );
    let kind = if profile.spline.is_some() {
        "spline_revolution"
    } else {
        "revolution"
    };
    Some((kind, document, solid))
}

/// Every triangle must lie on the surface of the profile it was read into:
/// a cap triangle faces along the axis, and any other triangle faces the
/// segment its projected corners span.
fn normals_match(mesh: &Triangulation, faces: &[Face], profile: &Profile, linear: f64) -> bool {
    let floor = linear * linear;
    for (index, triangle) in mesh.triangles.iter().enumerate() {
        let face = &faces[index];
        if face.area <= floor {
            continue;
        }
        let mut ids = vec![
            profile.vertex_cluster[triangle[0] as usize],
            profile.vertex_cluster[triangle[1] as usize],
            profile.vertex_cluster[triangle[2] as usize],
        ];
        ids.sort_unstable();
        ids.dedup();
        if ids.len() == 1 {
            if dot(face.normal, profile.axis).abs() < 0.95 {
                return false;
            }
            continue;
        }
        let points: Vec<Vec2> = ids.iter().map(|&id| profile.clusters[id].point()).collect();
        let mut longest = (0.0_f64, points[0], points[1]);
        for first in 0..points.len() {
            for second in (first + 1)..points.len() {
                let distance = squared(points[first], points[second]);
                if distance > longest.0 {
                    longest = (distance, points[first], points[second]);
                }
            }
        }
        let (_, a, b) = longest;
        let dr = b[0] - a[0];
        let dz = b[1] - a[1];
        let length = (dr * dr + dz * dz).sqrt();
        if length <= 0.0 {
            return false;
        }
        let offset = sub(face.centroid, profile.origin);
        let along = dot(offset, profile.axis);
        let radial = sub(offset, scale(profile.axis, along));
        let Some(radial) = unit(radial) else {
            return false;
        };
        let expected = unit(add(scale(radial, dz), scale(profile.axis, -dr)));
        let Some(expected) = expected else {
            return false;
        };
        if dot(face.normal, expected).abs() < 0.95 {
            return false;
        }
    }
    true
}

/// The eigenvector of a symmetric 3x3 matrix with the smallest eigenvalue,
/// by cyclic Jacobi rotations, plus the other two. The vectors are returned
/// in columns, sorted with their eigenvalues ascending.
fn symmetric_eigen(mut matrix: [[f64; 3]; 3]) -> Option<([f64; 3], [[f64; 3]; 3])> {
    let mut vectors = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let scale = matrix
        .iter()
        .flatten()
        .fold(0.0_f64, |largest, value| largest.max(value.abs()))
        .max(f64::MIN_POSITIVE);
    for _ in 0..64 {
        let (mut p, mut q, mut largest) = (0, 1, matrix[0][1].abs());
        for (row, column) in [(0, 2), (1, 2)] {
            if matrix[row][column].abs() > largest {
                p = row;
                q = column;
                largest = matrix[row][column].abs();
            }
        }
        if largest <= scale * 1e-15 {
            break;
        }
        let off = matrix[p][q];
        if off == 0.0 {
            break;
        }
        let theta = (matrix[q][q] - matrix[p][p]) / (2.0 * off);
        let t = if theta >= 0.0 {
            1.0 / (theta + (theta * theta + 1.0).sqrt())
        } else {
            -1.0 / (-theta + (theta * theta + 1.0).sqrt())
        };
        let cosine = 1.0 / (t * t + 1.0).sqrt();
        let sine = t * cosine;
        let diagonal_p = matrix[p][p];
        let diagonal_q = matrix[q][q];
        matrix[p][p] = diagonal_p - t * off;
        matrix[q][q] = diagonal_q + t * off;
        matrix[p][q] = 0.0;
        matrix[q][p] = 0.0;
        for other in 0..3 {
            if other == p || other == q {
                continue;
            }
            let value_p = matrix[other][p];
            let value_q = matrix[other][q];
            matrix[other][p] = cosine * value_p - sine * value_q;
            matrix[p][other] = matrix[other][p];
            matrix[other][q] = sine * value_p + cosine * value_q;
            matrix[q][other] = matrix[other][q];
        }
        for row in &mut vectors {
            let value_p = row[p];
            let value_q = row[q];
            row[p] = cosine * value_p - sine * value_q;
            row[q] = sine * value_p + cosine * value_q;
        }
    }
    let values = [matrix[0][0], matrix[1][1], matrix[2][2]];
    let mut order = [0, 1, 2];
    order.sort_by(|&a, &b| values[a].total_cmp(&values[b]));
    let mut sorted = [0.0_f64; 3];
    let mut sorted_vectors = [[0.0_f64; 3]; 3];
    for (column, &source) in order.iter().enumerate() {
        sorted[column] = values[source];
        for row in 0..3 {
            sorted_vectors[row][column] = vectors[row][source];
        }
    }
    Some((sorted, sorted_vectors))
}

fn column(vectors: &[[f64; 3]; 3], index: usize) -> Vec3 {
    [vectors[0][index], vectors[1][index], vectors[2][index]]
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

struct Circle {
    centre: Vec2,
    radius: f64,
}

/// The smallest circle enclosing every point, by Welzl's incremental
/// algorithm in a deterministic shuffled order so it stays linear in practice.
fn min_enclosing_circle(points: &[Vec2]) -> Option<Circle> {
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

fn inside(circle: &Circle, point: Vec2) -> bool {
    let dx = point[0] - circle.centre[0];
    let dy = point[1] - circle.centre[1];
    dx * dx + dy * dy <= (circle.radius + 1e-12).powi(2)
}

fn pair_circle(a: Vec2, b: Vec2) -> Circle {
    let centre = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
    Circle {
        centre,
        radius: ((a[0] - centre[0]).powi(2) + (a[1] - centre[1]).powi(2)).sqrt(),
    }
}

fn triple_circle(a: Vec2, b: Vec2, c: Vec2) -> Option<Circle> {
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

fn widest_pair_circle(a: Vec2, b: Vec2, c: Vec2) -> Circle {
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

fn sub2(a: Vec2, b: Vec2) -> Vec2 {
    [a[0] - b[0], a[1] - b[1]]
}

fn squared(a: Vec2, b: Vec2) -> f64 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)
}

fn point_line_distance(point: Vec2, a: Vec2, b: Vec2) -> f64 {
    let line = sub2(b, a);
    let length = (line[0] * line[0] + line[1] * line[1]).sqrt();
    if length <= 0.0 {
        return squared(point, a).sqrt();
    }
    let arm = sub2(point, a);
    (line[0] * arm[1] - line[1] * arm[0]).abs() / length
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;

    use ogeom::algo::{
        make_box, make_cone, make_cylinder, make_sphere, make_torus, volume_properties,
    };

    use super::*;

    fn tolerance() -> Tolerances {
        Tolerances::millimetres()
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

    fn triangulated(
        build: impl FnOnce(&mut ogeom::topo::Model) -> ogeom::topo::Shape,
    ) -> Triangulation {
        let mut document = Document::new();
        let shape = build(document.model_mut());
        ogeom::mesh::triangulate(document.model(), &shape, Deflection::default(), tolerance())
            .expect("the primitive triangulates")
    }

    /// The stepped profile the fixture uses, revolved in full about +Z.
    fn stepped_mesh(angle: f64) -> Triangulation {
        let corners = [
            (0.0, 0.0),
            (10.0, 0.0),
            (10.0, 4.0),
            (6.0, 4.0),
            (6.0, 8.0),
            (0.0, 8.0),
        ];
        let points: Vec<Point> = corners
            .iter()
            .map(|&(radius, height)| Point::new(radius, 0.0, height))
            .collect();
        let mut document = Document::new();
        let wire = make_polygon(document.model_mut(), &points, true, tolerance())
            .expect("profile wire")
            .shape;
        let plane = PlaneSurface::new(Plane::new(frame(
            [0.0; 3],
            [0.0, 1.0, 0.0],
            [1.0, 0.0, 0.0],
        )));
        let surface: SurfaceGeometry = plane.into();
        let face = make_face(document.model_mut(), surface, &[wire], tolerance())
            .expect("profile face")
            .shape;
        let built = make_revolution(document.model_mut(), &face, Axis::Z, angle, tolerance())
            .expect("revolved solid")
            .shape;
        ogeom::mesh::triangulate(document.model(), &built, Deflection::default(), tolerance())
            .expect("the revolution triangulates")
    }

    fn quantize(mesh: &mut Triangulation) {
        for position in &mut mesh.positions {
            *position = Point::new(
                position.x as f32 as f64,
                position.y as f32 as f64,
                position.z as f32 as f64,
            );
        }
    }

    fn rotate_and_translate(mesh: &mut Triangulation) {
        let axis = unit([1.0, 2.0, 3.0]).expect("axis");
        let angle = 0.6_f64;
        let (sine, cosine) = angle.sin_cos();
        let translation = [7.0, -4.0, 3.0];
        for position in &mut mesh.positions {
            let p = point(*position);
            let rotated = add(
                add(scale(p, cosine), scale(cross(axis, p), sine)),
                scale(axis, dot(axis, p) * (1.0 - cosine)),
            );
            *position = Point::from_array(add(rotated, translation));
        }
    }

    fn accepted(mesh: &Triangulation) {
        let (kind, document, solid) =
            detect(mesh, tolerance()).expect("the revolution is recognised");
        assert_eq!(kind, "revolution");
        assert!(solid.closed);
        assert_eq!(solid.report.faces, 5);
        assert_eq!(solid.report.curved_faces, 2);
        assert_eq!(solid.report.triangles, mesh.triangles.len());
        let properties = volume_properties(
            document.model(),
            &solid.shape,
            Deflection::default(),
            tolerance(),
        )
        .expect("the built solid measures");
        let expected = 544.0 * PI;
        assert!(
            (properties.mass - expected).abs() / expected < 2e-6,
            "volume {} should be {expected}",
            properties.mass
        );
    }

    #[test]
    fn exact_stepped_revolution_is_accepted() {
        accepted(&stepped_mesh(TAU));
    }

    #[test]
    fn rotated_translated_quantized_revolution_is_accepted() {
        let mut mesh = stepped_mesh(TAU);
        rotate_and_translate(&mut mesh);
        quantize(&mut mesh);
        accepted(&mesh);
    }

    fn wavy_mesh() -> Triangulation {
        ogeom::io::stl::read(
            include_bytes!("../../../../web/tests/fixtures/output/playwright/wavy.stl"),
            tolerance(),
        )
        .expect("the wavy wall fixture parses")
    }

    #[test]
    fn rotated_spline_wall_with_changed_radii_keeps_four_faces() {
        let mut mesh = wavy_mesh();
        for position in &mut mesh.positions {
            position.x *= 1.15;
            position.y *= 1.15;
        }
        rotate_and_translate(&mut mesh);
        quantize(&mut mesh);
        let (kind, _, solid) = detect(&mesh, tolerance()).expect("spline wall is recognised");
        assert_eq!(kind, "spline_revolution");
        assert!(solid.closed);
        assert_eq!(solid.report.faces, 4);
        assert_eq!(solid.report.curved_faces, 2);
    }

    #[test]
    fn a_spline_wall_with_a_local_bump_is_rejected() {
        let mut mesh = wavy_mesh();
        let position = mesh
            .positions
            .iter_mut()
            .find(|p| p.z > 4.0 && p.z < 8.0 && p.x > 8.0)
            .expect("an outer wall point");
        position.x += 0.05;
        assert!(detect(&mesh, tolerance()).is_none());
    }

    #[test]
    fn inward_wound_revolution_is_rejected() {
        let mut mesh = stepped_mesh(TAU);
        for triangle in &mut mesh.triangles {
            triangle.swap(1, 2);
        }
        assert!(detect(&mesh, tolerance()).is_none());
    }

    #[test]
    fn partial_revolution_is_rejected() {
        assert!(detect(&stepped_mesh(PI), tolerance()).is_none());
    }

    #[test]
    fn perturbed_revolution_is_rejected() {
        let mut mesh = stepped_mesh(TAU);
        let index = mesh
            .positions
            .iter()
            .position(|point| (point.x * point.x + point.y * point.y).sqrt() > 1.0)
            .expect("a rim vertex");
        let point = mesh.positions[index];
        let radius = (point.x * point.x + point.y * point.y).sqrt();
        mesh.positions[index] = Point::new(
            point.x + point.x / radius * 0.05,
            point.y + point.y / radius * 0.05,
            point.z,
        );
        assert!(detect(&mesh, tolerance()).is_none());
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
    fn cylinder_is_rejected() {
        let mesh = triangulated(|model| {
            make_cylinder(
                model,
                frame([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
                10.0,
                20.0,
                tolerance(),
            )
            .expect("cylinder")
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
    fn torus_is_rejected() {
        let mesh = triangulated(|model| {
            make_torus(
                model,
                frame([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
                12.0,
                4.0,
                tolerance(),
            )
            .expect("torus")
            .shape
        });
        assert!(detect(&mesh, tolerance()).is_none());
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
}
