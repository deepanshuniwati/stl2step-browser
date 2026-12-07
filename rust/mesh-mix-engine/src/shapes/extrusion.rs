//! Recognise a mesh that is one extrusion: a flat profile pulled along a line.
//!
//! The detector finds the extrusion axis from the mesh's own facet normals,
//! checks that every vertex lies on one of the two end planes, recovers the
//! profile from the boundary of one cap, and then verifies every triangle
//! against that profile. A solid is only built once the whole mesh agrees:
//! every wall must be square to the axis, every wall vertex must project onto
//! the profile boundary, both caps must carry the same corners, and the
//! enclosed volume must be the profile's area times the height.
//!
//! That keeps meshes which are nearly prisms off this path: a taper, a
//! chamfer, a rounded or cut corner, a through hole (two cap loops) and any
//! vertex lifted off an end plane all fail one of the checks instead of being
//! approximated by a prism. A box is rejected here as well, because a
//! rectangular profile pulled along its normal is exactly a box and the box
//! detector names it more precisely. A faceted cylinder is, geometrically, a
//! polygonal prism; `shapes::try_build` runs the cylinder detector first, so
//! such a mesh keeps its analytic cylinder and never reaches this one.
//!
//! All lengths are relative to the mesh's own size and coordinate magnitude,
//! never to a world axis, so a rotated and translated part converts as
//! exactly as an axis-aligned one.

use std::collections::HashMap;

use ogeom::algo::{MeshSolid, make_face, make_polygon, make_prism};
use ogeom::core::Tolerances;
use ogeom::doc::Document;
use ogeom::geom::{PlaneSurface, SurfaceGeometry};
use ogeom::math::{Direction, Plane, Point, Vector};
use ogeom::topo::Triangulation;

use super::{ShapeKind, wrap};

type Vec3 = [f64; 3];

/// How far a vertex may stand off an end plane or the profile, as a share of
/// the mesh's bounding-box diagonal. Binary STL stores single precision
/// coordinates, which is well inside this for ordinary part sizes.
const LINEAR_SHARE: f64 = 1e-5;

/// Single precision is relative to the largest coordinate, not the part's
/// own size. A small part placed far from the origin needs this term. The
/// share is a little over one single-precision unit in the last place, which
/// is the half-step of the encoding grid a vertex may sit from its place.
const ENCODING_SHARE: f64 = 2e-7;

/// How many plane, profile and volume tolerances a check may use. The
/// measured quantities are fitted to a whole facet or loop, so a little
/// slack beyond the vertex tolerance is safe and keeps a noisy coordinate
/// from rejecting an otherwise exact prism.
const SLACK: f64 = 4.0;

/// How many distinct facet normals are tried as the extrusion axis. A prism
/// has one normal per profile edge plus the caps; ordinary CAD profiles are
/// far below this. Trial candidates are rejected in `O(vertices)` each, so
/// the cap is about keeping a pathological mesh from costing too much.
const MAX_AXES: usize = 64;

/// How many of the largest normals take part in cross products. The
/// extrusion axis is square to every wall, so a cross product of two
/// non-parallel wall normals recovers it even when the cap facets are small.
const CROSS_AXES: usize = 8;

/// The fewest facets a closed triangular prism can have: three side quads
/// (two triangles each) and two triangular caps.
const LEAST_TRIANGLES: usize = 8;

/// The fewest vertices: the same three-sided profile at both ends.
const LEAST_VERTICES: usize = 6;

