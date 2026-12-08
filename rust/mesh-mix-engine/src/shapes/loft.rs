//! Recognise a mesh that is one ruled loft between two parallel planar
//! profiles: a base outline and a smaller (or larger) copy of it above.
//!
//! The detector finds the two cap planes from the mesh's own facet normals,
//! checks that every vertex lies on a cap or between them on the wall, reads
//! the outer boundary of each cap, fits the base outline as a closed cubic
//! B-spline, and checks that the top outline is an affine image of the base
//! one (a taper, possibly turned or shifted in its plane). The solid is then
//! built as one exact ruled B-spline wall between the fitted base curve and
//! its affine image, capped by two planes.
//!
//! A cap may also have one inner loop, which is accepted only when it is a
//! circle in the cap plane and the two inner circles are the same circle on
//! the same axis: a central cylindrical bore. The bore is cut through the
//! ruled loft with a cylinder, leaving annular caps. Any other hole (not a
//! circle, more than one, or a different radius or axis at the two caps)
//! rejects the mesh.
//!
//! That is deliberately stricter than "it has two parallel caps". A box, a
//! prism, a cylinder, a cone, a sphere, a torus and a part with a hole all
//! fail one of the checks. The top outline must be a genuine affine copy of
//! the base: a different lobe count, a profile that is not a scaled copy, or
//! a wall vertex that leaves the ruled surface all reject instead of being
//! approximated.
//!
//! All lengths are relative to the mesh's own size and coordinate magnitude,
//! never to a world axis, so a rotated and translated part converts as
//! exactly as an axis-aligned one.

use std::collections::{HashMap, HashSet};

use ogeom::algo::{
    MeshSolid, make_cylinder, make_edge, make_wire_welded, surface_properties, volume_properties,
};
use ogeom::core::Tolerances;
use ogeom::doc::Document;
use ogeom::geom::{BSplineCurve, Curve, Curve3d, SurfaceGeometry};
use ogeom::math::{Direction, Frame, Point, Vector};
use ogeom::mesh::Deflection;
use ogeom::offset::make_loft_solid;
use ogeom::topo::{ShapeType, Triangulation, explore_unique};

use super::{ShapeKind, wrap};

type Vec3 = [f64; 3];
type Vec2 = [f64; 2];

/// How far a vertex may stand off a cap plane, as a share of the mesh's
/// bounding-box diagonal. Binary STL stores single-precision coordinates,
/// which is well inside this for ordinary part sizes.
const LINEAR_SHARE: f64 = 1e-5;

/// Single precision is relative to the largest coordinate, not the part's
/// own size. A small part placed far from the origin needs this term.
const ENCODING_SHARE: f64 = 2e-7;

/// How many plane, wall and volume tolerances a check may use. The measured
/// quantities are fitted to a whole loop or plane, so a little slack beyond
/// the vertex tolerance is safe.
const SLACK: f64 = 4.0;

/// How many distinct facet normals are tried as the cap normal. A loft has
/// one cap direction; trial candidates are rejected in `O(vertices)` each.
const MAX_AXES: usize = 16;

/// How many of the largest normals take part in cross products, for a mesh
/// whose largest facet is a wall rather than a cap.
const CROSS_AXES: usize = 8;

/// The fewest facets a closed loft can have: three wall quads (two triangles
/// each) and two triangular caps.
const LEAST_TRIANGLES: usize = 8;

/// The fewest vertices: the same triangle at both ends, plus a wall row.
const LEAST_VERTICES: usize = 7;

/// The fewest points a fitted profile may have. A four-point loop is a box
/// or a diamond, not a spline profile.
const LEAST_LOOP_POINTS: usize = 6;

/// A profile loop with more points than this is left to general recognition:
/// fitting it would cost more than the fast path saves.
const MOST_LOOP_POINTS: usize = 4096;

/// The most control points a fitted profile may have.
const MOST_CONTROLS: usize = 4096;

/// How many points the two loops are resampled to when the taper's affine
/// map is estimated. Enough to locate the seam to a small fraction of a
/// tessellation segment, still tiny beside the fit itself.
const ALIGN_SAMPLES: usize = 128;

/// The tightest collinear reduction used to tell a polygon from a smooth
/// profile. A point on a straight tessellated edge is removed; a spline's
/// sagitta is not.
const POLYGON_SHARE: f64 = 0.25;

/// A reduced profile with at most this many corners may be a polygon. The
/// primitive and extrusion detectors name such solids; a loft between
/// polygons would just trade one polygon for another.
const MOST_POLYGON_CORNERS: usize = 64;

/// The most faces the built loft may have. A single closed section edge makes
/// one wall face; a few more are accepted in case the kernel splits at a
/// seam, but thousands are not a fast path.
const MOST_FACES: usize = 64;

/// How many edges a fitted profile is cut into before lofting. One closed
/// periodic face integrates badly in OpenCASCADE's default volume rule (the
/// tapered boss read back 4,043 mm³ against 4,292); several trimmed wall
/// faces, as the native loft has, keep the volume exact.
const PROFILE_SEGMENTS: usize = 9;

/// How far the bore cutter stands beyond each cap, as a share of the loft
/// height. The cylinder must pass fully through the loft so its own caps are
/// outside the result; the exact overshoot does not change the removed
/// volume.
const BORE_OVERSHOOT: f64 = 0.25;

/// A central cylindrical bore through both caps, in the cap chart.
struct Bore {
    /// The circle's centre, in `(ex, ey)` from the fit's `origin`.
    centre: Vec2,
    radius: f64,
    /// The two cap inner rim polygons' areas. They are equal for a true
    /// cylinder; the mean is the cross-section area the mesh's inner wall
    /// removes per unit height.
    low_area: f64,
    high_area: f64,
}

impl Bore {
    /// The cross-section area of the mesh's own inner prism.
    fn area(&self) -> f64 {
        0.5 * (self.low_area + self.high_area)
    }
}