pub(crate) fn detect(
    mesh: &Triangulation,
    tol: Tolerances,
) -> Option<(ShapeKind, Document, MeshSolid)> {
    // This detector is only started on a closed mesh by `try_build`, but it
    // is also called directly (by its tests and by anyone reusing it), so it
    // checks once more before trusting `volume()`.
    if !mesh.is_closed()
        || mesh.triangles.len() < LEAST_TRIANGLES
        || mesh.positions.len() < LEAST_VERTICES
    {
        return None;
    }

    // Require the mesh's own winding to be outward. Box and cylinder accept
    // either winding and flip what they build; a prism's caps and walls are
    // built from the profile's order, and an inward mesh would have to be
    // turned first, which is work this fast path does not need to do.
    let volume = mesh.volume();
    if !volume.is_finite() || volume <= 0.0 {
        return None;
    }

    let (low, high) = bounds(mesh)?;
    let diagonal = norm(sub(high, low));
    let largest = low
        .iter()
        .chain(high.iter())
        .fold(0.0_f64, |acc, value| acc.max(value.abs()));
    if !diagonal.is_finite() || diagonal <= 0.0 {
        return None;
    }
    let linear = (diagonal * LINEAR_SHARE)
        .max(largest * ENCODING_SHARE)
        .max(tol.confusion());
    if !linear.is_finite() || linear <= 0.0 {
        return None;
    }
    // A facet normal computed from coordinates good to `linear` is good to
    // about `linear / diagonal` radians. The clamp keeps a very clean file
    // from being held to machine precision and a very coarse one from
    // swallowing a real taper.
    let angular = (8.0 * linear / diagonal).clamp(1e-6, 1e-2);
    let cos_parallel = angular.cos();
    let sin_parallel = angular.sin();

    let facets = facet_data(mesh)?;
    let collinear_tolerance = linear * SLACK;
    let on_profile_tolerance = linear * SLACK;
    let corner_tolerance = linear * SLACK;

    for candidate in candidate_axes(&facets, cos_parallel) {
        let Some(fit) = fit(
            mesh,
            &facets,
            candidate,
            linear,
            collinear_tolerance,
            on_profile_tolerance,
            corner_tolerance,
            cos_parallel,
            sin_parallel,
            volume,
        ) else {
            continue;
        };

        let Ok(direction) = Direction::new(Vector::from_array(fit.axis), tol) else {
            continue;
        };
        let plane = Plane::through(fit.profile[0], direction);
        let surface: SurfaceGeometry = PlaneSurface::new(plane).into();
        let mut document = Document::new();
        let Ok(wire) = make_polygon(document.model_mut(), &fit.profile, true, tol) else {
            continue;
        };
        let Ok(face) = make_face(document.model_mut(), surface, &[wire.shape], tol) else {
            continue;
        };
        let travel = Vector::from_array(scale(fit.axis, fit.height));
        let Ok(built) = make_prism(document.model_mut(), &face.shape, travel, tol) else {
            continue;
        };
        let (document, solid) = wrap(
            document,
            built.shape,
            mesh.triangles.len(),
            fit.profile.len() + 2,
            0,
        );
        return Some(("extrusion", document, solid));
    }
    None
}

/// A triangle's outward unit normal and area. Degenerate triangles get a zero
/// area and are left out of every check that reads a normal.
struct Facet {
    normal: Vec3,
    area: f64,
}

/// A verified right prism: the axis (pointing from the low cap to the high
/// one), its height, and the profile in the low plane, wound counter-clockwise
/// about the axis.
struct Fit {
    axis: Vec3,
    height: f64,
    profile: Vec<Point>,
}

fn facet_data(mesh: &Triangulation) -> Option<Vec<Facet>> {
    let mut facets = Vec::with_capacity(mesh.triangles.len());
    for triangle in &mesh.triangles {
        let p0 = mesh.positions.get(triangle[0] as usize)?;
        let p1 = mesh.positions.get(triangle[1] as usize)?;
        let p2 = mesh.positions.get(triangle[2] as usize)?;
        let cross = cross(sub(point(*p1), point(*p0)), sub(point(*p2), point(*p0)));
        let magnitude = norm(cross);
        if !magnitude.is_finite() {
            return None;
        }
        let normal = if magnitude > 0.0 {
            scale(cross, 1.0 / magnitude)
        } else {
            [0.0; 3]
        };
        facets.push(Facet {
            normal,
            area: 0.5 * magnitude,
        });
    }
    Some(facets)
}

/// The facet directions worth trying as an extrusion axis.
///
/// The cap normal is itself one of the facet normals, and any two
/// non-parallel wall normals span the axis by their cross product. Largest
/// facets come first because caps are usually the largest flat regions; a
/// candidate that is really a wall is rejected quickly by the end-plane test.
fn candidate_axes(facets: &[Facet], cos_parallel: f64) -> Vec<Vec3> {
    let mut order: Vec<usize> = (0..facets.len())
        .filter(|&index| facets[index].area > 0.0)
        .collect();
    order.sort_unstable_by(|&a, &b| facets[b].area.total_cmp(&facets[a].area));

    let mut axes: Vec<Vec3> = Vec::new();
    for index in order {
        let normal = facets[index].normal;
        if axes
            .iter()
            .any(|axis| dot(*axis, normal).abs() >= cos_parallel)
        {
            continue;
        }
        axes.push(normal);
        if axes.len() == MAX_AXES {
            break;
        }
    }

    let mut candidates = axes.clone();
    let paired = axes.len().min(CROSS_AXES);
    for i in 0..paired {
        for j in (i + 1)..paired {
            let some_axis = cross(axes[i], axes[j]);
            // Nearly parallel normals say nothing about the direction square
            // to both; skip them rather than trust a cross product of noise.
            if norm(some_axis) < 0.5 {
                continue;
            }
            let Some(axis) = unit(some_axis) else {
                continue;
            };
            if candidates
                .iter()
                .any(|other| dot(*other, axis).abs() >= cos_parallel)
            {
                continue;
            }
            candidates.push(axis);
        }
    }
    candidates
}

/// Refine a candidate axis from every facet whose normal is parallel to it.
///
/// A single triangle's normal carries its own coordinates' rounding; the
/// area-weighted mean over both caps averages that out. The candidate may
/// come in either sign, so each facet is flipped to agree with it first.
fn refine_axis(facets: &[Facet], candidate: Vec3, cos_parallel: f64) -> Option<Vec3> {
    let mut sum = [0.0; 3];
    let mut weight = 0.0;
    for facet in facets {
        if facet.area <= 0.0 {
            continue;
        }
        let alignment = dot(facet.normal, candidate);
        if alignment.abs() < cos_parallel {
            continue;
        }
        let sign = if alignment < 0.0 { -1.0 } else { 1.0 };
        sum = add(sum, scale(facet.normal, sign * facet.area));
        weight += facet.area;
    }
    if weight <= 0.0 {
        return None;
    }
    let axis = unit(sum)?;
    // A candidate that pulled its own fit somewhere else was not a real
    // facet normal, or the facet normals around it disagree too much.
    (dot(axis, candidate).abs() >= cos_parallel).then_some(axis)
}

/// Which side of the two end planes each vertex is on, and the planes' own
/// positions along the axis.
struct Axial {
    low: Vec<bool>,
    low_offset: f64,
    high_offset: f64,
}

fn classify_vertices(mesh: &Triangulation, axis: Vec3, linear: f64) -> Option<Axial> {
    let slack = linear * SLACK;
    let mut used = vec![false; mesh.positions.len()];
    for triangle in &mesh.triangles {
        for &vertex in triangle {
            let slot = used.get_mut(vertex as usize)?;
            *slot = true;
        }
    }

    let mut at = vec![0.0; mesh.positions.len()];
    let mut low = f64::INFINITY;
    let mut high = f64::NEG_INFINITY;
    for (index, position) in mesh.positions.iter().enumerate() {
        if !used[index] {
            continue;
        }
        if !position.is_finite() {
            return None;
        }
        let value = dot(point(*position), axis);
        if !value.is_finite() {
            return None;
        }
        at[index] = value;
        low = low.min(value);
        high = high.max(value);
    }
    if !low.is_finite() || !high.is_finite() || high - low <= slack * 2.0 {
        return None;
    }

    // Start from the extremes, then move each plane to the mean of the
    // vertices assigned to it. Quantisation can put the extreme a little
    // outside the plane the rest of the cap lies on; the second pass removes
    // that bias. Two passes are enough because the split is already clean.
    let mut low_offset = low;
    let mut high_offset = high;
    let mut flags = vec![false; mesh.positions.len()];
    let mut settled = false;
    for _ in 0..3 {
        let mut low_sum = 0.0;
        let mut low_count = 0usize;
        let mut high_sum = 0.0;
        let mut high_count = 0usize;
        for (index, value) in at.iter().enumerate() {
            if !used[index] {
                continue;
            }
            let on_low = (value - low_offset).abs() <= slack;
            let on_high = (value - high_offset).abs() <= slack;
            if on_low == on_high {
                // On neither plane means this is not an extrusion along the
                // candidate axis; on both means the two planes are too close
                // to tell apart.
                return None;
            }
            flags[index] = on_low;
            if on_low {
                low_sum += value;
                low_count += 1;
            } else {
                high_sum += value;
                high_count += 1;
            }
        }
        if low_count < 3 || high_count < 3 {
            // A cap needs three points to enclose an area.
            return None;
        }
        let next_low = low_sum / low_count as f64;
        let next_high = high_sum / high_count as f64;
        if (next_low - low_offset).abs() <= f64::EPSILON * low_offset.abs().max(1.0)
            && (next_high - high_offset).abs() <= f64::EPSILON * high_offset.abs().max(1.0)
        {
            settled = true;
        }
        low_offset = next_low;
        high_offset = next_high;
        if settled {
            break;
        }
    }

    // The last assignment was made against the previous pair of means, so
    // check it once against the settled ones. A vertex left between the two
    // planes is exactly the feature a prism must not have.
    for (index, value) in at.iter().enumerate() {
        if !used[index] {
            continue;
        }
        let on_low = (value - low_offset).abs() <= slack;
        let on_high = (value - high_offset).abs() <= slack;
        if on_low == on_high {
            return None;
        }
        flags[index] = on_low;
    }
    if !(high_offset - low_offset).is_finite() || high_offset - low_offset <= slack * 2.0 {
        return None;
    }
    Some(Axial {
        low: flags,
        low_offset,
        high_offset,
    })
}