pub(crate) fn detect(
    mesh: &Triangulation,
    tol: Tolerances,
) -> Option<(ShapeKind, Document, MeshSolid)> {
    // The caller tries this only on a closed mesh, but the detector is also
    // called directly by its tests, so it checks once more before trusting
    // `volume()`.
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
    // An inward-wound shell encloses the same region with a negative sign.
    // The detector may only claim a solid whose outside faces out.
    let volume = mesh.volume();
    if !volume.is_finite() || volume <= 0.0 {
        return None;
    }
    if !one_component(mesh) {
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

    // A solid that fills most of its bounding box is a box or a prism, not a
    // taper. This cheap gate keeps a dense block out of the loop fits.
    if fill_ratio(mesh).is_some_and(|fill| fill > 0.92) {
        return None;
    }

    let facets = facet_data(mesh)?;
    let cap_slack = linear * SLACK;
    let collinear = linear * 2.0;
    let polygon = linear * POLYGON_SHARE;

    let candidates = candidate_axes(&facets, cos_parallel);
    for candidate in candidates {
        let Some(fit) = fit_profiles(
            mesh,
            tol,
            &facets,
            candidate,
            linear,
            cap_slack,
            collinear,
            polygon,
            cos_parallel,
            volume,
        ) else {
            continue;
        };
        if let Some(found) = build_and_verify(mesh, tol, &fit, linear, diagonal) {
            return Some(found);
        }
    }
    None
}

/// A triangle's outward unit normal and area.
struct Facet {
    normal: Vec3,
    area: f64,
}

/// A verified pair of profiles, before the B-rep is built.
struct Fit {
    axis: Vec3,
    low_offset: f64,
    high_offset: f64,
    /// The base loop, in order about `axis`, in the low plane.
    base_loop: Vec<Vec3>,
    /// The top loop, in the same order about `axis`, in the high plane.
    top_loop: Vec<Vec3>,
    /// The two cap areas, from the mesh's own cap triangles.
    base_area: f64,
    top_area: f64,
    /// The plane chart: `origin + x * u + y * v`.
    origin: Vec3,
    ex: Vec3,
    ey: Vec3,
    /// The fitted base curve, in world space.
    curve: BSplineCurve,
    /// The affine map from the base profile to the top, in `(ex, ey)`.
    map: Affine2,
    /// The central cylindrical bore, when both caps have one inner circle.
    bore: Option<Bore>,
}

/// A 2D affine map `p -> M p + t`, in the chart of the cap planes.
#[derive(Clone, Copy, Debug)]
struct Affine2 {
    m: [[f64; 2]; 2],
    t: Vec2,
}

impl Affine2 {
    fn apply(&self, p: Vec2) -> Vec2 {
        [
            self.m[0][0] * p[0] + self.m[0][1] * p[1] + self.t[0],
            self.m[1][0] * p[0] + self.m[1][1] * p[1] + self.t[1],
        ]
    }

    fn determinant(&self) -> f64 {
        self.m[0][0] * self.m[1][1] - self.m[0][1] * self.m[1][0]
    }

    fn trace(&self) -> f64 {
        self.m[0][0] + self.m[1][1]
    }

    /// `(1 - s) I + s M`, the map from the base profile to the cross-section
    /// at fraction `s` of the height.
    fn blend(&self, s: f64) -> Affine2 {
        let a = 1.0 - s;
        Affine2 {
            m: [
                [a + s * self.m[0][0], s * self.m[0][1]],
                [s * self.m[1][0], a + s * self.m[1][1]],
            ],
            t: [s * self.t[0], s * self.t[1]],
        }
    }

    fn inverse(&self) -> Option<Affine2> {
        let det = self.determinant();
        if !det.is_finite() || det.abs() <= 1e-18 {
            return None;
        }
        let inv = [
            [self.m[1][1] / det, -self.m[0][1] / det],
            [-self.m[1][0] / det, self.m[0][0] / det],
        ];
        let t = [
            -(inv[0][0] * self.t[0] + inv[0][1] * self.t[1]),
            -(inv[1][0] * self.t[0] + inv[1][1] * self.t[1]),
        ];
        Some(Affine2 { m: inv, t })
    }

    fn max_singular(&self) -> f64 {
        // The larger singular value of a 2x2 matrix.
        let a = self.m[0][0];
        let b = self.m[0][1];
        let c = self.m[1][0];
        let d = self.m[1][1];
        let sum = a * a + b * b + c * c + d * d;
        let det = (a * d - b * c).abs();
        let root = (sum * sum - 4.0 * det * det).max(0.0).sqrt();
        (0.5 * (sum + root)).sqrt()
    }
}

fn facet_data(mesh: &Triangulation) -> Option<Vec<Facet>> {
    let mut facets = Vec::with_capacity(mesh.triangles.len());
    for triangle in &mesh.triangles {
        let p0 = point(*mesh.positions.get(triangle[0] as usize)?);
        let p1 = point(*mesh.positions.get(triangle[1] as usize)?);
        let p2 = point(*mesh.positions.get(triangle[2] as usize)?);
        let cross = cross(sub(p1, p0), sub(p2, p0));
        let magnitude = norm(cross);
        if !magnitude.is_finite() {
            return None;
        }
        facets.push(Facet {
            normal: if magnitude > 0.0 {
                scale(cross, 1.0 / magnitude)
            } else {
                [0.0; 3]
            },
            area: 0.5 * magnitude,
        });
    }
    Some(facets)
}

/// The facet directions worth trying as the cap normal.
///
/// The cap normal is itself one of the facet normals, and any two
/// non-parallel wall normals span the taper direction by their cross
/// product. Largest facets come first because caps are usually the largest
/// flat regions; a candidate that is really a wall is rejected quickly by
/// the two-plane test.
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
            let span = cross(axes[i], axes[j]);
            if norm(span) < 0.1 {
                continue;
            }
            let Some(axis) = unit(span) else {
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
/// A single triangle's normal carries its own coordinates' rounding; the
/// area-weighted mean over both caps averages that out.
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
    (dot(axis, candidate).abs() >= cos_parallel).then_some(axis)
}

/// Which side of the two cap planes each vertex is on.
struct Axial {
    low: Vec<bool>,
    high: Vec<bool>,
    low_offset: f64,
    high_offset: f64,
}

fn classify_vertices(mesh: &Triangulation, axis: Vec3, slack: f64) -> Option<Axial> {
    let mut used = vec![false; mesh.positions.len()];
    for triangle in &mesh.triangles {
        for &vertex in triangle {
            *used.get_mut(vertex as usize)? = true;
        }
    }

    let mut at = vec![0.0; mesh.positions.len()];
    let mut low = f64::INFINITY;
    let mut high = f64::NEG_INFINITY;
    for (index, position) in mesh.positions.iter().enumerate() {
        if !used[index] {
            continue;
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
    // that bias.
    let mut low_offset = low;
    let mut high_offset = high;
    let mut low_flags = vec![false; mesh.positions.len()];
    let mut high_flags = vec![false; mesh.positions.len()];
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
            if on_low && on_high {
                return None;
            }
            if on_low {
                low_sum += value;
                low_count += 1;
            } else if on_high {
                high_sum += value;
                high_count += 1;
            }
        }
        if low_count < 3 || high_count < 3 {
            return None;
        }
        let next_low = low_sum / low_count as f64;
        let next_high = high_sum / high_count as f64;
        let settled = (next_low - low_offset).abs() <= f64::EPSILON * low_offset.abs().max(1.0)
            && (next_high - high_offset).abs() <= f64::EPSILON * high_offset.abs().max(1.0);
        low_offset = next_low;
        high_offset = next_high;
        if settled {
            break;
        }
    }

    // The last assignment was made against the previous pair of means, so
    // check it once against the settled ones. A vertex left between the two
    // planes is a wall vertex, which is expected; a vertex on both is not.
    for (index, value) in at.iter().enumerate() {
        if !used[index] {
            continue;
        }
        let on_low = (value - low_offset).abs() <= slack;
        let on_high = (value - high_offset).abs() <= slack;
        if on_low && on_high {
            return None;
        }
        low_flags[index] = on_low;
        high_flags[index] = on_high;
    }
    if !(high_offset - low_offset).is_finite() || high_offset - low_offset <= slack * 2.0 {
        return None;
    }
    Some(Axial {
        low: low_flags,
        high: high_flags,
        low_offset,
        high_offset,
    })
}

/// Verify one candidate axis and recover the two profiles, or reject it.
#[allow(clippy::too_many_arguments)]
fn fit_profiles(
    mesh: &Triangulation,
    tol: Tolerances,
    facets: &[Facet],
    candidate: Vec3,
    linear: f64,
    cap_slack: f64,
    collinear: f64,
    polygon: f64,
    cos_parallel: f64,
    volume: f64,
) -> Option<Fit> {
    let mut axis = refine_axis(facets, candidate, cos_parallel)?;
    let mut axial = classify_vertices(mesh, axis, cap_slack)?;

    // `axis` came in with an arbitrary sign. Put it so the low cap's
    // outward normal is -axis; otherwise the cap checks below would call a
    // perfectly good cap inside out. Swapping the two planes is exact: the
    // dot products simply change sign.
    let mut low_normal = [0.0; 3];
    for (index, triangle) in mesh.triangles.iter().enumerate() {
        if triangle.iter().all(|&vertex| axial.low[vertex as usize]) {
            low_normal = add(low_normal, scale(facets[index].normal, facets[index].area));
        }
    }
    if dot(low_normal, axis) > 0.0 {
        axis = scale(axis, -1.0);
        std::mem::swap(&mut axial.low, &mut axial.high);
        let low = axial.low_offset;
        axial.low_offset = -axial.high_offset;
        axial.high_offset = -low;
    }
    let height = axial.high_offset - axial.low_offset;

    let mut base_cap = Vec::new();
    let mut top_cap = Vec::new();
    let mut base_area = 0.0;
    let mut top_area = 0.0;
    let mut wall_facets = 0usize;
    for (index, triangle) in mesh.triangles.iter().enumerate() {
        let facet = &facets[index];
        if facet.area <= linear * linear {
            continue;
        }
        let low_count = triangle
            .iter()
            .filter(|&&vertex| axial.low[vertex as usize])
            .count();
        let high_count = triangle
            .iter()
            .filter(|&&vertex| axial.high[vertex as usize])
            .count();
        if low_count == 3 {
            // The base cap faces away from the material, along -axis.
            if dot(facet.normal, axis) > -cos_parallel {
                return None;
            }
            base_area += facet.area;
            base_cap.push(index);
        } else if high_count == 3 {
            if dot(facet.normal, axis) < cos_parallel {
                return None;
            }
            top_area += facet.area;
            top_cap.push(index);
        } else {
            wall_facets += 1;
            // A wall facet may lean by the taper, but it must not be a
            // second horizontal cap band with a majority of cap vertices.
            if low_count + high_count > 0 && dot(facet.normal, axis).abs() > cos_parallel {
                return None;
            }
        }
    }
    if base_area <= linear * linear || top_area <= linear * linear || wall_facets < 2 {
        return None;
    }

    // The two caps' rims. A hole adds a second ring; this fast path supports
    // one central circular bore and nothing else.
    let base_rings = boundary_loops(mesh, &base_cap)?;
    let top_rings = boundary_loops(mesh, &top_cap)?;
    if base_rings.len() > 2 || top_rings.len() > 2 || base_rings.len() != top_rings.len() {
        return None;
    }

    let (ex, ey) = perpendicular_basis(axis);
    let base_projected = base_rings
        .iter()
        .map(|ring| project_loop(mesh, ring, axis, axial.low_offset, linear))
        .collect::<Option<Vec<_>>>()?;
    let top_projected = top_rings
        .iter()
        .map(|ring| project_loop(mesh, ring, axis, axial.high_offset, linear))
        .collect::<Option<Vec<_>>>()?;
    let chart_origin = *base_projected.first()?.first()?;
    let base_outer = outer_ring(&base_projected, chart_origin, ex, ey)?;
    let top_outer = outer_ring(&top_projected, chart_origin, ex, ey)?;
    let mut base_loop = base_projected[base_outer].clone();
    let mut top_loop = top_projected[top_outer].clone();
    let base_inner = (base_projected.len() == 2).then(|| base_projected[1 - base_outer].clone());
    let top_inner = (top_projected.len() == 2).then(|| top_projected[1 - top_outer].clone());
    if base_loop.len() < LEAST_LOOP_POINTS || top_loop.len() < LEAST_LOOP_POINTS {
        return None;
    }
    if base_loop.len() > MOST_LOOP_POINTS || top_loop.len() > MOST_LOOP_POINTS {
        return None;
    }

    let origin = base_loop.first().copied()?;
    let mut base_2d = planar_points(&base_loop, origin, ex, ey);
    let mut top_2d = planar_points(&top_loop, origin, ex, ey);

    // Both rings are walked the way their cap's triangles traverse them, and
    // the two caps face opposite ways. Turn both counter-clockwise about
    // `axis` so the loft does not twist. The raw signs still say whether a
    // second ring is a hole (opposite winding) or an island (same winding).
    let base_winding = signed_area(&base_2d);
    let top_winding = signed_area(&top_2d);
    if signed_area(&base_2d) < 0.0 {
        base_2d.reverse();
        base_loop.reverse();
    }
    if signed_area(&top_2d) < 0.0 {
        top_2d.reverse();
        top_loop.reverse();
    }
    if signed_area(&base_2d) <= linear * linear || signed_area(&top_2d) <= linear * linear {
        return None;
    }
    if !is_simple(&base_2d, collinear) || !is_simple(&top_2d, collinear) {
        return None;
    }

    // A polygon and a circle are handled by the box, prism, cylinder and
    // cone fast paths; a loft between either would just trade one polygonal
    // or circular representation for another.
    let base_reduced = reduce_collinear_2d(&base_2d, polygon)?;
    let top_reduced = reduce_collinear_2d(&top_2d, polygon)?;
    if is_polygon(&base_reduced, linear)
        || is_polygon(&top_reduced, linear)
        || is_circle(&base_2d, linear)
        || is_circle(&top_2d, linear)
    {
        return None;
    }

    // A hole is accepted only as one central cylindrical bore. Both inner
    // rims must wind against their cap's outer rim (a hole, not an island),
    // lie inside the profile, and be circles of one radius on one axis.
    let bore = match (base_inner.as_deref(), top_inner.as_deref()) {
        (None, None) => None,
        (Some(low), Some(high)) => {
            let low_2d = planar_points(low, origin, ex, ey);
            let high_2d = planar_points(high, origin, ex, ey);
            let low_area = signed_area(&low_2d);
            let high_area = signed_area(&high_2d);
            if base_winding * low_area >= 0.0
                || top_winding * high_area >= 0.0
                || !is_simple(&low_2d, collinear)
                || !is_simple(&high_2d, collinear)
                || !low_2d.iter().all(|point| inside(*point, &base_2d))
                || !high_2d.iter().all(|point| inside(*point, &top_2d))
            {
                return None;
            }
            let (low_centre, low_radius) = fit_circle(&low_2d, linear)?;
            let (high_centre, high_radius) = fit_circle(&high_2d, linear)?;
            let radius_tolerance = (linear * 8.0).max(low_radius.max(high_radius) * 1e-4);
            let centre_tolerance = radius_tolerance;
            let centre_offset = ((low_centre[0] - high_centre[0]).powi(2)
                + (low_centre[1] - high_centre[1]).powi(2))
            .sqrt();
            if (low_radius - high_radius).abs() > radius_tolerance
                || centre_offset > centre_tolerance
            {
                return None;
            }
            let centre = [
                0.5 * (low_centre[0] + high_centre[0]),
                0.5 * (low_centre[1] + high_centre[1]),
            ];
            let radius = 0.5 * (low_radius + high_radius);
            // The bore must pass through material, not out of the side
            // wall: keep a whole mesh tolerance between it and the outer rim.
            let clearance =
                min_loop_distance(centre, &base_2d).min(min_loop_distance(centre, &top_2d));
            if !clearance.is_finite() || clearance <= radius + linear * SLACK {
                return None;
            }
            Some(Bore {
                centre,
                radius,
                low_area,
                high_area: -high_area,
            })
        }
        _ => return None,
    };

    // Fit the base outline through the mesh's own rim points, with
    // arc-length parameters. The points lie on the original profile exactly;
    // chord-length parameters follow the tessellator's clustering instead
    // and bow the fitted curve between samples.
    let mut closed: Vec<Point> = base_loop.iter().map(|p| Point::from_array(*p)).collect();
    closed.push(closed[0]);
    let mut parameters = Vec::with_capacity(closed.len());
    parameters.push(0.0);
    let mut run = 0.0;
    for index in 0..base_loop.len() {
        run += norm(sub(
            base_loop[(index + 1) % base_loop.len()],
            base_loop[index],
        ));
        parameters.push(run);
    }
    if !run.is_finite() || run <= linear {
        return None;
    }
    for value in &mut parameters {
        *value /= run;
    }
    let curve = ogeom::geom::fit::interpolate_at(&closed, &parameters, 3, tol).ok()?;
    let mut fit_error = 0.0_f64;
    for (point, &parameter) in closed.iter().zip(&parameters) {
        let on_curve = curve.point_at(parameter, tol).ok()?;
        fit_error = fit_error.max(on_curve.distance(*point));
    }
    if fit_error > linear * 2.0 {
        return None;
    }
    if curve.control_points().len() > MOST_CONTROLS {
        return None;
    }
    if !curve.is_closed(tol) {
        return None;
    }
    // The mesh points are planar; pin the fitted curve to the same plane so
    // the cap and the wall share an exact edge.
    let curve = project_curve(curve, axis, axial.low_offset, tol)?;

    // Estimate the base-to-top affine map, including the seam alignment.
    let map = match fit_affine(&base_2d, &top_2d, &curve, tol, linear, &origin, ex, ey) {
        Some(map) => map,
        None => {
            return None;
        }
    };

    let perimeter = loop_perimeter(&base_2d);

    // An unchanged profile is an extrusion, not a loft. The seam may be
    // shifted by a fraction of a sample, so judge the linear part and allow
    // the translation that shift implies; a real taper changes the area.
    let unchanged_linear =
        (map.determinant() - 1.0).abs() <= 1e-4 && (map.trace() - 2.0).abs() <= 1e-4;
    let shift_tolerance = (linear * 20.0).max(perimeter * 2e-4);
    if unchanged_linear && norm2(map.t) <= shift_tolerance * shift_tolerance {
        return None;
    }
    if map.determinant() <= 1e-6 || map.determinant() > 1e6 {
        return None;
    }
    // A positive determinant keeps the two profiles similarly wound. A
    // reflection would make the wall pass through itself.
    if map.determinant() <= 0.0 {
        return None;
    }

    // The cap areas must agree with the affine scale: a different lobe count
    // or a profile that is not a scaled copy shows up here. The bore is a
    // cylinder, so it does not scale; recover each cap's outer area by
    // adding that cap's own inner polygon back.
    let (base_outer_area, top_outer_area) = match &bore {
        Some(inner) => (base_area + inner.low_area, top_area + inner.high_area),
        None => (base_area, top_area),
    };
    let area_share = top_outer_area / base_outer_area;
    let mapped_share = map.determinant().abs();
    let area_tolerance = area_share * 0.02 + linear * perimeter * SLACK / base_outer_area;
    if (area_share - mapped_share).abs() > area_tolerance {
        return None;
    }

    // The mesh's own volume must be the volume of the two cap polygons swept
    // between them, less the bore prism. This catches a mesh whose wall is a
    // different surface even when every vertex still happens to lie on two
    // planes.
    let integral = determinant_integral(&map)?;
    let (expected, surface_area) = match &bore {
        Some(inner) => {
            let outer_expected = height * base_outer_area * integral;
            let bore_volume = height * inner.area();
            (
                outer_expected - bore_volume,
                2.0 * (base_outer_area - inner.area())
                    + perimeter * height
                    + std::f64::consts::TAU * inner.radius * height,
            )
        }
        None => (
            height * base_area * integral,
            2.0 * base_area + perimeter * height,
        ),
    };
    let volume_tolerance = expected * 0.02 + linear * surface_area * SLACK;
    if (volume - expected).abs() > volume_tolerance {
        return None;
    }

    Some(Fit {
        axis,
        low_offset: axial.low_offset,
        high_offset: axial.high_offset,
        base_loop,
        top_loop,
        base_area,
        top_area,
        origin,
        ex,
        ey,
        curve,
        map,
        bore,
    })
}

/// Walk the boundary edges of one cap into ordered loops.
///
/// A cap without a hole has one loop; a cap with holes has one loop per rim.
/// Each boundary vertex must have exactly one outgoing boundary edge, so a
/// pinched cap where two rims meet at a vertex is rejected.
fn boundary_loops(mesh: &Triangulation, cap_triangles: &[usize]) -> Option<Vec<Vec<u32>>> {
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
                return None;
            }
        } else if count != 2 {
            return None;
        }
    }
    if boundary < 3 {
        return None;
    }

    let mut starts: Vec<u32> = next.keys().copied().collect();
    starts.sort_unstable();
    let mut seen: HashSet<u32> = HashSet::with_capacity(boundary);
    let mut loops = Vec::new();
    for start in starts {
        if seen.contains(&start) {
            continue;
        }
        let mut loop_vertices = Vec::new();
        let mut current = start;
        loop {
            if !seen.insert(current) {
                // A second rim reaching a vertex already used by this one is
                // a pinched or self-touching cap, not two separate rims.
                return None;
            }
            loop_vertices.push(current);
            current = *next.get(&current)?;
            if current == start {
                break;
            }
            if loop_vertices.len() > boundary {
                return None;
            }
        }
        if loop_vertices.len() < 3 {
            return None;
        }
        loops.push(loop_vertices);
    }
    if loops.is_empty() || loops.iter().map(Vec::len).sum::<usize>() != boundary {
        return None;
    }
    Some(loops)
}