/// Verify one candidate axis and recover the profile, or reject it.
#[allow(clippy::too_many_arguments)]
fn fit(
    mesh: &Triangulation,
    facets: &[Facet],
    candidate: Vec3,
    linear: f64,
    collinear_tolerance: f64,
    on_profile_tolerance: f64,
    corner_tolerance: f64,
    cos_parallel: f64,
    sin_parallel: f64,
    volume: f64,
) -> Option<Fit> {
    let axis = refine_axis(facets, candidate, cos_parallel)?;
    let axial = classify_vertices(mesh, axis, linear)?;
    let height = axial.high_offset - axial.low_offset;

    // Every facet is either a cap (square to the axis, facing away from the
    // material) or a wall (parallel to the axis). A taper, a chamfer or a
    // rounded edge shows up here as a normal that is neither.
    let mut low_cap = Vec::new();
    let mut high_cap = Vec::new();
    let mut low_area = 0.0;
    let mut high_area = 0.0;
    for (index, triangle) in mesh.triangles.iter().enumerate() {
        let facet = &facets[index];
        let low_count = triangle
            .iter()
            .filter(|&&vertex| axial.low[vertex as usize])
            .count();
        match low_count {
            3 => {
                if facet.area <= 0.0 {
                    continue;
                }
                if dot(facet.normal, axis) > -cos_parallel {
                    return None;
                }
                low_area += facet.area;
                low_cap.push(index);
            }
            0 => {
                if facet.area <= 0.0 {
                    continue;
                }
                if dot(facet.normal, axis) < cos_parallel {
                    return None;
                }
                high_area += facet.area;
                high_cap.push(index);
            }
            _ => {
                if facet.area <= 0.0 {
                    continue;
                }
                if dot(facet.normal, axis).abs() > sin_parallel {
                    return None;
                }
            }
        }
    }
    if low_area <= 0.0 || high_area <= 0.0 {
        return None;
    }

    // The cap's rim, in walk order, then with points that only subdivide a
    // straight edge removed. The fixture's L cap carries six corners; an
    // exporter that has split a straight edge still yields six faces.
    let low_loop = boundary_loop(mesh, &low_cap)?;
    let low_projected = project_loop(mesh, &low_loop, axis, axial.low_offset)?;
    let mut profile = reduce_collinear(low_projected, collinear_tolerance)?;
    let mut polygon = planar_coordinates(&profile, axis);
    let mut area2 = signed_area(&polygon);
    if !area2.is_finite() {
        return None;
    }
    if area2 < 0.0 {
        profile.reverse();
        // The chart is relative to the profile's first point, and that point
        // just changed: rebuild it so every later check shares the origin.
        polygon = planar_coordinates(&profile, axis);
        area2 = -area2;
    }
    let polygon_area = area2 * 0.5;
    if !polygon_area.is_finite() || polygon_area <= linear * linear {
        return None;
    }

    // A right prism whose profile is a rectangle is a box. The box detector
    // names that solid, so leave it alone rather than claim it here.
    if is_rectangle(&polygon, sin_parallel) {
        return None;
    }

    // The far cap must be the same corner set, moved by exactly the height.
    let high_loop = boundary_loop(mesh, &high_cap)?;
    let high_projected = project_loop(mesh, &high_loop, axis, axial.high_offset)?;
    let high_corners = reduce_collinear(high_projected, collinear_tolerance)?;
    let shift = Vector::from_array(scale(axis, height));
    let high_over_low: Vec<Point> = high_corners.iter().map(|corner| *corner - shift).collect();
    if !corner_sets_match(&profile, &high_over_low, corner_tolerance) {
        return None;
    }

    let perimeter = polygon_perimeter(&polygon);
    let area_tolerance = polygon_area * 1e-6 + linear * perimeter * SLACK;
    if (low_area - polygon_area).abs() > area_tolerance
        || (high_area - polygon_area).abs() > area_tolerance
    {
        return None;
    }

    // Every cap vertex is inside the profile (interior triangulation points
    // are allowed), and every wall vertex projects onto its boundary. The
    // latter is what rules out a far cap that is not the near one moved.
    for (index, triangle) in mesh.triangles.iter().enumerate() {
        let facet = &facets[index];
        if facet.area <= 0.0 {
            continue;
        }
        let low_count = triangle
            .iter()
            .filter(|&&vertex| axial.low[vertex as usize])
            .count();
        if low_count == 3 || low_count == 0 {
            for &vertex in triangle {
                let coords = coordinate_of(mesh.positions[vertex as usize], profile[0], axis);
                if !on_boundary(coords, &polygon, on_profile_tolerance) && !inside(coords, &polygon)
                {
                    return None;
                }
            }
        } else {
            for &vertex in triangle {
                let coords = coordinate_of(mesh.positions[vertex as usize], profile[0], axis);
                if !on_boundary(coords, &polygon, on_profile_tolerance) {
                    return None;
                }
            }
        }
    }

    // The enclosed volume has to be the profile's area times the height.
    // This is the check a surface that folds over itself cannot pass while
    // still agreeing with every plane and vertex above.
    let expected = polygon_area * height;
    let surface_area = 2.0 * polygon_area + perimeter * height;
    let volume_tolerance = expected * 1e-5 + linear * surface_area * SLACK;
    if (volume - expected).abs() > volume_tolerance {
        return None;
    }

    Some(Fit {
        axis,
        height,
        profile,
    })
}

/// Walk the boundary edges of one cap into a single ordered loop.
///
/// An edge used once by the cap's triangles is on its rim; two uses are an
/// interior diagonal. The rim is walked in the direction the cap's triangles
/// traverse it, so the result is already a consistent ring. More than one
/// ring means a hole, which this fast path does not build.
fn boundary_loop(mesh: &Triangulation, cap_triangles: &[usize]) -> Option<Vec<u32>> {
    let mut uses: HashMap<(u32, u32), (usize, (u32, u32))> = HashMap::new();
    for &index in cap_triangles {
        let triangle = mesh.triangles[index];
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
                // Two boundary edges leaving one vertex is a pinch, not a
                // profile a single wire can follow.
                return None;
            }
        } else if count != 2 {
            return None;
        }
    }
    if boundary < 3 {
        return None;
    }

    // Start at a fixed vertex so a mesh always produces the same profile.
    let start = *next.keys().min()?;
    let mut loop_vertices = Vec::with_capacity(boundary);
    let mut current = start;
    loop {
        loop_vertices.push(current);
        current = *next.get(&current)?;
        if current == start {
            break;
        }
        if loop_vertices.len() > boundary {
            return None;
        }
    }
    // One ring uses every rim edge. Fewer means the cap has several rings.
    (loop_vertices.len() == boundary).then_some(loop_vertices)
}

/// Snap a cap's rim onto its fitted plane.
fn project_loop(
    mesh: &Triangulation,
    loop_vertices: &[u32],
    axis: Vec3,
    offset: f64,
) -> Option<Vec<Point>> {
    let mut points = Vec::with_capacity(loop_vertices.len());
    for &vertex in loop_vertices {
        let position = *mesh.positions.get(vertex as usize)?;
        let along = dot(point(position), axis) - offset;
        points.push(position - Vector::from_array(scale(axis, along)));
    }
    Some(points)
}