/// Snap a cap's rim onto its fitted plane.
fn project_loop(
    mesh: &Triangulation,
    loop_vertices: &[u32],
    axis: Vec3,
    offset: f64,
    tolerance: f64,
) -> Option<Vec<Vec3>> {
    let mut points = Vec::with_capacity(loop_vertices.len());
    for &vertex in loop_vertices {
        let position = point(*mesh.positions.get(vertex as usize)?);
        let along = dot(position, axis) - offset;
        points.push(sub(position, scale(axis, along)));
    }
    // Drop a duplicated closing point and any consecutive points closer than
    // the mesh's own encoding. A near-zero chord leaves the fitter a
    // parameter interval it cannot solve well.
    let mut cleaned: Vec<Vec3> = Vec::with_capacity(points.len());
    for p in points {
        if cleaned
            .last()
            .is_none_or(|last| norm(sub(*last, p)) > tolerance)
        {
            cleaned.push(p);
        }
    }
    while cleaned.len() > 3 && norm(sub(cleaned[0], *cleaned.last()?)) <= tolerance {
        cleaned.pop();
    }
    (cleaned.len() >= 3).then_some(cleaned)
}

fn planar_points(points: &[Vec3], origin: Vec3, ex: Vec3, ey: Vec3) -> Vec<Vec2> {
    points
        .iter()
        .map(|p| {
            let offset = sub(*p, origin);
            [dot(offset, ex), dot(offset, ey)]
        })
        .collect()
}