/// Remove points that only subdivide a straight edge of a coplanar loop.
fn reduce_collinear(points: Vec<Point>, tolerance: f64) -> Option<Vec<Point>> {
    let mut loop_points = points;
    while loop_points.len() > 3 {
        let count = loop_points.len();
        let mut redundant = None;
        for index in 0..count {
            let previous = loop_points[(index + count - 1) % count];
            let current = loop_points[index];
            let next = loop_points[(index + 1) % count];
            if between_on_straight_line(previous, current, next, tolerance) {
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

/// Whether `middle` lies on the straight segment from `start` to `end`, to
/// within `tolerance`.
fn between_on_straight_line(start: Point, middle: Point, end: Point, tolerance: f64) -> bool {
    let forward = sub(point(middle), point(start));
    let onward = sub(point(end), point(middle));
    let span = sub(point(end), point(start));
    let span_length = norm(span);
    if span_length <= tolerance {
        // The two ends coincide to within tolerance, so the middle point
        // adds nothing either.
        return true;
    }
    let distance = norm(cross(forward, span)) / span_length;
    distance <= tolerance
        && dot(forward, onward) > 0.0
        && dot(forward, span) > 0.0
        && dot(onward, span) > 0.0
}

/// The profile's points in a right-handed 2D chart whose normal is `axis`,
/// relative to the first point to keep small differences precise.
fn planar_coordinates(profile: &[Point], axis: Vec3) -> Vec<[f64; 2]> {
    let origin = profile[0];
    profile
        .iter()
        .map(|point| coordinate_of(*point, origin, axis))
        .collect()
}

fn coordinate_of(position: Point, origin: Point, axis: Vec3) -> [f64; 2] {
    let (x, y) = perpendicular_basis(axis);
    let offset = sub(point(position), point(origin));
    [dot(offset, x), dot(offset, y)]
}

/// Two directions perpendicular to `axis` and to each other, with
/// `x × y == axis`.
fn perpendicular_basis(axis: Vec3) -> (Vec3, Vec3) {
    let reference = if axis[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let x = unit(sub(reference, scale(axis, dot(reference, axis)))).unwrap_or([1.0, 0.0, 0.0]);
    (x, cross(axis, x))
}

fn signed_area(polygon: &[[f64; 2]]) -> f64 {
    let mut sum = 0.0;
    for index in 0..polygon.len() {
        let a = polygon[index];
        let b = polygon[(index + 1) % polygon.len()];
        sum += a[0] * b[1] - b[0] * a[1];
    }
    sum
}

fn polygon_perimeter(polygon: &[[f64; 2]]) -> f64 {
    let mut sum = 0.0;
    for index in 0..polygon.len() {
        let a = polygon[index];
        let b = polygon[(index + 1) % polygon.len()];
        sum += ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
    }
    sum
}

/// Whether a four-corner profile is a rectangle within the angular
/// tolerance. Such a profile pulled along its normal is a box.
fn is_rectangle(polygon: &[[f64; 2]], sin_parallel: f64) -> bool {
    if polygon.len() != 4 {
        return false;
    }
    let tolerance = sin_parallel.max(1e-9);
    for index in 0..4 {
        let a = polygon[index];
        let b = polygon[(index + 1) % 4];
        let c = polygon[(index + 2) % 4];
        let first = [b[0] - a[0], b[1] - a[1]];
        let second = [c[0] - b[0], c[1] - b[1]];
        let scale = (first[0] * first[0] + first[1] * first[1]).sqrt()
            * (second[0] * second[0] + second[1] * second[1]).sqrt();
        if scale <= 0.0 {
            return false;
        }
        let cosine = (first[0] * second[0] + first[1] * second[1]) / scale;
        if cosine.abs() > tolerance {
            return false;
        }
    }
    true
}

fn corner_sets_match(low: &[Point], high_over_low: &[Point], tolerance: f64) -> bool {
    if low.len() != high_over_low.len() {
        return false;
    }
    let mut taken = vec![false; high_over_low.len()];
    for corner in low {
        let mut found = false;
        for (index, other) in high_over_low.iter().enumerate() {
            if !taken[index] && corner.distance(*other) <= tolerance {
                taken[index] = true;
                found = true;
                break;
            }
        }
        if !found {
            return false;
        }
    }
    true
}

fn on_boundary(point: [f64; 2], polygon: &[[f64; 2]], tolerance: f64) -> bool {
    for index in 0..polygon.len() {
        let a = polygon[index];
        let b = polygon[(index + 1) % polygon.len()];
        if distance_to_segment(point, a, b) <= tolerance {
            return true;
        }
    }
    false
}

/// Ray-crossing test for a point strictly inside a simple polygon. Points on
/// the boundary are answered separately by [`on_boundary`].
fn inside(point: [f64; 2], polygon: &[[f64; 2]]) -> bool {
    let mut inside = false;
    for index in 0..polygon.len() {
        let a = polygon[index];
        let b = polygon[(index + 1) % polygon.len()];
        if (a[1] > point[1]) != (b[1] > point[1]) {
            let crossing = a[0] + (point[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
            if point[0] < crossing {
                inside = !inside;
            }
        }
    }
    inside
}

fn distance_to_segment(point: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let span = [b[0] - a[0], b[1] - a[1]];
    let length2 = span[0] * span[0] + span[1] * span[1];
    if length2 <= 0.0 {
        return ((point[0] - a[0]).powi(2) + (point[1] - a[1]).powi(2)).sqrt();
    }
    let offset = [point[0] - a[0], point[1] - a[1]];
    let t = ((offset[0] * span[0] + offset[1] * span[1]) / length2).clamp(0.0, 1.0);
    let nearest = [a[0] + span[0] * t, a[1] + span[1] * t];
    ((point[0] - nearest[0]).powi(2) + (point[1] - nearest[1]).powi(2)).sqrt()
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
    use ogeom::algo::{
        make_box, make_cone, make_cylinder, make_prism_tapered, make_sphere, make_torus,
        volume_properties,
    };
    use ogeom::mesh::{Deflection, triangulate};
    use ogeom::topo::{Model, Shape, ShapeType, explore_unique};

    use super::*;

    const L_PROFILE: [(f64, f64); 6] = [
        (0.0, 0.0),
        (20.0, 0.0),
        (20.0, 6.0),
        (8.0, 6.0),
        (8.0, 14.0),
        (0.0, 14.0),
    ];
    const L_AREA: f64 = 184.0;
    const L_HEIGHT: f64 = 10.0;

    fn tolerance() -> Tolerances {
        Tolerances::millimetres()
    }

    fn triangulated(build: impl FnOnce(&mut Model) -> Shape) -> Triangulation {
        let mut document = Document::new();
        let shape = build(document.model_mut());
        triangulate(document.model(), &shape, Deflection::default(), tolerance())
            .expect("the primitive triangulates")
    }

    fn direction(coords: [f64; 3]) -> Direction {
        Direction::new(Vector::from_array(coords), tolerance()).expect("axis")
    }

    /// A planar face over `profile`, lying in the frame through `origin`.
    fn profile_face(
        model: &mut Model,
        origin: Point,
        normal: Direction,
        profile: &[(f64, f64)],
    ) -> Shape {
        let frame = ogeom::math::Frame::about(origin, normal);
        let points: Vec<Point> = profile
            .iter()
            .map(|&(u, v)| frame.origin() + frame.x().vector() * u + frame.y().vector() * v)
            .collect();
        let wire = make_polygon(model, &points, true, tolerance())
            .expect("profile wire")
            .shape;
        let surface: SurfaceGeometry = PlaneSurface::new(Plane::new(frame)).into();
        make_face(model, surface, &[wire], tolerance())
            .expect("profile face")
            .shape
    }

    fn prism_mesh(
        origin: Point,
        normal: Direction,
        profile: &[(f64, f64)],
        height: f64,
    ) -> Triangulation {
        triangulated(|model| {
            let face = profile_face(model, origin, normal, profile);
            make_prism(model, &face, normal.vector() * height, tolerance())
                .expect("prism")
                .shape
        })
    }

    fn l_prism_mesh() -> Triangulation {
        prism_mesh(Point::ORIGIN, Direction::Z, &L_PROFILE, L_HEIGHT)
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

    fn assert_built_l(mesh: &Triangulation, volume_share: f64) {
        let (kind, document, solid) = detect(mesh, tolerance()).expect("the L prism is recognised");
        assert_eq!(kind, "extrusion");
        assert!(solid.closed);
        assert_eq!(solid.report.faces, 8);
        assert_eq!(solid.report.curved_faces, 0);
        assert_eq!(solid.report.triangles, mesh.triangles.len());

        let faces = explore_unique(document.model(), &solid.shape, ShapeType::Face)
            .expect("the solid's faces");
        assert_eq!(faces.len(), 8);
        for face in &faces {
            let data = document
                .model()
                .node(face)
                .and_then(|node| node.data().as_face())
                .expect("a face node");
            assert!(
                matches!(
                    document.model().geometry().surface(data.surface),
                    Some(SurfaceGeometry::Plane(_))
                ),
                "every face of an extrusion is planar"
            );
        }

        let properties = volume_properties(
            document.model(),
            &solid.shape,
            Deflection::default(),
            tolerance(),
        )
        .expect("the built solid measures");
        let expected = L_AREA * L_HEIGHT;
        assert!(
            (properties.mass - expected).abs() <= expected * volume_share,
            "volume {} should be {expected}",
            properties.mass
        );
    }

    #[test]
    fn detects_axis_aligned_l_prism() {
        let mesh = l_prism_mesh();
        assert_eq!(mesh.triangles.len(), 20);
        assert_built_l(&mesh, 1e-12);
    }

    #[test]
    fn detects_rotated_translated_quantized_l_prism() {
        let mut mesh = prism_mesh(
            Point::new(7.0, -4.0, 3.0),
            direction([1.0, 2.0, 3.0]),
            &L_PROFILE,
            L_HEIGHT,
        );
        quantize(&mut mesh);
        assert_built_l(&mesh, 1e-6);
    }

    #[test]
    fn detects_far_from_origin_l_prism() {
        let mut mesh = prism_mesh(
            Point::new(1.0e5, -2.0e5, 3.0e5),
            direction([1.0, 2.0, 3.0]),
            &L_PROFILE,
            L_HEIGHT,
        );
        quantize(&mut mesh);
        // Single precision at these coordinates places a vertex on a grid
        // about 0.03 mm wide, so the profile the mesh itself describes is no
        // longer exactly 184 mm^2.
        assert_built_l(&mesh, 1e-2);
    }

    #[test]
    fn rejects_perturbed_l_prism() {
        // A corner lifted off the far cap.
        let mut mesh = l_prism_mesh();
        let corner = mesh
            .positions
            .iter()
            .position(|position| position.z > L_HEIGHT * 0.5)
            .expect("a far-cap corner");
        mesh.positions[corner].z += 0.05;
        assert!(mesh.is_closed());
        assert!(detect(&mesh, tolerance()).is_none());

        // A corner moved inside the far cap's plane: the far cap is no
        // longer the near one moved, even though every plane still holds.
        let mut mesh = l_prism_mesh();
        let corner = mesh
            .positions
            .iter()
            .position(|position| position.x < -1.0 && position.z > L_HEIGHT * 0.5)
            .expect("a far-cap corner");
        mesh.positions[corner].x -= 0.5;
        assert!(mesh.is_closed());
        assert!(detect(&mesh, tolerance()).is_none());
    }

    #[test]
    fn rejects_box_which_has_a_more_specific_path() {
        let mesh = triangulated(|model| {
            make_box(
                model,
                ogeom::math::Frame::WORLD,
                (40.0, 30.0, 20.0),
                tolerance(),
            )
            .expect("box")
            .shape
        });
        assert!(detect(&mesh, tolerance()).is_none());
    }

    #[test]
    fn rejects_cone_sphere_and_torus() {
        let cone = triangulated(|model| {
            make_cone(
                model,
                ogeom::math::Frame::WORLD,
                10.0,
                0.0,
                20.0,
                tolerance(),
            )
            .expect("cone")
            .shape
        });
        let sphere = triangulated(|model| {
            make_sphere(
                model,
                ogeom::math::Frame::about(Point::ORIGIN, Direction::Z),
                10.0,
                tolerance(),
            )
            .expect("sphere")
            .shape
        });
        let torus = triangulated(|model| {
            make_torus(model, ogeom::math::Frame::WORLD, 12.0, 4.0, tolerance())
                .expect("torus")
                .shape
        });
        for (name, mesh) in [("cone", cone), ("sphere", sphere), ("torus", torus)] {
            assert!(mesh.is_closed(), "the {name} mesh is closed");
            assert!(
                detect(&mesh, tolerance()).is_none(),
                "{name} is not a prism"
            );
        }
    }

    #[test]
    fn curved_primitives_take_their_own_fast_path_first() {
        // A faceted cylinder is itself a polygonal prism; `try_build` runs
        // the cylinder detector before this one, so the analytic cylinder
        // wins. These assertions pin that precedence, not a geometric
        // difference `detect` could see on its own.
        let cylinder = triangulated(|model| {
            make_cylinder(model, ogeom::math::Frame::WORLD, 10.0, 20.0, tolerance())
                .expect("cylinder")
                .shape
        });
        assert_eq!(
            crate::shapes::try_build(&cylinder, tolerance()).map(|found| found.0),
            Some("cylinder")
        );

        let box_mesh = triangulated(|model| {
            make_box(
                model,
                ogeom::math::Frame::WORLD,
                (40.0, 30.0, 20.0),
                tolerance(),
            )
            .expect("box")
            .shape
        });
        assert_eq!(
            crate::shapes::try_build(&box_mesh, tolerance()).map(|found| found.0),
            Some("box")
        );

        let cone = triangulated(|model| {
            make_cone(
                model,
                ogeom::math::Frame::WORLD,
                10.0,
                0.0,
                20.0,
                tolerance(),
            )
            .expect("cone")
            .shape
        });
        assert_eq!(
            crate::shapes::try_build(&cone, tolerance()).map(|found| found.0),
            Some("cone")
        );

        let torus = triangulated(|model| {
            make_torus(model, ogeom::math::Frame::WORLD, 12.0, 4.0, tolerance())
                .expect("torus")
                .shape
        });
        assert_eq!(
            crate::shapes::try_build(&torus, tolerance()).map(|found| found.0),
            Some("torus")
        );
    }

    #[test]
    fn rejects_tapered_prism() {
        let mesh = triangulated(|model| {
            let face = profile_face(model, Point::ORIGIN, Direction::Z, &L_PROFILE);
            make_prism_tapered(
                model,
                &face,
                Direction::Z.vector() * L_HEIGHT,
                0.2,
                tolerance(),
            )
            .expect("tapered prism")
            .shape
        });
        assert!(mesh.is_closed());
        assert!(detect(&mesh, tolerance()).is_none());
    }

    #[test]
    fn rejects_prism_with_a_through_hole() {
        let mesh = triangulated(|model| {
            let plane = Plane::through(Point::ORIGIN, Direction::Z);
            let outer = [(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)];
            let inner = [(7.0, 7.0), (13.0, 7.0), (13.0, 13.0), (7.0, 13.0)];
            let ring = |profile: &[(f64, f64)]| -> Vec<Point> {
                profile
                    .iter()
                    .map(|&(u, v)| Point::new(u, v, 0.0))
                    .collect()
            };
            let outer_points = ring(&outer);
            let inner_points = ring(&inner);
            let outer_wire = make_polygon(model, &outer_points, true, tolerance())
                .expect("outer wire")
                .shape;
            let inner_wire = make_polygon(model, &inner_points, true, tolerance())
                .expect("inner wire")
                .shape;
            let surface: SurfaceGeometry = PlaneSurface::new(plane).into();
            let face = make_face(model, surface, &[outer_wire, inner_wire], tolerance())
                .expect("annular face")
                .shape;
            make_prism(model, &face, Direction::Z.vector() * L_HEIGHT, tolerance())
                .expect("prism with a hole")
                .shape
        });
        assert!(mesh.is_closed());
        assert!(detect(&mesh, tolerance()).is_none());
    }

    #[test]
    fn rejects_inward_wound_prism() {
        let mut mesh = l_prism_mesh();
        for triangle in &mut mesh.triangles {
            triangle.swap(1, 2);
        }
        assert!(mesh.is_closed());
        assert!(mesh.volume() < 0.0);
        assert!(detect(&mesh, tolerance()).is_none());
    }

    #[test]
    fn detects_a_five_sided_prism() {
        let profile = [
            (0.0, 0.0),
            (10.0, 0.0),
            (12.0, 7.0),
            (5.0, 12.0),
            (-2.0, 7.0),
        ];
        let mesh = prism_mesh(
            Point::new(3.0, -2.0, 5.0),
            direction([1.0, 1.0, 1.0]),
            &profile,
            8.0,
        );
        let (kind, document, solid) =
            detect(&mesh, tolerance()).expect("the pentagonal prism is recognised");
        assert_eq!(kind, "extrusion");
        assert_eq!(solid.report.faces, 7);
        assert_eq!(
            explore_unique(document.model(), &solid.shape, ShapeType::Face)
                .expect("faces")
                .len(),
            7
        );
    }
}