fn signed_area(polygon: &[Vec2]) -> f64 {
    let mut sum = 0.0;
    for index in 0..polygon.len() {
        let a = polygon[index];
        let b = polygon[(index + 1) % polygon.len()];
        sum += a[0] * b[1] - b[0] * a[1];
    }
    0.5 * sum
}

fn loop_perimeter(polygon: &[Vec2]) -> f64 {
    let mut sum = 0.0;
    for index in 0..polygon.len() {
        let a = polygon[index];
        let b = polygon[(index + 1) % polygon.len()];
        sum += ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
    }
    sum
}

/// The index of the ring enclosing the largest area: the outer profile of a
/// cap. Any other ring is a hole (or an island, which the winding check
/// rejects later).
fn outer_ring(rings: &[Vec<Vec3>], origin: Vec3, ex: Vec3, ey: Vec3) -> Option<usize> {
    let mut best: Option<(f64, usize)> = None;
    for (index, ring) in rings.iter().enumerate() {
        let area = signed_area(&planar_points(ring, origin, ex, ey)).abs();
        if !area.is_finite() {
            return None;
        }
        if best.is_none_or(|(held, _)| area > held) {
            best = Some((area, index));
        }
    }
    best.map(|(_, index)| index)
}

/// The smallest distance from `point` to any edge of the loop.
fn min_loop_distance(point: Vec2, polygon: &[Vec2]) -> f64 {
    let mut smallest = f64::INFINITY;
    for index in 0..polygon.len() {
        smallest = smallest.min(distance_to_segment(
            point,
            polygon[index],
            polygon[(index + 1) % polygon.len()],
        ));
    }
    smallest
}

/// Remove points that only subdivide a straight edge, with the given
/// tolerance. Returns the reduced loop, or `None` if fewer than three points
/// remain.
fn reduce_collinear_2d(points: &[Vec2], tolerance: f64) -> Option<Vec<Vec2>> {
    let mut loop_points = points.to_vec();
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

fn between_on_straight_line(start: Vec2, middle: Vec2, end: Vec2, tolerance: f64) -> bool {
    let span = [end[0] - start[0], end[1] - start[1]];
    let span_length = (span[0] * span[0] + span[1] * span[1]).sqrt();
    if span_length <= tolerance {
        return true;
    }
    let arm = [middle[0] - start[0], middle[1] - start[1]];
    let distance = (arm[0] * span[1] - arm[1] * span[0]).abs() / span_length;
    let forward = [middle[0] - start[0], middle[1] - start[1]];
    let onward = [end[0] - middle[0], end[1] - middle[1]];
    distance <= tolerance
        && dot2(forward, span) > 0.0
        && dot2(onward, span) > 0.0
        && dot2(forward, onward) > 0.0
}

/// Whether the reduced loop has sharp corners: a polygon rather than a
/// smooth profile sampled by the tessellator.
///
/// A regular polygon with many sides has gentle corners and looks like a
/// circle; [`is_circle`] names that one. This catches the box, the prism and
/// the ordinary polygonal cap, whose corners are unmistakable.
fn is_polygon(reduced: &[Vec2], linear: f64) -> bool {
    if reduced.len() > MOST_POLYGON_CORNERS || reduced.len() < 3 {
        return false;
    }
    let mut sharpest = 0.0_f64;
    for index in 0..reduced.len() {
        let a = reduced[index];
        let b = reduced[(index + 1) % reduced.len()];
        let c = reduced[(index + 2) % reduced.len()];
        let first = [b[0] - a[0], b[1] - a[1]];
        let second = [c[0] - b[0], c[1] - b[1]];
        let first_length = (first[0] * first[0] + first[1] * first[1]).sqrt();
        let second_length = (second[0] * second[0] + second[1] * second[1]).sqrt();
        if first_length <= linear || second_length <= linear {
            continue;
        }
        let cosine = (dot2(first, second) / (first_length * second_length)).clamp(-1.0, 1.0);
        sharpest = sharpest.max(cosine.acos());
    }
    // Twenty degrees: a box corner is ninety, a triangle a hundred and
    // twenty, while a smooth profile's samples turn by a few degrees each.
    sharpest >= 20.0_f64.to_radians()
}

/// A least-squares circle through every loop point; a faceted cylinder or a
/// cone cap is a ring of points on one.
fn is_circle(points: &[Vec2], linear: f64) -> bool {
    fit_circle(points, linear).is_some()
}

/// Fit a circle to the loop and require every point to lie on it. Returns
/// the centre and radius, or `None` when the points are not a circle to the
/// mesh's own accuracy. A loop with fewer than six points is left out: four
/// points would fit a circle even when they are a square's corners.
fn fit_circle(points: &[Vec2], linear: f64) -> Option<(Vec2, f64)> {
    if points.len() < 6 {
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
    let centre = [solution[0], solution[1]];
    let radius_squared = solution[2] + centre[0] * centre[0] + centre[1] * centre[1];
    if !radius_squared.is_finite() || radius_squared <= 0.0 {
        return None;
    }
    let radius = radius_squared.sqrt();
    let allowed = (linear * 8.0).max(radius * 1e-4);
    let on_circle = points.iter().all(|point| {
        let distance = ((point[0] - centre[0]).powi(2) + (point[1] - centre[1]).powi(2)).sqrt();
        (distance - radius).abs() <= allowed
    });
    on_circle.then_some((centre, radius))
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

/// Whether two non-adjacent edges of the polygon cross.
fn is_simple(points: &[Vec2], linear: f64) -> bool {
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
                return false;
            }
        }
    }
    true
}

fn segments_cross(a: Vec2, b: Vec2, c: Vec2, d: Vec2, linear: f64) -> bool {
    let ab = [b[0] - a[0], b[1] - a[1]];
    let cd = [d[0] - c[0], d[1] - c[1]];
    let denominator = ab[0] * cd[1] - ab[1] * cd[0];
    if denominator.abs() <= 1e-18 {
        // Parallel or collinear. Overlap is a self-intersection only when
        // the segments actually share more than an end point.
        let length = (ab[0] * ab[0] + ab[1] * ab[1]).sqrt();
        if length <= 0.0 {
            return false;
        }
        let distance = (ab[0] * (c[1] - a[1]) - ab[1] * (c[0] - a[0])).abs() / length;
        if distance > linear * 2.0 {
            return false;
        }
        let t0 = ((c[0] - a[0]) * ab[0] + (c[1] - a[1]) * ab[1]) / (length * length);
        let t1 = ((d[0] - a[0]) * ab[0] + (d[1] - a[1]) * ab[1]) / (length * length);
        let low = t0.min(t1);
        let high = t0.max(t1);
        return low < 1.0 - 1e-9 && high > 1e-9;
    }
    let ac = [c[0] - a[0], c[1] - a[1]];
    let t = (ac[0] * cd[1] - ac[1] * cd[0]) / denominator;
    let u = (ac[0] * ab[1] - ac[1] * ab[0]) / denominator;
    (-1e-9..=1.0 + 1e-9).contains(&t) && (-1e-9..=1.0 + 1e-9).contains(&u)
}

/// Resample a closed polyline at `count` equal arc-length fractions,
/// starting at fraction `offset`.
fn resample_closed(points: &[Vec2], count: usize, offset: f64) -> Option<Vec<Vec2>> {
    if points.len() < 3 || count < 3 {
        return None;
    }
    let mut cumulative = Vec::with_capacity(points.len() + 1);
    cumulative.push(0.0);
    let mut total = 0.0;
    for index in 0..points.len() {
        let a = points[index];
        let b = points[(index + 1) % points.len()];
        total += ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
        cumulative.push(total);
    }
    if !total.is_finite() || total <= 0.0 {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for step in 0..count {
        let fraction = (step as f64 / count as f64 + offset).rem_euclid(1.0);
        let distance = fraction * total;
        // Binary search this fraction's own segment. A running index would
        // be wrong once the offset wraps past the seam.
        let mut low = 0usize;
        let mut high = points.len();
        while low + 1 < high {
            let middle = (low + high) / 2;
            if cumulative[middle] <= distance {
                low = middle;
            } else {
                high = middle;
            }
        }
        let segment = low.min(points.len() - 1);
        let a = points[segment];
        let b = points[(segment + 1) % points.len()];
        let start = cumulative[segment];
        let end = if segment + 1 < cumulative.len() {
            cumulative[segment + 1]
        } else {
            total
        };
        let fraction_along = if end > start {
            ((distance - start) / (end - start)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        out.push([
            a[0] + fraction_along * (b[0] - a[0]),
            a[1] + fraction_along * (b[1] - a[1]),
        ]);
    }
    Some(out)
}

/// Least-squares affine map from `a` to `b`.
fn affine_fit(a: &[Vec2], b: &[Vec2]) -> Option<(Affine2, f64)> {
    if a.len() != b.len() || a.len() < 3 {
        return None;
    }
    let n = a.len() as f64;
    let mut ca = [0.0; 2];
    let mut cb = [0.0; 2];
    for (p, q) in a.iter().zip(b) {
        ca[0] += p[0];
        ca[1] += p[1];
        cb[0] += q[0];
        cb[1] += q[1];
    }
    ca[0] /= n;
    ca[1] /= n;
    cb[0] /= n;
    cb[1] /= n;
    let mut sxx = [[0.0; 2]; 2];
    let mut sxb = [[0.0; 2]; 2];
    for (p, q) in a.iter().zip(b) {
        let x = [p[0] - ca[0], p[1] - ca[1]];
        let y = [q[0] - cb[0], q[1] - cb[1]];
        sxx[0][0] += x[0] * x[0];
        sxx[0][1] += x[0] * x[1];
        sxx[1][0] += x[1] * x[0];
        sxx[1][1] += x[1] * x[1];
        sxb[0][0] += x[0] * y[0];
        sxb[0][1] += x[0] * y[1];
        sxb[1][0] += x[1] * y[0];
        sxb[1][1] += x[1] * y[1];
    }
    let det = sxx[0][0] * sxx[1][1] - sxx[0][1] * sxx[1][0];
    if !det.is_finite() || det.abs() <= 1e-18 {
        return None;
    }
    let inv = [
        [sxx[1][1] / det, -sxx[0][1] / det],
        [-sxx[1][0] / det, sxx[0][0] / det],
    ];
    // M = Sxb^T Sxx^{-1}
    let mut m = [[0.0; 2]; 2];
    for row in 0..2 {
        for column in 0..2 {
            m[row][column] = sxb[0][row] * inv[0][column] + sxb[1][row] * inv[1][column];
        }
    }
    let t = [
        cb[0] - (m[0][0] * ca[0] + m[0][1] * ca[1]),
        cb[1] - (m[1][0] * ca[0] + m[1][1] * ca[1]),
    ];
    let map = Affine2 { m, t };
    let residual = a
        .iter()
        .zip(b)
        .map(|(p, q)| {
            let mapped = map.apply(*p);
            ((mapped[0] - q[0]).powi(2) + (mapped[1] - q[1]).powi(2)).sqrt()
        })
        .fold(0.0_f64, f64::max);
    Some((map, residual))
}

/// Least-squares similarity map (uniform scale, rotation, translation) from
/// `a` to `b`, and its largest residual.
fn similarity_fit(a: &[Vec2], b: &[Vec2]) -> Option<(Affine2, f64)> {
    if a.len() != b.len() || a.len() < 3 {
        return None;
    }
    let n = a.len() as f64;
    let mut ca = [0.0; 2];
    let mut cb = [0.0; 2];
    for (p, q) in a.iter().zip(b) {
        ca[0] += p[0];
        ca[1] += p[1];
        cb[0] += q[0];
        cb[1] += q[1];
    }
    ca[0] /= n;
    ca[1] /= n;
    cb[0] /= n;
    cb[1] /= n;
    let mut hxx = 0.0;
    let mut hxy = 0.0;
    let mut hyx = 0.0;
    let mut hyy = 0.0;
    let mut energy = 0.0;
    for (p, q) in a.iter().zip(b) {
        let x = [p[0] - ca[0], p[1] - ca[1]];
        let y = [q[0] - cb[0], q[1] - cb[1]];
        hxx += x[0] * y[0];
        hxy += x[0] * y[1];
        hyx += x[1] * y[0];
        hyy += x[1] * y[1];
        energy += x[0] * x[0] + x[1] * x[1];
    }
    if !energy.is_finite() || energy <= 1e-18 {
        return None;
    }
    let den = ((hxx + hyy).powi(2) + (hxy - hyx).powi(2)).sqrt();
    if !den.is_finite() || den <= 1e-18 {
        return None;
    }
    let cosine = (hxx + hyy) / den;
    let sine = (hxy - hyx) / den;
    let factor = den / energy;
    let m = [
        [factor * cosine, -factor * sine],
        [factor * sine, factor * cosine],
    ];
    let t = [
        cb[0] - (m[0][0] * ca[0] + m[0][1] * ca[1]),
        cb[1] - (m[1][0] * ca[0] + m[1][1] * ca[1]),
    ];
    let map = Affine2 { m, t };
    let residual = a
        .iter()
        .zip(b)
        .map(|(p, q)| {
            let mapped = map.apply(*p);
            ((mapped[0] - q[0]).powi(2) + (mapped[1] - q[1]).powi(2)).sqrt()
        })
        .fold(0.0_f64, f64::max);
    Some((map, residual))
}

/// Estimate the base-to-top affine map and align the seam.
///
/// The two rings may start anywhere and be sampled at different points along
/// the same shape. Equal arc-length fractions correspond under a similarity,
/// so a cyclic shift search finds the seam; the fitted base curve then
/// refines the map against the top rim's actual points.
#[allow(clippy::too_many_arguments)]
fn fit_affine(
    base: &[Vec2],
    top: &[Vec2],
    curve: &BSplineCurve,
    tol: Tolerances,
    linear: f64,
    origin: &Vec3,
    ex: Vec3,
    ey: Vec3,
) -> Option<Affine2> {
    let base_samples = resample_closed(base, ALIGN_SAMPLES, 0.0)?;
    let top_samples = resample_closed(top, ALIGN_SAMPLES, 0.0)?;

    // The seam of the two independent loops is arbitrary. Try every cyclic
    // shift and keep the one whose affine map is tightest.
    let mut best: Option<(f64, usize, Affine2)> = None;
    for shift in 0..ALIGN_SAMPLES {
        let mut moved = Vec::with_capacity(ALIGN_SAMPLES);
        for index in 0..ALIGN_SAMPLES {
            moved.push(top_samples[(index + shift) % ALIGN_SAMPLES]);
        }
        let Some((map, residual)) = affine_fit(&base_samples, &moved) else {
            continue;
        };
        // A profile turned by half a turn between the sections is a twist,
        // not the taper this path builds. A centrally symmetric outline can
        // fit the wrong seam almost as well; the positive trace picks the
        // un-twisted seam.
        if map.trace() <= 0.0 {
            continue;
        }
        if best.as_ref().is_none_or(|(held, _, _)| residual < *held) {
            best = Some((residual, shift, map));
        }
    }
    let (_, best_shift, _) = best?;

    // The shift is a whole sample; refine it to a fraction of one. Equal
    // arc-length fractions correspond under a similarity and, for a general
    // affine taper, are within the polyline's own sag.
    let mut best_offset = (f64::INFINITY, None);
    for step in -16..=16 {
        let offset = (best_shift as f64 + step as f64 / 32.0) / ALIGN_SAMPLES as f64;
        let Some(shaped) = resample_closed(top, ALIGN_SAMPLES, offset) else {
            continue;
        };
        let Some((candidate, residual)) = affine_fit(&base_samples, &shaped) else {
            continue;
        };
        if candidate.trace() <= 0.0 {
            continue;
        }
        if residual < best_offset.0 {
            best_offset = (residual, Some(candidate));
        }
    }
    let mut map = best_offset.1?;

    // Refine against the actual top rim points and the fitted base curve,
    // not against resampled chords. The inverse map proposes where on the
    // base profile each top point belongs; the base curve supplies the
    // nearest exact point there.
    let curve3d: Curve = curve.clone().into();
    let match_points = |map: &Affine2| -> Option<(Vec<Vec2>, Vec<Vec2>)> {
        let inverse = map.inverse()?;
        let mut matched_base = Vec::with_capacity(top.len());
        let mut matched_top = Vec::with_capacity(top.len());
        for &top_point in top {
            let q = inverse.apply(top_point);
            let world = add(*origin, add(scale(ex, q[0]), scale(ey, q[1])));
            let projection =
                ogeom::algo::project_on_curve(&curve3d, Point::from_array(world), 128, tol).ok()?;
            let offset = sub(point(projection.point), *origin);
            matched_base.push([dot(offset, ex), dot(offset, ey)]);
            matched_top.push(top_point);
        }
        Some((matched_base, matched_top))
    };

    let (mut matched_base, mut matched_top) = match match_points(&map) {
        Some(pair) => pair,
        None => {
            return None;
        }
    };
    for _ in 0..3 {
        let Some((candidate, _)) = affine_fit(&matched_base, &matched_top) else {
            return None;
        };
        if candidate.trace() <= 0.0 {
            return None;
        }
        map = candidate;
        let Some((next_base, next_top)) = match_points(&map) else {
            return None;
        };
        matched_base = next_base;
        matched_top = next_top;
    }
    // One final solve against the last correspondence. A taper is usually a
    // similarity (a scale, maybe turned, and a shift); when a similarity
    // explains the rim as well as the general affine map, prefer it. The
    // fewer degrees of freedom average out the rim's chord sampling instead
    // of fitting it.
    let (affine_map, affine_residual) = affine_fit(&matched_base, &matched_top)?;
    if let Some((similarity_map, similarity_residual)) = similarity_fit(&matched_base, &matched_top)
    {
        map = if similarity_map.trace() > 0.0 && similarity_residual <= affine_residual * 1.05 {
            similarity_map
        } else {
            affine_map
        };
    } else {
        map = affine_map;
    }

    // The final map must carry the base profile onto the top rim to within
    // the mesh's own scale. This is the mismatched-profile guard.
    let profile_tolerance = (linear * 16.0).max(1e-9);
    let mut worst = 0.0_f64;
    for (base_point, top_point) in matched_base.iter().zip(&matched_top) {
        let mapped = map.apply(*base_point);
        worst = worst
            .max(((mapped[0] - top_point[0]).powi(2) + (mapped[1] - top_point[1]).powi(2)).sqrt());
    }
    if !worst.is_finite() || worst > profile_tolerance {
        return None;
    }
    Some(map)
}

/// The fitted curve is pinned to the base plane: projecting an affine image
/// of a planar B-spline's control points does not change its in-plane shape.
fn project_curve(
    curve: BSplineCurve,
    axis: Vec3,
    offset: f64,
    tol: Tolerances,
) -> Option<BSplineCurve> {
    let control: Vec<Point> = curve
        .control_points()
        .iter()
        .map(|weighted| {
            let p = point(weighted.point());
            sub(p, scale(axis, dot(p, axis) - offset))
        })
        .map(Point::from_array)
        .collect();
    BSplineCurve::new(curve.knots().clone(), control, tol).ok()
}

/// The integral over `s` in `[0, 1]` of the cross-section area share,
/// `det((1 - s) I + s M)`. The translation does not change an area.
fn determinant_integral(map: &Affine2) -> Option<f64> {
    // det((1-s)I + sM) = (1-s)^2 + (1-s)s tr(M) + s^2 det(M).
    let integral = (2.0 + map.trace() + 2.0 * map.determinant()) / 6.0;
    if !integral.is_finite() || integral <= 0.0 {
        return None;
    }
    // The cross-section must stay positively oriented all the way.
    for step in 0..=16 {
        let s = step as f64 / 16.0;
        let det = map.blend(s).determinant();
        if det <= 0.0 {
            return None;
        }
    }
    Some(integral)
}

/// Cut a closed profile curve into `PROFILE_SEGMENTS` trimmed edges and make
/// one closed wire. The loft then makes one wall face per segment, which
/// OpenCASCADE integrates correctly, instead of one periodic wall face.
fn profile_wire(
    model: &mut ogeom::topo::Model,
    curve: &BSplineCurve,
    tol: Tolerances,
) -> Option<ogeom::topo::Shape> {
    let (low, high) = curve.domain();
    let mut edges = Vec::with_capacity(PROFILE_SEGMENTS);
    for index in 0..PROFILE_SEGMENTS {
        let start = low + (high - low) * index as f64 / PROFILE_SEGMENTS as f64;
        let end = low + (high - low) * (index + 1) as f64 / PROFILE_SEGMENTS as f64;
        let edge = make_edge(model, Curve::from(curve.clone()), (start, end), tol)
            .ok()?
            .shape;
        edges.push(edge);
    }
    make_wire_welded(model, &edges, tol.confusion(), tol)
        .ok()
        .map(|built| built.shape)
}

/// Cut `tool` out of `target` with the first boolean that returns one closed
/// solid. A general cut is tried first; the seated and fuzzy forms exist for
/// arrangement edges the general one finds hard, and each is kept only when
/// its result is still one closed solid.
fn cut_one_solid(
    model: &mut ogeom::topo::Model,
    target: &ogeom::topo::Shape,
    tool: &ogeom::topo::Shape,
    fuzz: f64,
    tol: Tolerances,
) -> Option<ogeom::topo::Shape> {
    if let Ok(built) = ogeom::boolean::cut(model, target, tool, tol)
        && one_closed_solid(model, &built.shape)
    {
        return Some(built.shape);
    }
    if let Ok(built) = ogeom::boolean::cut_seated(model, target, tool, tol)
        && one_closed_solid(model, &built.shape)
    {
        return Some(built.shape);
    }
    if let Ok(built) = ogeom::boolean::cut_fuzzy(model, target, tool, fuzz, tol)
        && one_closed_solid(model, &built.shape)
    {
        return Some(built.shape);
    }
    None
}

/// Whether the shape holds exactly one solid, made of one closed shell.
fn one_closed_solid(model: &ogeom::topo::Model, shape: &ogeom::topo::Shape) -> bool {
    let Ok(solids) = explore_unique(model, shape, ShapeType::Solid) else {
        return false;
    };
    if solids.len() != 1 {
        return false;
    }
    let Ok(shells) = explore_unique(model, &solids[0], ShapeType::Shell) else {
        return false;
    };
    shells.len() == 1 && ogeom::algo::is_shell_closed(model, &shells[0]).unwrap_or(false)
}

/// Build the exact ruled loft and check it against the mesh.
fn build_and_verify(
    mesh: &Triangulation,
    tol: Tolerances,
    fit: &Fit,
    linear: f64,
    diagonal: f64,
) -> Option<(ShapeKind, Document, MeshSolid)> {
    let height = fit.high_offset - fit.low_offset;
    let mut document = Document::new();
    let base_curve = fit.curve.clone();
    let base_wire = profile_wire(document.model_mut(), &base_curve, tol)?;

    // The top is the same control net carried by the affine map and lifted
    // to the high plane.
    let top_control: Vec<Point> = base_curve
        .control_points()
        .iter()
        .map(|weighted| {
            let p = point(weighted.point());
            let offset = sub(p, fit.origin);
            let u = dot(offset, fit.ex);
            let v = dot(offset, fit.ey);
            let mapped = fit.map.apply([u, v]);
            Point::from_array(add(
                fit.origin,
                add(
                    scale(fit.ex, mapped[0]),
                    add(scale(fit.ey, mapped[1]), scale(fit.axis, height)),
                ),
            ))
        })
        .collect();
    let top_curve = BSplineCurve::new(base_curve.knots().clone(), top_control, tol).ok()?;
    let top_wire = profile_wire(document.model_mut(), &top_curve, tol)?;

    let outer =
        make_loft_solid(document.model_mut(), &[base_wire, top_wire], &[], true, tol).ok()?;

    // A central bore is cut through the outer loft, from beyond one cap to
    // beyond the other, so the cutter's own caps never enter the result.
    let built_shape = match &fit.bore {
        Some(bore) => {
            // `fit.origin` is the low profile's first point, already on the
            // low cap plane; the bore centre is in that same chart.
            let centre = add(
                fit.origin,
                add(scale(fit.ex, bore.centre[0]), scale(fit.ey, bore.centre[1])),
            );
            let margin = height * BORE_OVERSHOOT;
            let start = sub(centre, scale(fit.axis, margin));
            let frame = Frame::new(
                Point::from_array(start),
                Direction::new(Vector::from_array(fit.axis), tol).ok()?,
                Direction::new(Vector::from_array(fit.ex), tol).ok()?,
                tol,
            )
            .ok()?;
            let cutter = make_cylinder(
                document.model_mut(),
                frame,
                bore.radius,
                height + 2.0 * margin,
                tol,
            )
            .ok()?;
            cut_one_solid(
                document.model_mut(),
                &outer.shape,
                &cutter.shape,
                (linear * SLACK).max(tol.confusion()),
                tol,
            )?
        }
        None => outer.shape,
    };

    // The walls must close and the solid must stand on its own.
    let shells = explore_unique(document.model(), &built_shape, ShapeType::Shell).ok()?;
    if shells.len() != 1 || !ogeom::algo::is_shell_closed(document.model(), &shells[0]).ok()? {
        return None;
    }
    if fit.bore.is_some() {
        let solids = explore_unique(document.model(), &built_shape, ShapeType::Solid).ok()?;
        if solids.len() != 1 {
            return None;
        }
    }

    let faces = explore_unique(document.model(), &built_shape, ShapeType::Face).ok()?;
    if faces.len() < 3 || faces.len() > MOST_FACES {
        return None;
    }
    let mut curved = 0usize;
    let mut planar_area = 0.0;
    for face in &faces {
        let data = document.model().node(face)?.data().as_face()?;
        match document.model().geometry().surface(data.surface) {
            Some(SurfaceGeometry::Plane(_)) => {
                let properties =
                    surface_properties(document.model(), face, Deflection::default(), tol).ok()?;
                planar_area += properties.mass;
            }
            Some(_) => curved += 1,
            None => return None,
        }
    }
    if curved == 0 {
        return None;
    }

    let properties =
        volume_properties(document.model(), &built_shape, Deflection::default(), tol).ok()?;
    if !properties.mass.is_finite() || properties.mass <= 0.0 {
        return None;
    }
    // The exact volume of the fitted outer profile swept between the two
    // planes, less the bore cylinder. Both are exact, so this is tight.
    let base_profile_area = curve_area(&base_curve, fit.origin, fit.ex, fit.ey)?;
    let integral = determinant_integral(&fit.map)?;
    let bore_cap_area = fit
        .bore
        .as_ref()
        .map_or(0.0, |bore| std::f64::consts::PI * bore.radius * bore.radius);
    let expected = height * base_profile_area * integral - height * bore_cap_area;
    let bore_wall_area = fit
        .bore
        .as_ref()
        .map_or(0.0, |bore| std::f64::consts::TAU * bore.radius * height);
    let surface_area = 2.0 * (base_profile_area - bore_cap_area)
        + loop_perimeter_3d(&fit.base_loop) * height
        + bore_wall_area;
    let volume_tolerance = expected * 1e-4 + linear * surface_area * SLACK;
    if (properties.mass - expected).abs() > volume_tolerance {
        return None;
    }
    // The mesh's own volume has to agree with the same swept area, to the
    // accuracy a chorded cap can offer. Its bore is a prism of the inner rim
    // polygons, not the fitted circle.
    let mesh_expected = match &fit.bore {
        Some(bore) => height * (fit.base_area + bore.low_area) * integral - height * bore.area(),
        None => height * fit.base_area * integral,
    };
    let mesh_volume = mesh.volume();
    let mesh_tolerance = mesh_expected * 0.02 + linear * surface_area * SLACK;
    if (mesh_volume - mesh_expected).abs() > mesh_tolerance {
        return None;
    }
    // Both caps must be the planar faces the mesh says they are.
    let planar_expected = fit.base_area + fit.top_area;
    if (planar_area - planar_expected).abs()
        > planar_expected * 0.02 + linear * surface_area * SLACK
    {
        return None;
    }

    if !vertices_match(mesh, fit, linear, diagonal, tol) {
        return None;
    }

    let (document, solid) = wrap(
        document,
        built_shape,
        mesh.triangles.len(),
        faces.len(),
        curved,
    );
    Some(("loft", document, solid))
}

/// The area of the fitted base curve in its plane, by Green's theorem over a
/// dense sampling.
fn curve_area(curve: &BSplineCurve, origin: Vec3, ex: Vec3, ey: Vec3) -> Option<f64> {
    curve_area_with(curve, origin, ex, ey, 1024)
}

fn curve_area_with(
    curve: &BSplineCurve,
    origin: Vec3,
    ex: Vec3,
    ey: Vec3,
    samples: usize,
) -> Option<f64> {
    let (a, b) = curve.domain();
    if !(b > a) {
        return None;
    }
    let mut points = Vec::with_capacity(samples);
    for index in 0..samples {
        let u = a + (b - a) * index as f64 / samples as f64;
        let p = curve.point_at(u, Tolerances::millimetres()).ok()?;
        let offset = sub(point(p), origin);
        points.push([dot(offset, ex), dot(offset, ey)]);
    }
    Some(signed_area(&points).abs())
}

fn loop_perimeter_3d(points: &[Vec3]) -> f64 {
    let mut sum = 0.0;
    for index in 0..points.len() {
        sum += norm(sub(points[(index + 1) % points.len()], points[index]));
    }
    sum
}

/// Every used mesh vertex must lie on a cap, the ruled wall, or the bore.
fn vertices_match(
    mesh: &Triangulation,
    fit: &Fit,
    linear: f64,
    diagonal: f64,
    tol: Tolerances,
) -> bool {
    let cap_tolerance = (linear * 8.0).max(diagonal * 5e-5);
    let wall_tolerance = (linear * 16.0).max(diagonal * 1e-4);
    let height = fit.high_offset - fit.low_offset;
    let base_2d = planar_points(&fit.base_loop, fit.origin, fit.ex, fit.ey);
    let top_2d = planar_points(&fit.top_loop, fit.origin, fit.ex, fit.ey);
    let curve3d: Curve = fit.curve.clone().into();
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
        let along = dot(p, fit.axis);
        let offset = sub(p, fit.origin);
        let q = [dot(offset, fit.ex), dot(offset, fit.ey)];
        if (along - fit.low_offset).abs() <= cap_tolerance {
            if !inside_or_on(q, &base_2d, cap_tolerance) {
                return false;
            }
            if let Some(bore) = &fit.bore {
                let radial =
                    ((q[0] - bore.centre[0]).powi(2) + (q[1] - bore.centre[1]).powi(2)).sqrt();
                if radial < bore.radius - cap_tolerance {
                    return false;
                }
            }
            continue;
        }
        if (along - fit.high_offset).abs() <= cap_tolerance {
            if !inside_or_on(q, &top_2d, cap_tolerance) {
                return false;
            }
            if let Some(bore) = &fit.bore {
                let radial =
                    ((q[0] - bore.centre[0]).powi(2) + (q[1] - bore.centre[1]).powi(2)).sqrt();
                if radial < bore.radius - cap_tolerance {
                    return false;
                }
            }
            continue;
        }
        if let Some(bore) = &fit.bore {
            let radial = ((q[0] - bore.centre[0]).powi(2) + (q[1] - bore.centre[1]).powi(2)).sqrt();
            if (radial - bore.radius).abs() <= wall_tolerance {
                continue;
            }
        }
        let s = (along - fit.low_offset) / height;
        if !(0.0..=1.0).contains(&s) {
            return false;
        }
        let cross = fit.map.blend(s);
        let Some(inverse) = cross.inverse() else {
            return false;
        };
        let q = inverse.apply(q);
        let q3 = Point::from_array(add(
            fit.origin,
            add(scale(fit.ex, q[0]), scale(fit.ey, q[1])),
        ));
        let Ok(projection) = ogeom::algo::project_on_curve(&curve3d, q3, 64, tol) else {
            return false;
        };
        let deviation = projection.distance * cross.max_singular();
        if !deviation.is_finite() || deviation > wall_tolerance {
            return false;
        }
    }
    true
}

fn inside_or_on(point: Vec2, polygon: &[Vec2], tolerance: f64) -> bool {
    if (0..polygon.len()).any(|index| {
        distance_to_segment(point, polygon[index], polygon[(index + 1) % polygon.len()])
            <= tolerance
    }) {
        return true;
    }
    inside(point, polygon)
}

fn distance_to_segment(point: Vec2, a: Vec2, b: Vec2) -> f64 {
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

fn inside(point: Vec2, polygon: &[Vec2]) -> bool {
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

/// Whether every triangle is reachable from the first through shared
/// vertices. A second shell is a second body, not one lofts.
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

fn fill_ratio(mesh: &Triangulation) -> Option<f64> {
    let (low, high) = bounds(mesh)?;
    let volume = (high[0] - low[0]) * (high[1] - low[1]) * (high[2] - low[2]);
    (volume.is_finite() && volume > 0.0).then(|| mesh.volume().abs() / volume)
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

fn dot2(a: Vec2, b: Vec2) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn norm2(a: Vec2) -> f64 {
    a[0] * a[0] + a[1] * a[1]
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
        make_box, make_cone, make_cylinder, make_face, make_polygon, make_prism, make_sphere,
        make_torus, volume_properties,
    };
    use ogeom::geom::{PlaneSurface, SurfaceGeometry};
    use ogeom::math::{Direction, Frame, Plane, Point, Vector};
    use ogeom::mesh::{Deflection, triangulate};
    use ogeom::topo::{Model, Shape};

    use super::*;

    fn tolerance() -> Tolerances {
        Tolerances::millimetres()
    }

    fn triangulated(build: impl FnOnce(&mut Model) -> Shape) -> Triangulation {
        let mut document = Document::new();
        let shape = build(document.model_mut());
        triangulate(document.model(), &shape, Deflection::default(), tolerance())
            .expect("the primitive triangulates")
    }

    fn spline_edge(model: &mut Model, controls: &[[f64; 3]]) -> Shape {
        let points: Vec<Point> = controls
            .iter()
            .map(|p| Point::new(p[0], p[1], p[2]))
            .collect();
        let curve = BSplineCurve::periodic(&points, 3, tolerance()).expect("periodic profile");
        let domain = curve.domain();
        make_edge(model, Curve::from(curve), domain, tolerance())
            .expect("closed profile edge")
            .shape
    }

    fn base_controls() -> Vec<[f64; 3]> {
        (0..8)
            .map(|index| {
                let angle = std::f64::consts::TAU * index as f64 / 8.0;
                [
                    15.0 * angle.cos() + 3.0 * (3.0 * angle).cos(),
                    10.0 * angle.sin(),
                    0.0,
                ]
            })
            .collect()
    }

    fn tapered(top_scale: f64, height: f64) -> (Vec<[f64; 3]>, Vec<[f64; 3]>) {
        let base = base_controls();
        let apex = [2.0, 1.0];
        let top = base
            .iter()
            .map(|p| {
                [
                    apex[0] + top_scale * (p[0] - apex[0]),
                    apex[1] + top_scale * (p[1] - apex[1]),
                    height,
                ]
            })
            .collect();
        (base, top)
    }

    fn loft_mesh(base: &[[f64; 3]], top: &[[f64; 3]]) -> (Triangulation, f64) {
        let mut document = Document::new();
        let base_edge = spline_edge(document.model_mut(), base);
        let top_edge = spline_edge(document.model_mut(), top);
        let built = make_loft_solid(
            document.model_mut(),
            &[base_edge, top_edge],
            &[],
            true,
            tolerance(),
        )
        .expect("the loft builds");
        let exact = volume_properties(
            document.model(),
            &built.shape,
            Deflection::default(),
            tolerance(),
        )
        .expect("the exact loft measures");
        // A CAD-export mesh: fine enough that the profile's samples turn by
        // a few degrees each, as the real fixtures do.
        let deflection = Deflection {
            chord: 0.02,
            angular: 0.2,
            ..Deflection::default()
        };
        let mesh = triangulate(document.model(), &built.shape, deflection, tolerance())
            .expect("the loft triangulates");
        (mesh, exact.mass)
    }

    /// The same tapered loft, cut through by `cutter` before it is meshed.
    fn loft_mesh_with_cutter(
        base: &[[f64; 3]],
        top: &[[f64; 3]],
        cutter: impl FnOnce(&mut Model) -> Shape,
    ) -> (Triangulation, f64) {
        let mut document = Document::new();
        let base_edge = spline_edge(document.model_mut(), base);
        let top_edge = spline_edge(document.model_mut(), top);
        let built = make_loft_solid(
            document.model_mut(),
            &[base_edge, top_edge],
            &[],
            true,
            tolerance(),
        )
        .expect("the loft builds");
        let tool = cutter(document.model_mut());
        let cut = ogeom::boolean::cut(document.model_mut(), &built.shape, &tool, tolerance())
            .expect("the tool cuts the loft");
        let exact = volume_properties(
            document.model(),
            &cut.shape,
            Deflection::default(),
            tolerance(),
        )
        .expect("the cut loft measures");
        let deflection = Deflection {
            chord: 0.02,
            angular: 0.2,
            ..Deflection::default()
        };
        let mesh = triangulate(document.model(), &cut.shape, deflection, tolerance())
            .expect("the cut loft triangulates");
        (mesh, exact.mass)
    }

    fn vertical_frame(z: f64) -> Frame {
        Frame::new(
            Point::new(0.0, 0.0, z),
            Direction::Z,
            Direction::X,
            tolerance(),
        )
        .expect("frame")
    }

    fn assert_bored(mesh: &Triangulation, exact: f64) {
        let (kind, document, solid) =
            detect(mesh, tolerance()).expect("the bored loft is recognised");
        assert_eq!(kind, "loft");
        assert!(solid.closed);
        assert_eq!(solid.report.triangles, mesh.triangles.len());
        assert!(
            solid.report.faces >= PROFILE_SEGMENTS + 3 && solid.report.faces <= MOST_FACES,
            "faces {}",
            solid.report.faces
        );
        assert_eq!(solid.report.curved_faces, PROFILE_SEGMENTS + 1);

        let faces = explore_unique(document.model(), &solid.shape, ShapeType::Face)
            .expect("the built solid has faces");
        let cylinders = faces
            .iter()
            .filter(|face| {
                document
                    .model()
                    .node(face)
                    .and_then(|node| node.data().as_face())
                    .and_then(|data| document.model().geometry().surface(data.surface))
                    .is_some_and(|surface| matches!(surface, SurfaceGeometry::Cylinder(_)))
            })
            .count();
        assert_eq!(cylinders, 1, "one bore wall");

        let properties = volume_properties(
            document.model(),
            &solid.shape,
            Deflection::default(),
            tolerance(),
        )
        .expect("the built solid measures");
        assert!(
            (properties.mass - exact).abs() <= exact * 2e-3,
            "volume {} should be about {exact}",
            properties.mass
        );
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

    fn axis_frame() -> ([f64; 3], [f64; 3], [f64; 3], [f64; 3]) {
        let origin = [7.0, -4.0, 3.0];
        let normal = unit([1.0, 2.0, 3.0]).expect("axis");
        let along_x = unit(cross(normal, [0.0, 0.0, 1.0])).expect("x");
        let along_y = cross(normal, along_x);
        (origin, along_x, along_y, normal)
    }

    fn in_frame(
        frame: &([f64; 3], [f64; 3], [f64; 3], [f64; 3]),
        local: &[[f64; 3]],
    ) -> Vec<[f64; 3]> {
        local
            .iter()
            .map(|p| {
                add(
                    frame.0,
                    add(
                        scale(frame.1, p[0]),
                        add(scale(frame.2, p[1]), scale(frame.3, p[2])),
                    ),
                )
            })
            .collect()
    }

    fn assert_tapered(mesh: &Triangulation, exact: f64) {
        let (kind, document, solid) =
            detect(mesh, tolerance()).expect("the tapered loft is recognised");
        assert_eq!(kind, "loft");
        assert!(solid.closed);
        assert_eq!(solid.report.faces, PROFILE_SEGMENTS + 2);
        assert_eq!(solid.report.curved_faces, PROFILE_SEGMENTS);
        assert_eq!(solid.report.triangles, mesh.triangles.len());

        let properties = volume_properties(
            document.model(),
            &solid.shape,
            Deflection::default(),
            tolerance(),
        )
        .expect("the built solid measures");
        assert!(
            (properties.mass - exact).abs() <= exact * 1e-3,
            "volume {} should be about {exact}",
            properties.mass
        );
    }

    #[test]
    fn detects_an_axis_aligned_tapered_loft() {
        let (base, top) = tapered(0.7, 12.0);
        let (mesh, exact) = loft_mesh(&base, &top);
        assert_eq!(mesh.volume().signum(), 1.0);
        assert_tapered(&mesh, exact);
    }

    #[test]
    fn detects_a_rotated_translated_quantized_tapered_loft() {
        let frame = axis_frame();
        let (base, top) = tapered(0.65, 12.0);
        let base = in_frame(&frame, &base);
        let top = in_frame(&frame, &top);
        let (mut mesh, exact) = loft_mesh(&base, &top);
        quantize(&mut mesh);
        assert_tapered(&mesh, exact);
    }

    #[test]
    fn rejects_a_box_cylinder_cone_sphere_and_torus() {
        let box_mesh = triangulated(|model| {
            make_box(model, Frame::WORLD, (40.0, 30.0, 20.0), tolerance())
                .expect("box")
                .shape
        });
        let cylinder = triangulated(|model| {
            make_cylinder(model, Frame::WORLD, 10.0, 20.0, tolerance())
                .expect("cylinder")
                .shape
        });
        let cone = triangulated(|model| {
            make_cone(model, Frame::WORLD, 10.0, 0.0, 20.0, tolerance())
                .expect("cone")
                .shape
        });
        let sphere = triangulated(|model| {
            make_sphere(
                model,
                Frame::about(Point::ORIGIN, Direction::Z),
                10.0,
                tolerance(),
            )
            .expect("sphere")
            .shape
        });
        let torus = triangulated(|model| {
            make_torus(model, Frame::WORLD, 12.0, 4.0, tolerance())
                .expect("torus")
                .shape
        });
        for (name, mesh) in [
            ("box", box_mesh),
            ("cylinder", cylinder),
            ("cone", cone),
            ("sphere", sphere),
            ("torus", torus),
        ] {
            assert!(mesh.is_closed(), "the {name} mesh is closed");
            assert!(
                detect(&mesh, tolerance()).is_none(),
                "{name} is not a spline loft"
            );
        }
    }

    #[test]
    fn rejects_a_smooth_extrusion() {
        let base = base_controls();
        let top: Vec<[f64; 3]> = base.iter().map(|p| [p[0], p[1], 10.0]).collect();
        let (mesh, _) = loft_mesh(&base, &top);
        assert!(mesh.is_closed());
        assert!(detect(&mesh, tolerance()).is_none());
    }

    #[test]
    fn rejects_a_rectangular_tapered_loft() {
        let base_rect = [
            [-20.0, -15.0, 0.0],
            [20.0, -15.0, 0.0],
            [20.0, 15.0, 0.0],
            [-20.0, 15.0, 0.0],
        ];
        let top_rect = [
            [-14.0, -10.5, 20.0],
            [14.0, -10.5, 20.0],
            [14.0, 10.5, 20.0],
            [-14.0, 10.5, 20.0],
        ];
        let mesh = triangulated(|model| {
            let wire = |model: &mut Model, points: &[[f64; 3]]| -> Shape {
                let points: Vec<Point> = points
                    .iter()
                    .map(|p| Point::new(p[0], p[1], p[2]))
                    .collect();
                make_polygon(model, &points, true, tolerance())
                    .expect("rectangle wire")
                    .shape
            };
            let base = wire(model, &base_rect);
            let top = wire(model, &top_rect);
            make_loft_solid(model, &[base, top], &[], true, tolerance())
                .expect("rectangular loft")
                .shape
        });
        assert!(mesh.is_closed());
        assert!(detect(&mesh, tolerance()).is_none());
    }

    #[test]
    fn rejects_a_loft_whose_profiles_do_not_match() {
        let base = base_controls();
        let mut top: Vec<[f64; 3]> = base
            .iter()
            .map(|p| [0.7 * p[0] + 0.6, 0.7 * p[1] + 0.3, 12.0])
            .collect();
        // One lobe is pushed out; the top is no longer an affine copy.
        top[0][0] += 4.0;
        let (mesh, _) = loft_mesh(&base, &top);
        assert!(mesh.is_closed());
        assert!(detect(&mesh, tolerance()).is_none());
    }

    #[test]
    fn rejects_an_inward_wound_loft() {
        let (base, top) = tapered(0.7, 12.0);
        let (mut mesh, _) = loft_mesh(&base, &top);
        for triangle in &mut mesh.triangles {
            triangle.swap(1, 2);
        }
        assert!(mesh.is_closed());
        assert!(mesh.volume() < 0.0);
        assert!(detect(&mesh, tolerance()).is_none());
    }

    #[test]
    fn rejects_a_perturbed_wall() {
        let (base, top) = tapered(0.7, 12.0);
        let (mut mesh, _) = loft_mesh(&base, &top);
        let vertex = mesh
            .positions
            .iter()
            .position(|p| p.z > 0.5 && p.z < 11.5)
            .expect("a wall vertex");
        let radial = [mesh.positions[vertex].x, mesh.positions[vertex].y, 0.0];
        let radial = unit(radial).expect("radial direction");
        mesh.positions[vertex] = mesh.positions[vertex] + Vector::from_array(scale(radial, 0.3));
        assert!(mesh.is_closed());
        assert!(detect(&mesh, tolerance()).is_none());
    }

    #[test]
    fn rejects_a_loft_with_a_through_hole() {
        let mesh = triangulated(|model| {
            let outer = [(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)];
            let inner = [(7.0, 7.0), (13.0, 7.0), (13.0, 13.0), (7.0, 13.0)];
            let wire = |model: &mut Model, profile: &[(f64, f64)]| -> Shape {
                let points: Vec<Point> = profile
                    .iter()
                    .map(|&(u, v)| Point::new(u, v, 0.0))
                    .collect();
                make_polygon(model, &points, true, tolerance())
                    .expect("ring wire")
                    .shape
            };
            let outer = wire(model, &outer);
            let inner = wire(model, &inner);
            let surface: SurfaceGeometry =
                PlaneSurface::new(Plane::through(Point::ORIGIN, Direction::Z)).into();
            let face = make_face(model, surface, &[outer, inner], tolerance())
                .expect("annular face")
                .shape;
            make_prism(model, &face, Direction::Z.vector() * 10.0, tolerance())
                .expect("tube")
                .shape
        });
        assert!(mesh.is_closed());
        assert!(detect(&mesh, tolerance()).is_none());
    }

    #[test]
    fn detects_a_tapered_loft_with_a_central_bore() {
        let (base, top) = tapered(0.7, 12.0);
        let (mesh, exact) = loft_mesh_with_cutter(&base, &top, |model| {
            make_cylinder(model, vertical_frame(-2.0), 3.0, 16.0, tolerance())
                .expect("bore cutter")
                .shape
        });
        assert!(mesh.is_closed());
        assert_bored(&mesh, exact);
    }

    #[test]
    fn rejects_a_tapered_loft_with_a_square_hole() {
        let (base, top) = tapered(0.7, 12.0);
        let (mesh, _) = loft_mesh_with_cutter(&base, &top, |model| {
            make_box(model, vertical_frame(-2.0), (8.0, 8.0, 16.0), tolerance())
                .expect("square cutter")
                .shape
        });
        assert!(mesh.is_closed());
        assert!(detect(&mesh, tolerance()).is_none());
    }

    #[test]
    fn rejects_a_tapered_loft_with_a_conical_hole() {
        let (base, top) = tapered(0.7, 12.0);
        let (mesh, _) = loft_mesh_with_cutter(&base, &top, |model| {
            make_cone(model, vertical_frame(-2.0), 4.0, 2.0, 16.0, tolerance())
                .expect("cone cutter")
                .shape
        });
        assert!(mesh.is_closed());
        assert!(detect(&mesh, tolerance()).is_none());
    }

    #[test]
    fn a_loft_without_a_bore_keeps_the_plain_ruled_solid() {
        let (base, top) = tapered(0.7, 12.0);
        let (mesh, exact) = loft_mesh(&base, &top);
        assert_tapered(&mesh, exact);
    }
}
