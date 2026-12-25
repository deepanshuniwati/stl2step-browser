//! How closely a converted shape follows the mesh it came from.
//!
//! This is the Rust/WASM counterpart of the native engine's
//! [`fidelity.judge`]: the shape is compared with the mesh both ways, the
//! direction of each surface is checked, the mesh's own coarseness and noise
//! set the tolerance, and a verdict says whether the result is good and how
//! certain that answer is. A result near a limit is measured again on a
//! finer shape tessellation with more points.
//!
//! The shape is tessellated with `ogeom`'s per-face mesher. Distances are
//! exact point-to-triangle distances from `ogeom`'s BVH, not an approximate
//! nearest-sample search, so a long thin triangle cannot hide a nearby part
//! of the surface.

use std::collections::HashMap;

use ogeom::algo::PointDistance;
use ogeom::core::Tolerances;
use ogeom::doc::Document;
use ogeom::geom::{Surface as SurfaceTrait, SurfaceGeometry};
use ogeom::math::Point;
use ogeom::mesh::{Bvh, Deflection, FaceMesh, Hit, triangulate_with_faces};
use ogeom::topo::{Orientation, Shape, Triangulation};
use serde::Serialize;

/// A surface point faces the wrong way when its direction differs from the
/// mesh's by more than this. Faceted meshes of round shapes differ by a few
/// degrees; a dent or a wrinkle is much more.
const WRONG_WAY_DEG: f64 = 30.0;

/// The verdict's limits, as multiples of the tolerance. A result follows the
/// mesh when 99% of the surface (both ways) is within `P99_K` tolerances,
/// 99.9% within `P999_K`, and almost none of it faces the wrong way.
const P99_K: f64 = 3.0;
const P999_K: f64 = 8.0;
const WRONG_WAY_MAX: f64 = 0.005;

/// A spot farther from the mesh than this many times what the mesh's own
/// coarseness explains is too small to move the percentiles but may be a
/// real miss. The verdict is then uncertain, so the finer check runs.
const LOCAL_K: f64 = 3.5;

/// Within this share of a limit (either side), a verdict is uncertain.
const MARGIN: f64 = 0.25;

/// Below this certainty, a second, finer check decides.
const RECHECK_BELOW: f64 = 0.5;

/// At most this many points are used by the first comparison. The native
/// engine uses the same 30,000–150,000 range.
const POINTS_MIN: usize = 30_000;
const POINTS_MAX: usize = 150_000;
const POINTS_PER_TRIANGLE: usize = 30;
const RECHECK_POINTS_MAX: usize = 450_000;

/// Work budget for exact far-point re-measurement, in far points x faces.
/// One `PointDistance` query against a many-face shape costs a fraction of
/// a second (measured ~0.3 s on an 11.8k-face shape), so an unbounded loop
/// could dominate the whole conversion.
const FAR_EXACT_WORK_BUDGET: usize = 1_000_000;

const DEG: f64 = 180.0 / std::f64::consts::PI;

/// The farthest a single face may stand off the mesh before the result is
/// marked poor, even when the percentiles pass.
const FACE_OFF_LIMIT: f64 = 0.25;

/// A mesh corner this near a face's own surface lies on it, for the chord
/// test: a true round on a coarse mesh stands off its flat triangles by the
/// chord's sag, and that is not the face's error.
const FACE_CHORD_ON: f64 = 0.002;

/// The face standing farthest off the mesh where the mesh's chords do not
/// explain it. The native engine calls this `face_off`.
#[derive(Debug, Clone, Serialize)]
pub struct FaceOff {
    pub face: usize,
    pub kind: &'static str,
    pub area: f64,
    pub at: [f64; 3],
    pub distance: f64,
    pub points: usize,
}

#[derive(Debug, Clone, Copy)]
struct ShapeSample {
    point: [f64; 3],
    normal: [f64; 3],
    face: usize,
}

/// Options for one judge run.
#[derive(Debug, Clone, Copy)]
pub struct JudgeOptions {
    /// Whether a low-certainty verdict is measured again on a finer shape.
    pub recheck: bool,
    /// Number of points for the first comparison; `None` uses the native
    /// rule based on the mesh's triangle count.
    pub points: Option<usize>,
    /// A result already known to be an exact box: its mesh is all flat
    /// planes, so the mesh-kind and noise passes have nothing to find.
    pub clean: bool,
}

impl Default for JudgeOptions {
    fn default() -> Self {
        Self {
            recheck: true,
            points: None,
            clean: false,
        }
    }
}

/// The native engine's verdict fields, plus a plain-language summary for the
/// page. `ok` is the fit rule; `certainty` says how close the answer is to a
/// limit, and `rechecked` says whether the finer pass decided.
#[derive(Debug, Clone, Serialize)]
pub struct Verdict {
    /// The fit rule alone, before the per-face rule. The candidate loop uses
    /// this; the reported `ok` also requires every face to pass.
    pub fit_ok: bool,
    pub ok: bool,
    pub tolerance: f64,
    pub within: f64,
    pub within2: f64,
    pub p99: f64,
    pub p999: f64,
    pub max: f64,
    pub worst: [f64; 3],
    pub wrong_way: f64,
    pub wrong_way_shape: f64,
    pub wrong_way_points: f64,
    pub mesh_kind: &'static str,
    pub certainty: f64,
    pub local_max: f64,
    pub rechecked: bool,
    pub empty: bool,
    pub unknown: bool,
    pub score: f64,
    pub summary: String,
    pub face_off: Option<FaceOff>,
    pub face_poor: bool,
    pub face_words: String,
}

impl Verdict {
    fn unknown(tolerance: f64) -> Self {
        Self {
            fit_ok: true,
            ok: true,
            tolerance,
            within: 0.0,
            within2: 0.0,
            p99: 0.0,
            p999: 0.0,
            max: 0.0,
            worst: [0.0; 3],
            wrong_way: 0.0,
            wrong_way_shape: 0.0,
            wrong_way_points: 0.0,
            mesh_kind: "clean",
            certainty: 0.0,
            local_max: 0.0,
            rechecked: false,
            empty: false,
            unknown: true,
            score: -3.0,
            summary: "it couldn't be compared with the mesh".into(),
            face_off: None,
            face_poor: false,
            face_words: String::new(),
        }
    }

    /// A verdict for a mesh already proved to be the boundary of the exact
    /// box built from it. No sampling can say more than that.
    pub fn exact_box(tolerance: f64) -> Self {
        Self {
            fit_ok: true,
            ok: true,
            tolerance,
            within: 1.0,
            within2: 1.0,
            p99: 0.0,
            p999: 0.0,
            max: 0.0,
            worst: [0.0; 3],
            wrong_way: 0.0,
            wrong_way_shape: 0.0,
            wrong_way_points: 0.0,
            mesh_kind: "clean",
            certainty: 1.0,
            local_max: 0.0,
            rechecked: false,
            empty: false,
            unknown: false,
            score: 0.0,
            summary: format!(
                "100.0% of the surface is within {:.2} mm of the mesh; largest gap 0.000 mm",
                2.0 * tolerance
            ),
            face_off: None,
            face_poor: false,
            face_words: String::new(),
        }
    }

    fn empty(tolerance: f64) -> Self {
        Self {
            fit_ok: false,
            ok: false,
            tolerance,
            within: 0.0,
            within2: 0.0,
            p99: 0.0,
            p999: 0.0,
            max: 0.0,
            worst: [0.0; 3],
            wrong_way: 0.0,
            wrong_way_shape: 0.0,
            wrong_way_points: 0.0,
            mesh_kind: "clean",
            certainty: 1.0,
            local_max: 0.0,
            rechecked: false,
            empty: true,
            unknown: false,
            score: -1e9,
            summary: "the shape has no surface to compare with the mesh".into(),
            face_off: None,
            face_poor: false,
            face_words: String::new(),
        }
    }

    fn from_comparison(result: Comparison, tolerance: f64) -> Self {
        if result.empty {
            return Self::empty(tolerance);
        }
        let p99 = result.to_shape.p99.max(result.to_mesh.p99) / tolerance;
        let p999 = result.to_shape.p999.max(result.to_mesh.p999) / tolerance;
        let wrong_way = result.wrong_way.max(result.wrong_way_shape);
        let fit_ok = p99 <= P99_K && p999 <= P999_K && wrong_way <= WRONG_WAY_MAX;
        let local = result.local_max;
        let score = -p99 - 0.25 * p999 - 200.0 * wrong_way - 0.25 * (local - LOCAL_K).max(0.0);
        let (certainty, doubt) = certainty(&result, p99, p999, wrong_way, local);
        let face_off = result.face_off.clone();
        let face_poor = face_off
            .as_ref()
            .is_some_and(|face| face.distance > FACE_OFF_LIMIT);
        let ok = fit_ok && !face_poor;
        let face_words = if face_poor {
            face_off.as_ref().map(face_words).unwrap_or_default()
        } else {
            String::new()
        };
        let mut summary = summary(&result, tolerance, wrong_way);
        if face_poor {
            summary.push_str("; ");
            summary.push_str(&face_words);
        }
        Self {
            fit_ok,
            ok,
            tolerance,
            within: result.within,
            within2: result.within2,
            p99: result.to_shape.p99.max(result.to_mesh.p99),
            p999: result.to_shape.p999.max(result.to_mesh.p999),
            max: result.worst_distance,
            worst: result.worst,
            wrong_way: result.wrong_way,
            wrong_way_shape: result.wrong_way_shape,
            wrong_way_points: result.wrong_way_points,
            mesh_kind: result.mesh_kind,
            certainty,
            local_max: local,
            rechecked: false,
            empty: false,
            unknown: false,
            score,
            summary: if ok {
                summary
            } else {
                format!("{summary}, which isn't close enough ({doubt})")
            },
            face_off,
            face_poor,
            face_words,
        }
    }
}

fn face_words(face: &FaceOff) -> String {
    let kind = match face.kind {
        "bsplinesurface" => "freeform (B-spline)",
        "surfaceofrevolution" => "revolved",
        "surfaceofextrusion" => "extruded",
        "offsetsurface" => "offset",
        "beziersurface" => "freeform (Bezier)",
        "othersurface" => "curved",
        other => other,
    };
    format!(
        "a {kind} face of {:.2} mm2 stands {:.2} mm off the mesh near ({:.1}, {:.1}, {:.1}), more than 0.25 mm",
        face.area, face.distance, face.at[0], face.at[1], face.at[2]
    )
}

/// Compare a shape with a mesh. The mesh is welded at `weld` first (an STL
/// repeats every vertex once per triangle). `tolerance` is the absolute fit
/// tolerance in model units, as the native pipeline computes it from the
/// body's diagonal and quality.
pub fn judge(
    document: &Document,
    shape: &Shape,
    mesh: &Triangulation,
    tolerance: f64,
    weld: f64,
    options: JudgeOptions,
) -> Verdict {
    let tolerance = tolerance.max(1e-9);
    let welded = weld_mesh(mesh, weld.max(1e-12));
    if welded.triangles.is_empty() {
        return Verdict::empty(tolerance);
    }
    let points = options.points.unwrap_or_else(|| {
        (POINTS_PER_TRIANGLE * welded.triangles.len()).clamp(POINTS_MIN, POINTS_MAX)
    });
    // The source mesh is the same on both passes; its normals, BVH, local
    // curvature and noise measurements are built once and reused when the
    // finer recheck runs.
    let source = match Source::new(&welded, tolerance, options.clean) {
        Ok(source) => source,
        Err(_) => return Verdict::unknown(tolerance),
    };
    let first = match compare(document, shape, &source, tolerance, points, false) {
        Ok(result) => result,
        Err(_) => return Verdict::unknown(tolerance),
    };
    let mut verdict = Verdict::from_comparison(first, tolerance);
    if options.recheck && verdict.certainty < RECHECK_BELOW && !verdict.empty {
        let more = (points.saturating_mul(3)).min(RECHECK_POINTS_MAX);
        if let Ok(second) = compare(document, shape, &source, tolerance, more, true) {
            let mut second = Verdict::from_comparison(second, tolerance);
            second.rechecked = true;
            verdict = second;
        }
    }
    verdict
}

/// Whether every vertex of a closed mesh lies on one of its bounding box's
/// six faces, every triangle is axial, and the mesh fills the box. Such a
/// mesh is a box: the fast path can name it and the judge needs no samples.
pub fn box_like(mesh: &Triangulation, tolerance: f64) -> bool {
    if !mesh.is_closed() || mesh.triangles.len() < 12 {
        return false;
    }
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for point in &mesh.positions {
        for (axis, value) in [point.x, point.y, point.z].into_iter().enumerate() {
            lo[axis] = lo[axis].min(value);
            hi[axis] = hi[axis].max(value);
        }
    }
    let volume = (hi[0] - lo[0]) * (hi[1] - lo[1]) * (hi[2] - lo[2]);
    if !volume.is_finite() || volume <= 0.0 || mesh.volume().abs() / volume <= 0.999 {
        return false;
    }
    let reach = tolerance.max(diagonal(&mesh.positions) * 1e-6);
    for point in &mesh.positions {
        let values = [point.x, point.y, point.z];
        let mut on = false;
        for axis in 0..3 {
            if (values[axis] - lo[axis]).abs() <= reach || (values[axis] - hi[axis]).abs() <= reach
            {
                on = true;
                break;
            }
        }
        if !on {
            return false;
        }
    }
    for triangle in &mesh.triangles {
        let normal = triangle_normal(&mesh.positions, *triangle);
        let aligned = normal.iter().any(|value| value.abs() >= 1.0 - 1e-4);
        if !aligned {
            return false;
        }
    }
    true
}

/// A shape's mesh is built once per candidate; the caller can pass this to
/// [`judge`] through [`JudgeOptions`]? Kept internal for now: the tessellation
/// is cheap compared with recognition, and building it from the document
/// keeps the API small.
struct Surface {
    points: Vec<[f64; 3]>,
    triangles: Vec<[u32; 3]>,
    normals: Vec<[f64; 3]>,
    areas: Vec<f64>,
}

struct Comparison {
    empty: bool,
    to_shape: Percentiles,
    to_mesh: Percentiles,
    within: f64,
    within2: f64,
    wrong_way: f64,
    wrong_way_shape: f64,
    wrong_way_points: f64,
    worst: [f64; 3],
    worst_distance: f64,
    local_max: f64,
    mesh_kind: &'static str,
    face_off: Option<FaceOff>,
}

#[derive(Debug, Clone, Copy, Default)]
struct Percentiles {
    p99: f64,
    p999: f64,
}

/// The source mesh side of a comparison, independent of the shape and of
/// whether this is the first pass or the finer recheck.
struct Source {
    surface: Surface,
    bvh: Bvh,
    local_dev: Vec<f64>,
    mesh_kind: &'static str,
    allow: f64,
}

impl Source {
    fn new(mesh: &Triangulation, tolerance: f64, clean: bool) -> Result<Self, String> {
        let surface = Surface::new(mesh.positions.clone(), mesh.triangles.clone());
        if surface.triangles.is_empty() {
            return Err("the mesh has no triangles".into());
        }
        let bvh = Bvh::build(mesh).map_err(|error| error.to_string())?;
        // The mesh's own coarseness where each triangle is: a true curved
        // surface may stand off a big flat triangle by that triangle's sag.
        let local_dev = if clean {
            vec![0.0; surface.triangles.len()]
        } else {
            local_deflection(&surface)
        };
        let deflection = if clean {
            0.0
        } else {
            mesh_deflection(&surface)
        };
        // A mesh with no measurable curvature has nothing for the quadric fit
        // to find; skipping it keeps a dense box or plate cheap. A scan's
        // triangles bend, so its deflection is above this gate.
        let noise = if clean || deflection <= tolerance * 0.1 {
            0.0
        } else {
            mesh_noise(&surface)
        };
        let thin = thin_share(&surface, noise);
        let mesh_kind = if noise > 0.5 * tolerance || thin > WRONG_WAY_MAX {
            "scan"
        } else if deflection > tolerance {
            "coarse"
        } else {
            "clean"
        };
        let allow = tolerance.max(deflection).max(noise);
        Ok(Self {
            surface,
            bvh,
            local_dev,
            mesh_kind,
            allow,
        })
    }
}

fn compare(
    document: &Document,
    shape: &Shape,
    source: &Source,
    tolerance: f64,
    points: usize,
    fine: bool,
) -> Result<Comparison, String> {
    let mesh_surface = &source.surface;
    let deflection = Deflection::with_chord(tolerance * if fine { 0.125 } else { 0.25 })
        .map_err(|error| error.to_string())?;
    let welded = triangulate_with_faces(
        document.model(),
        shape,
        deflection,
        None,
        Tolerances::millimetres(),
    )
    .map_err(|error| error.to_string())?;
    // Use each face's own triangles, not the welded whole: the whole adds
    // triangles to seal cracks between faces, and a seal across a concave
    // profile is a chord far outside the shape. Distances need only the
    // faces themselves; face ownership can be carried separately later.
    let mut shape_positions = Vec::new();
    let mut shape_triangles = Vec::new();
    for (_, mesh) in &welded.faces {
        let Ok(mesh) = mesh else { continue };
        let offset = shape_positions.len() as u32;
        shape_positions.extend(mesh.positions.iter().copied());
        for triangle in &mesh.triangles {
            shape_triangles.push([
                triangle[0] + offset,
                triangle[1] + offset,
                triangle[2] + offset,
            ]);
        }
    }
    if shape_triangles.is_empty() {
        return Ok(Comparison::empty());
    }
    let mut shape_mesh = Triangulation::new();
    shape_mesh.positions = shape_positions;
    shape_mesh.triangles = shape_triangles;
    let shape_bvh = Bvh::build(&shape_mesh).map_err(|error| error.to_string())?;
    let shape_surface = Surface::new(shape_mesh.positions, shape_mesh.triangles);

    let mut rng = Rng::new(0x5eed_1234_5678_9abc);
    let (mesh_points, mesh_triangles) = sample(mesh_surface, points, &mut rng);
    // Shape points are drawn in the faces' own (u, v), then evaluated on
    // the exact surface. A coarse chord triangle across a wavy profile can
    // stand far off the surface even though its corners are on it; sampling
    // its barycentric (u, v) follows the surface, not the chord.
    let shape_samples = sample_shape(
        document,
        &welded.faces,
        points,
        &mut rng,
        Tolerances::millimetres(),
    );
    let shape_points: Vec<[f64; 3]> = shape_samples.iter().map(|sample| sample.point).collect();
    let shape_normals: Vec<[f64; 3]> = shape_samples.iter().map(|sample| sample.normal).collect();

    let mesh_bvh = &source.bvh;

    let mesh_to_shape = shape_bvh.nearest_many(&as_points(&mesh_points), f64::INFINITY);
    let shape_to_mesh = mesh_bvh.nearest_many(&as_points(&shape_points), f64::INFINITY);

    let mut d_ms = Vec::with_capacity(mesh_points.len());
    let mut d_sm = Vec::with_capacity(shape_points.len());
    let mut wrong_ms = Vec::with_capacity(mesh_points.len());
    let mut wrong_sm = Vec::with_capacity(shape_points.len());
    let mut shape_mesh_tri = Vec::with_capacity(shape_points.len());
    let mut local = Vec::with_capacity(mesh_points.len() + shape_points.len());

    let local_dev = &source.local_dev;
    let mesh_kind = source.mesh_kind;
    let allow = source.allow;

    for (index, hit) in mesh_to_shape.iter().enumerate() {
        let distance = hit.map_or(f64::INFINITY, |hit| hit.distance);
        d_ms.push(distance);
        let shape_normal = hit
            .map(|hit| shape_surface.normal(hit.triangle as usize))
            .unwrap_or([0.0, 0.0, 0.0]);
        let mesh_normal = mesh_surface.normal(mesh_triangles[index] as usize);
        let angle = angle_deg(mesh_normal, shape_normal);
        let near_edge = distance > 0.5 * allow;
        wrong_ms.push(angle > WRONG_WAY_DEG && !(near_edge && distance < 2.0 * allow));
        local.push(distance / allow.max(local_dev[mesh_triangles[index] as usize]));
    }
    // A shape's tessellation can be coarser than the face it stands for, so
    // a mesh point over the limit is measured again on the face surfaces
    // themselves. This is the native engine's `exact_distances` cap: a few
    // thousand points, not the whole sample.
    let far: Vec<usize> = d_ms
        .iter()
        .enumerate()
        .filter(|entry| *entry.1 > allow)
        .map(|(index, _)| index)
        .take(2000)
        .collect();
    // Exact re-measurement against the B-rep faces only refines the BVH
    // tessellation distance. When every face is planar the facet triangles
    // are the faces themselves, so the BVH distance is already exact and
    // the loop is skipped; for curved shapes the loop's work is bounded
    // (see FAR_EXACT_WORK_BUDGET), and skipping it only leaves the coarser
    // BVH distances in place, as when PointDistance is unavailable.
    let all_planar = welded
        .faces
        .iter()
        .all(|(face, _)| face_kind(document, face) == "plane");
    let far_work = far.len().saturating_mul(welded.faces.len());
    if !far.is_empty()
        && !all_planar
        && far_work <= FAR_EXACT_WORK_BUDGET
        && let Ok(points) = PointDistance::of(document.model(), shape, Tolerances::millimetres())
    {
        for index in far {
            if let Ok((distance, _)) =
                points.nearest(as_point(mesh_points[index]), Tolerances::millimetres())
                && distance < d_ms[index]
            {
                d_ms[index] = distance;
                wrong_ms[index] = false;
                local[index] = distance / allow.max(local_dev[mesh_triangles[index] as usize]);
            }
        }
    }
    for (index, hit) in shape_to_mesh.iter().enumerate() {
        let distance = hit.map_or(f64::INFINITY, |hit| hit.distance);
        d_sm.push(distance);
        let mesh_triangle = hit.map_or(0, |hit| hit.triangle as usize);
        shape_mesh_tri.push(mesh_triangle);
        let mesh_normal = hit
            .map(|hit| mesh_surface.normal(hit.triangle as usize))
            .unwrap_or([0.0, 0.0, 0.0]);
        let shape_normal = shape_normals[index];
        let angle = angle_deg(shape_normal, mesh_normal);
        wrong_sm.push(angle > WRONG_WAY_DEG && distance < 2.0 * allow);
        local.push(distance / allow.max(local_dev[mesh_triangle]));
    }

    let face_fault = find_face_fault(
        document,
        &welded.faces,
        &shape_samples,
        &shape_to_mesh,
        &d_sm,
        mesh_surface,
    );
    let worst_ms = max_index(&d_ms);
    let worst_sm = max_index(&d_sm);
    let (worst, worst_distance) = if d_ms[worst_ms] >= d_sm[worst_sm] {
        (mesh_points[worst_ms], d_ms[worst_ms])
    } else {
        (shape_points[worst_sm], d_sm[worst_sm])
    };

    let wrong_way_points = mean_bool(&wrong_ms).max(mean_bool(&wrong_sm));
    let wrong_way = coherent(&mesh_points, &wrong_ms, allow, mesh_surface);
    let wrong_way_shape = coherent(&shape_points, &wrong_sm, allow, mesh_surface);

    let eq_ms: Vec<f64> = d_ms
        .iter()
        .enumerate()
        .map(|(index, &distance)| {
            distance / allow.max(local_dev[mesh_triangles[index] as usize]) * allow
        })
        .collect();
    let eq_sm: Vec<f64> = d_sm
        .iter()
        .enumerate()
        .map(|(index, &distance)| distance / allow.max(local_dev[shape_mesh_tri[index]]) * allow)
        .collect();
    let mut eq_ms_sorted = eq_ms.clone();
    let mut eq_sm_sorted = eq_sm.clone();
    sort(&mut eq_ms_sorted);
    sort(&mut eq_sm_sorted);

    Ok(Comparison {
        empty: false,
        to_shape: Percentiles {
            p99: percentile(&eq_ms_sorted, 99.0),
            p999: percentile(&eq_ms_sorted, 99.9),
        },
        to_mesh: Percentiles {
            p99: percentile(&eq_sm_sorted, 99.0),
            p999: percentile(&eq_sm_sorted, 99.9),
        },
        within: mean_within(&d_ms, allow),
        within2: mean_within(&d_ms, 2.0 * allow),
        wrong_way,
        wrong_way_shape,
        wrong_way_points,
        worst,
        worst_distance,
        local_max: local.iter().copied().fold(0.0, f64::max),
        mesh_kind,
        face_off: face_fault,
    })
}

impl Comparison {
    fn empty() -> Self {
        Self {
            empty: true,
            to_shape: Percentiles::default(),
            to_mesh: Percentiles::default(),
            within: 0.0,
            within2: 0.0,
            wrong_way: 0.0,
            wrong_way_shape: 0.0,
            wrong_way_points: 0.0,
            worst: [0.0; 3],
            worst_distance: 0.0,
            local_max: 0.0,
            mesh_kind: "clean",
            face_off: None,
        }
    }
}

impl Surface {
    fn new(points: Vec<Point>, triangles: Vec<[u32; 3]>) -> Self {
        let points: Vec<[f64; 3]> = points.into_iter().map(point_array).collect();
        let (normals, areas) = normals_and_areas(&points, &triangles);
        Self {
            points,
            triangles,
            normals,
            areas,
        }
    }

    fn normal(&self, index: usize) -> [f64; 3] {
        self.normals.get(index).copied().unwrap_or([0.0; 3])
    }
}

fn normals_and_areas(points: &[[f64; 3]], triangles: &[[u32; 3]]) -> (Vec<[f64; 3]>, Vec<f64>) {
    let mut normals = Vec::with_capacity(triangles.len());
    let mut areas = Vec::with_capacity(triangles.len());
    for triangle in triangles {
        let Some(a) = points.get(triangle[0] as usize) else {
            normals.push([0.0; 3]);
            areas.push(0.0);
            continue;
        };
        let Some(b) = points.get(triangle[1] as usize) else {
            normals.push([0.0; 3]);
            areas.push(0.0);
            continue;
        };
        let Some(c) = points.get(triangle[2] as usize) else {
            normals.push([0.0; 3]);
            areas.push(0.0);
            continue;
        };
        let cross = cross(sub(*b, *a), sub(*c, *a));
        let length = norm(cross);
        areas.push(0.5 * length);
        normals.push(if length > 0.0 {
            scale(cross, 1.0 / length)
        } else {
            [0.0; 3]
        });
    }
    (normals, areas)
}

fn weld_mesh(mesh: &Triangulation, tolerance: f64) -> Triangulation {
    let diagonal = diagonal(&mesh.positions);
    let cell = tolerance.max(diagonal * 1e-9).max(1e-12);
    let key = |point: Point| {
        (
            (point.x / cell).floor() as i64,
            (point.y / cell).floor() as i64,
            (point.z / cell).floor() as i64,
        )
    };
    let mut buckets: HashMap<(i64, i64, i64), Vec<u32>> = HashMap::new();
    let mut positions: Vec<Point> = Vec::new();
    let mut remap = vec![0u32; mesh.positions.len()];
    for (index, &point) in mesh.positions.iter().enumerate() {
        let (kx, ky, kz) = key(point);
        let mut found = None;
        'search: for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(bucket) = buckets.get(&(kx + dx, ky + dy, kz + dz)) {
                        for &other in bucket {
                            if positions[other as usize].distance(point) <= tolerance {
                                found = Some(other);
                                break 'search;
                            }
                        }
                    }
                }
            }
        }
        let mapped = if let Some(other) = found {
            other
        } else {
            let other = positions.len() as u32;
            positions.push(point);
            buckets.entry((kx, ky, kz)).or_default().push(other);
            other
        };
        remap[index] = mapped;
    }
    let mut triangles = Vec::with_capacity(mesh.triangles.len());
    for triangle in &mesh.triangles {
        let mapped = triangle.map(|index| remap[index as usize]);
        if mapped[0] != mapped[1] && mapped[1] != mapped[2] && mapped[2] != mapped[0] {
            triangles.push(mapped);
        }
    }
    let mut out = Triangulation::new();
    out.positions = positions;
    out.triangles = triangles;
    // An STL's triangles are not guaranteed to agree with their neighbours,
    // and a hollow part's inner wall must face into the cavity, not outward
    // like its outer wall. Distances do not care, but the direction check
    // does: an unoriented mesh reports half of a hollow part as wrong way.
    crate::repair::orient(&mut out);
    out
}

fn sample(surface: &Surface, count: usize, rng: &mut Rng) -> (Vec<[f64; 3]>, Vec<u32>) {
    let total: f64 = surface.areas.iter().sum();
    if total <= 0.0 || surface.triangles.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut cumulative = Vec::with_capacity(surface.areas.len());
    let mut running = 0.0;
    for &area in &surface.areas {
        running += area;
        cumulative.push(running);
    }
    let mut points = Vec::with_capacity(count);
    let mut triangles = Vec::with_capacity(count);
    for _ in 0..count {
        let target = rng.next_f64() * total;
        let index = cumulative.partition_point(|&value| value < target);
        let index = index.min(surface.triangles.len() - 1);
        let triangle = surface.triangles[index];
        let a = surface.points[triangle[0] as usize];
        let b = surface.points[triangle[1] as usize];
        let c = surface.points[triangle[2] as usize];
        let r1 = rng.next_f64().sqrt();
        let r2 = rng.next_f64();
        let wa = 1.0 - r1;
        let wb = r1 * (1.0 - r2);
        let wc = r1 * r2;
        points.push([
            wa * a[0] + wb * b[0] + wc * c[0],
            wa * a[1] + wb * b[1] + wc * c[1],
            wa * a[2] + wb * b[2] + wc * c[2],
        ]);
        triangles.push(index as u32);
    }
    (points, triangles)
}

fn sample_shape(
    document: &Document,
    faces: &[FaceMesh],
    count: usize,
    rng: &mut Rng,
    tol: Tolerances,
) -> Vec<ShapeSample> {
    let mut areas = Vec::with_capacity(faces.len());
    let mut total = 0.0;
    for (_, mesh) in faces {
        let Ok(mesh) = mesh else {
            areas.push(0.0);
            continue;
        };
        let area: f64 = mesh
            .triangles
            .iter()
            .map(|triangle| triangle_area(&mesh.positions, *triangle))
            .sum();
        areas.push(area);
        total += area;
    }
    let mut out = Vec::with_capacity(count);
    if total <= 0.0 {
        return out;
    }
    for (face_index, (face, mesh)) in faces.iter().enumerate() {
        let Ok(mesh) = mesh else { continue };
        let face_area = areas[face_index];
        if face_area <= 0.0 {
            continue;
        }
        let mut n = (count as f64 * face_area / total).round() as usize;
        // A face needs enough points to be attributed a fault, even when it
        // is small. The native judge uses 200; cap the floor for shapes with
        // many facets so a 12,000-face fallback does not explode.
        let floor = if faces.len() <= 64 { 200 } else { 2 };
        n = n.max(floor).max(1);
        let mut cumulative = Vec::with_capacity(mesh.triangles.len());
        let mut running = 0.0;
        for triangle in &mesh.triangles {
            running += triangle_area(&mesh.positions, *triangle);
            cumulative.push(running);
        }
        for _ in 0..n {
            let target = rng.next_f64() * face_area;
            let triangle_index = cumulative
                .partition_point(|&value| value < target)
                .min(mesh.triangles.len() - 1);
            let triangle = mesh.triangles[triangle_index];
            let a = mesh.positions[triangle[0] as usize];
            let b = mesh.positions[triangle[1] as usize];
            let c = mesh.positions[triangle[2] as usize];
            let r1 = rng.next_f64().sqrt();
            let r2 = rng.next_f64();
            let weights = [1.0 - r1, r1 * (1.0 - r2), r1 * r2];
            let fallback = [
                weights[0] * a.x + weights[1] * b.x + weights[2] * c.x,
                weights[0] * a.y + weights[1] * b.y + weights[2] * c.y,
                weights[0] * a.z + weights[1] * b.z + weights[2] * c.z,
            ];
            let normal = triangle_normal(&mesh.positions, triangle);
            let exact = exact_on_face(document, face, mesh, triangle_index, weights, tol);
            let (point, normal) = exact.unwrap_or((fallback, normal));
            out.push(ShapeSample {
                point,
                normal,
                face: face_index,
            });
        }
    }
    out
}

fn find_face_fault(
    document: &Document,
    faces: &[FaceMesh],
    samples: &[ShapeSample],
    hits: &[Option<Hit>],
    distances: &[f64],
    mesh: &Surface,
) -> Option<FaceOff> {
    let mut per_face: HashMap<usize, (f64, [f64; 3], usize)> = HashMap::new();
    let mut face_points: HashMap<usize, Option<PointDistance>> = HashMap::new();
    for (index, sample) in samples.iter().enumerate() {
        let separation = distances[index];
        if !separation.is_finite() || separation <= FACE_OFF_LIMIT {
            continue;
        }
        let Some(hit) = hits[index] else { continue };
        let triangle = mesh.triangles[hit.triangle as usize];
        let longest = {
            let a = mesh.points[triangle[0] as usize];
            let b = mesh.points[triangle[1] as usize];
            let c = mesh.points[triangle[2] as usize];
            distance(a, b).max(distance(b, c)).max(distance(c, a))
        };
        let kind = face_kind(document, &faces[sample.face].0);
        let simple = matches!(kind, "plane" | "cylinder" | "cone" | "sphere" | "torus");
        // A mesh is a polyhedron inscribed in the design; a far point within
        // half the chord's longest side is the chord's sag, not the face's
        // error, but only when the chord's three corners are on the face
        // itself. A bump 0.6 mm off a flat face has corners off it, so it
        // is still a fault.
        let chord = if simple {
            let point_distance = face_points.entry(sample.face).or_insert_with(|| {
                PointDistance::of(
                    document.model(),
                    &faces[sample.face].0,
                    Tolerances::millimetres(),
                )
                .ok()
            });
            point_distance.as_ref().is_some_and(|point_distance| {
                [0, 1, 2].iter().all(|&corner| {
                    let at = mesh.points[triangle[corner] as usize];
                    point_distance
                        .nearest(as_point(at), Tolerances::millimetres())
                        .map_or(false, |(distance, _)| distance <= FACE_CHORD_ON)
                })
            })
        } else {
            false
        };
        if chord && separation <= 0.5 * longest {
            continue;
        }
        let entry = per_face
            .entry(sample.face)
            .or_insert((separation, sample.point, 0));
        entry.2 += 1;
        if separation > entry.0 {
            entry.0 = separation;
            entry.1 = sample.point;
        }
    }
    let (&face, entry) = per_face.iter().max_by(|a, b| a.1.0.total_cmp(&b.1.0))?;
    let (distance, at, points) = *entry;
    let mesh = faces.get(face)?.1.as_ref().ok()?;
    let area: f64 = mesh
        .triangles
        .iter()
        .map(|triangle| triangle_area(&mesh.positions, *triangle))
        .sum();
    Some(FaceOff {
        face,
        kind: face_kind(document, &faces[face].0),
        area,
        at,
        distance,
        points,
    })
}

fn face_kind(document: &Document, face: &Shape) -> &'static str {
    let Some(data) = document
        .model()
        .node(face)
        .and_then(|node| node.data().as_face())
    else {
        return "other";
    };
    match document.model().geometry().surface(data.surface) {
        Some(SurfaceGeometry::Plane(_)) => "plane",
        Some(SurfaceGeometry::Cylinder(_)) => "cylinder",
        Some(SurfaceGeometry::Cone(_)) => "cone",
        Some(SurfaceGeometry::Sphere(_)) => "sphere",
        Some(SurfaceGeometry::Torus(_)) => "torus",
        Some(SurfaceGeometry::BSpline(_)) => "bsplinesurface",
        Some(SurfaceGeometry::Revolution(_)) => "surfaceofrevolution",
        Some(SurfaceGeometry::Extrusion(_)) => "surfaceofextrusion",
        Some(_) => "othersurface",
        None => "other",
    }
}

fn exact_on_face(
    document: &Document,
    face: &Shape,
    mesh: &Triangulation,
    triangle: usize,
    weights: [f64; 3],
    tol: Tolerances,
) -> Option<([f64; 3], [f64; 3])> {
    let parameters = mesh.corner_parameters.get(triangle)?;
    let u =
        weights[0] * parameters[0].0 + weights[1] * parameters[1].0 + weights[2] * parameters[2].0;
    let v =
        weights[0] * parameters[0].1 + weights[1] * parameters[1].1 + weights[2] * parameters[2].1;
    let data = document
        .model()
        .node(face)
        .and_then(|node| node.data().as_face())?;
    let surface = document.model().geometry().surface(data.surface)?;
    let placement = face.transform(document.model().datums()).ok()?;
    let point = placement.apply(surface.point_at(u, v, tol).ok()?);
    let normal = surface.normal_at(u, v, tol).ok()?;
    let mut normal = placement.apply_vector(normal.vector());
    if face.orientation() == Orientation::Reversed {
        normal = -normal;
    }
    Some((point_array(point), [normal.x, normal.y, normal.z]))
}

fn triangle_area(points: &[Point], triangle: [u32; 3]) -> f64 {
    let a = point_array(points[triangle[0] as usize]);
    let b = point_array(points[triangle[1] as usize]);
    let c = point_array(points[triangle[2] as usize]);
    0.5 * norm(cross(sub(b, a), sub(c, a)))
}

fn triangle_normal(points: &[Point], triangle: [u32; 3]) -> [f64; 3] {
    let a = point_array(points[triangle[0] as usize]);
    let b = point_array(points[triangle[1] as usize]);
    let c = point_array(points[triangle[2] as usize]);
    let cross = cross(sub(b, a), sub(c, a));
    let length = norm(cross);
    if length > 0.0 {
        scale(cross, 1.0 / length)
    } else {
        [0.0; 3]
    }
}

fn as_point(point: [f64; 3]) -> Point {
    Point::new(point[0], point[1], point[2])
}

fn as_points(points: &[[f64; 3]]) -> Vec<Point> {
    points.iter().map(|point| as_point(*point)).collect()
}

fn diagonal(points: &[Point]) -> f64 {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for point in points {
        for (axis, value) in [point.x, point.y, point.z].into_iter().enumerate() {
            lo[axis] = lo[axis].min(value);
            hi[axis] = hi[axis].max(value);
        }
    }
    if !lo.iter().all(|value| value.is_finite()) || !hi.iter().all(|value| value.is_finite()) {
        return 1.0;
    }
    ((hi[0] - lo[0]).powi(2) + (hi[1] - lo[1]).powi(2) + (hi[2] - lo[2]).powi(2)).sqrt()
}

fn mesh_deflection(surface: &Surface) -> f64 {
    let mut edges: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for (index, triangle) in surface.triangles.iter().enumerate() {
        for edge in edges_of(*triangle) {
            edges.entry(edge).or_default().push(index);
        }
    }
    let mut values = Vec::new();
    let mut weights = Vec::new();
    for ((a, b), owners) in edges {
        if owners.len() != 2 {
            continue;
        }
        let (first, second) = (owners[0], owners[1]);
        let angle = angle_rad(surface.normals[first], surface.normals[second]);
        if !(angle > 1.0_f64.to_radians() && angle < 40.0_f64.to_radians()) {
            continue;
        }
        let length = distance(surface.points[a as usize], surface.points[b as usize]);
        if length <= 0.0 {
            continue;
        }
        let height =
            (2.0 * surface.areas[first] / length).min(2.0 * surface.areas[second] / length);
        values.push(height * angle / 8.0);
        weights.push(length);
    }
    weighted_percentile(&values, &weights, 95.0)
}

fn mesh_noise(surface: &Surface) -> f64 {
    if surface.triangles.len() < 50 {
        return 0.0;
    }
    let vertices = surface.points.len();
    let mut adjacency: Vec<Vec<u32>> = vec![Vec::new(); vertices];
    let mut edge_owners: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for (triangle_index, triangle) in surface.triangles.iter().enumerate() {
        for edge in edges_of(*triangle) {
            edge_owners.entry(edge).or_default().push(triangle_index);
            adjacency[edge.0 as usize].push(edge.1);
            adjacency[edge.1 as usize].push(edge.0);
        }
    }
    for neighbours in &mut adjacency {
        neighbours.sort_unstable();
        neighbours.dedup();
    }
    let sharp_cosine = 40.0_f64.to_radians().cos();
    let mut sharp = vec![false; vertices];
    for ((a, b), owners) in edge_owners {
        let is_sharp = owners.len() != 2
            || dot(surface.normals[owners[0]], surface.normals[owners[1]]) < sharp_cosine;
        if is_sharp {
            sharp[a as usize] = true;
            sharp[b as usize] = true;
        }
    }

    let limit = 5000usize;
    let stride = (vertices / limit).max(1);
    let mut residuals = Vec::new();
    let mut index = 0usize;
    while index < vertices && residuals.len() < limit {
        if !sharp[index] {
            let mut neighbours = Vec::new();
            for &one in &adjacency[index] {
                if sharp[one as usize] {
                    neighbours.clear();
                    break;
                }
                for &two in &adjacency[one as usize] {
                    if two as usize != index {
                        neighbours.push(two);
                    }
                }
            }
            neighbours.sort_unstable();
            neighbours.dedup();
            if neighbours.len() >= 8 && neighbours.iter().all(|&one| !sharp[one as usize]) {
                if let Some(residual) = quadric_residual(surface, index as u32, &neighbours) {
                    residuals.push(residual);
                }
            }
        }
        index += stride;
    }
    if residuals.len() < 50 {
        return 0.0;
    }
    sort(&mut residuals);
    percentile(&residuals, 50.0)
}

fn quadric_residual(surface: &Surface, vertex: u32, neighbours: &[u32]) -> Option<f64> {
    let point = surface.points[vertex as usize];
    let sample = &neighbours[..neighbours.len().min(40)];
    let count = sample.len() as f64;
    let mut centre = [0.0; 3];
    for &other in sample {
        let other = surface.points[other as usize];
        centre[0] += other[0];
        centre[1] += other[1];
        centre[2] += other[2];
    }
    centre = scale(centre, 1.0 / count);
    let mut covariance = [[0.0; 3]; 3];
    for &other in sample {
        let delta = sub(surface.points[other as usize], centre);
        for row in 0..3 {
            for column in 0..3 {
                covariance[row][column] += delta[row] * delta[column];
            }
        }
    }
    let normal = smallest_eigenvector(covariance)?;
    let seed = if normal[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let first = cross(normal, seed);
    let first_length = norm(first);
    if first_length <= 0.0 {
        return None;
    }
    let first = scale(first, 1.0 / first_length);
    let second = cross(normal, first);
    let mut matrix = [[0.0; 6]; 6];
    let mut rhs = [0.0; 6];
    for &other in sample {
        let delta = sub(surface.points[other as usize], centre);
        let x = dot(delta, first);
        let y = dot(delta, second);
        let z = dot(delta, normal);
        let row = [x * x, x * y, y * y, x, y, 1.0];
        for i in 0..6 {
            for j in 0..6 {
                matrix[i][j] += row[i] * row[j];
            }
            rhs[i] += row[i] * z;
        }
    }
    for (index, row) in matrix.iter_mut().enumerate() {
        row[index] += 1e-12;
    }
    let coefficients = solve6(matrix, rhs)?;
    let delta = sub(point, centre);
    let x = dot(delta, first);
    let y = dot(delta, second);
    let z = dot(delta, normal);
    let predicted = coefficients[0] * x * x
        + coefficients[1] * x * y
        + coefficients[2] * y * y
        + coefficients[3] * x
        + coefficients[4] * y
        + coefficients[5];
    Some((z - predicted).abs())
}

fn thin_share(surface: &Surface, noise: f64) -> f64 {
    if noise <= 0.0 {
        return 0.0;
    }
    let total: f64 = surface.areas.iter().sum();
    if total <= 0.0 {
        return 0.0;
    }
    let mut thin = 0.0;
    for (index, triangle) in surface.triangles.iter().enumerate() {
        let longest = longest_edge(surface, *triangle);
        if longest > 0.0 {
            let height = 2.0 * surface.areas[index] / longest;
            if height < 4.0 * noise {
                thin += surface.areas[index];
            }
        }
    }
    thin / total
}

fn smallest_eigenvector(mut matrix: [[f64; 3]; 3]) -> Option<[f64; 3]> {
    let mut vectors = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let largest_value = matrix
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
        if largest <= largest_value * 1e-15 {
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
    let eigenvalues = [matrix[0][0], matrix[1][1], matrix[2][2]];
    let mut smallest = 0;
    for index in 1..3 {
        if eigenvalues[index] < eigenvalues[smallest] {
            smallest = index;
        }
    }
    let axis = [
        vectors[0][smallest],
        vectors[1][smallest],
        vectors[2][smallest],
    ];
    let magnitude = norm(axis);
    if !magnitude.is_finite() || magnitude <= 0.0 {
        return None;
    }
    Some(scale(axis, 1.0 / magnitude))
}

fn solve6(mut matrix: [[f64; 6]; 6], mut rhs: [f64; 6]) -> Option<[f64; 6]> {
    for column in 0..6 {
        let mut pivot = column;
        for row in column + 1..6 {
            if matrix[row][column].abs() > matrix[pivot][column].abs() {
                pivot = row;
            }
        }
        if matrix[pivot][column].abs() <= 1e-18 {
            return None;
        }
        if pivot != column {
            matrix.swap(pivot, column);
            rhs.swap(pivot, column);
        }
        let divisor = matrix[column][column];
        for entry in column..6 {
            matrix[column][entry] /= divisor;
        }
        rhs[column] /= divisor;
        for row in 0..6 {
            if row == column {
                continue;
            }
            let factor = matrix[row][column];
            if factor == 0.0 {
                continue;
            }
            for entry in column..6 {
                matrix[row][entry] -= factor * matrix[column][entry];
            }
            rhs[row] -= factor * rhs[column];
        }
    }
    Some(rhs)
}

fn local_deflection(surface: &Surface) -> Vec<f64> {
    let mut out: Vec<f64> = vec![0.0; surface.triangles.len()];
    let mut edges: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for (index, triangle) in surface.triangles.iter().enumerate() {
        for edge in edges_of(*triangle) {
            edges.entry(edge).or_default().push(index);
        }
    }
    for ((a, b), owners) in edges {
        if owners.len() != 2 {
            continue;
        }
        let (first, second) = (owners[0], owners[1]);
        let angle = angle_rad(surface.normals[first], surface.normals[second]);
        if !(angle > 1.0_f64.to_radians() && angle < 40.0_f64.to_radians()) {
            continue;
        }
        let length = distance(surface.points[a as usize], surface.points[b as usize]);
        if length <= 0.0 {
            continue;
        }
        for owner in [first, second] {
            let longest = longest_edge(surface, surface.triangles[owner]);
            out[owner] = out[owner].max(longest * angle / 6.0);
        }
    }
    out
}

fn longest_edge(surface: &Surface, triangle: [u32; 3]) -> f64 {
    let a = surface.points[triangle[0] as usize];
    let b = surface.points[triangle[1] as usize];
    let c = surface.points[triangle[2] as usize];
    distance(a, b).max(distance(b, c)).max(distance(c, a))
}

fn coherent(points: &[[f64; 3]], flags: &[bool], allow: f64, mesh: &Surface) -> f64 {
    if !flags.iter().any(|&flag| flag) {
        return 0.0;
    }
    let step = (mesh.areas.iter().sum::<f64>() / points.len().max(1) as f64).sqrt();
    let edge = median_edge(mesh);
    let radius = edge.clamp(2.5 * step, 6.0 * step).max(allow);
    let cell = radius.max(1e-9);
    let mut grid: HashMap<(i64, i64, i64), Vec<usize>> = HashMap::new();
    for (index, point) in points.iter().enumerate() {
        let key = (
            (point[0] / cell).floor() as i64,
            (point[1] / cell).floor() as i64,
            (point[2] / cell).floor() as i64,
        );
        grid.entry(key).or_default().push(index);
    }
    let mut kept = 0usize;
    for (index, point) in points.iter().enumerate() {
        if !flags[index] {
            continue;
        }
        let key = (
            (point[0] / cell).floor() as i64,
            (point[1] / cell).floor() as i64,
            (point[2] / cell).floor() as i64,
        );
        let mut total = 0usize;
        let mut hit = 0usize;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(bucket) = grid.get(&(key.0 + dx, key.1 + dy, key.2 + dz)) {
                        for &other in bucket {
                            if distance(*point, points[other]) <= radius {
                                total += 1;
                                hit += usize::from(flags[other]);
                            }
                        }
                    }
                }
            }
        }
        if hit * 2 > total {
            kept += 1;
        }
    }
    kept as f64 / points.len().max(1) as f64
}

fn median_edge(surface: &Surface) -> f64 {
    let mut lengths = Vec::new();
    for triangle in &surface.triangles {
        let a = surface.points[triangle[0] as usize];
        let b = surface.points[triangle[1] as usize];
        let c = surface.points[triangle[2] as usize];
        lengths.push(distance(a, b));
        lengths.push(distance(b, c));
        lengths.push(distance(c, a));
    }
    sort(&mut lengths);
    percentile(&lengths, 50.0)
}

fn certainty(
    result: &Comparison,
    p99: f64,
    p999: f64,
    wrong_way: f64,
    local: f64,
) -> (f64, String) {
    let margin = ((p99 - P99_K).abs() / P99_K)
        .min((p999 - P999_K).abs() / P999_K)
        .min((wrong_way - WRONG_WAY_MAX).abs() / WRONG_WAY_MAX);
    let mut value = (margin / MARGIN).min(1.0);
    let mut doubt = "it is close to the limit".to_string();
    if result.mesh_kind == "scan" && value > 0.7 {
        value = 0.7;
        doubt = "the mesh is noisy".into();
    } else if result.wrong_way_points > WRONG_WAY_MAX && wrong_way < WRONG_WAY_MAX && value > 0.4 {
        value = 0.4;
        doubt = "some spots face another way than the mesh, but only scattered ones".into();
    }
    if local > LOCAL_K && value > 0.4 {
        value = 0.4;
        doubt = "one small spot is further from the mesh than the rest".into();
    }
    (value, doubt)
}

fn summary(result: &Comparison, tolerance: f64, wrong_way: f64) -> String {
    let mut out = format!(
        "{:.1}% of the surface is within {:.2} mm of the mesh; largest gap {:.3} mm",
        100.0 * result.within2,
        2.0 * tolerance,
        result.worst_distance
    );
    if wrong_way > WRONG_WAY_MAX {
        out.push_str(if wrong_way > 0.5 {
            "; more than half of it faces the wrong way, so the shape is inside out"
        } else {
            "; some of it faces another way than the mesh (dents, wrinkles or flipped faces)"
        });
    }
    out
}

fn weighted_percentile(values: &[f64], weights: &[f64], q: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut order: Vec<usize> = (0..values.len()).collect();
    order.sort_by(|&a, &b| values[a].total_cmp(&values[b]));
    let total: f64 = order.iter().map(|&index| weights[index].max(0.0)).sum();
    if total <= 0.0 {
        let sorted: Vec<f64> = {
            let mut sorted = values.to_vec();
            sort(&mut sorted);
            sorted
        };
        return percentile(&sorted, q);
    }
    let target = total * q / 100.0;
    let mut running = 0.0;
    for &index in &order {
        running += weights[index].max(0.0);
        if running >= target {
            return values[index];
        }
    }
    *values.last().unwrap_or(&0.0)
}

fn percentile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let position = (sorted.len() - 1) as f64 * q / 100.0;
    let low = position.floor() as usize;
    let high = position.ceil() as usize;
    let weight = position - low as f64;
    sorted[low] * (1.0 - weight) + sorted[high] * weight
}

fn mean_within(values: &[f64], limit: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.iter().filter(|&&value| value <= limit).count() as f64 / values.len() as f64
}

fn mean_bool(values: &[bool]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.iter().filter(|&&value| value).count() as f64 / values.len() as f64
}

fn max_index(values: &[f64]) -> usize {
    let mut best = 0usize;
    for (index, &value) in values.iter().enumerate() {
        if value > values[best] {
            best = index;
        }
    }
    best
}

fn sort(values: &mut [f64]) {
    values.sort_by(f64::total_cmp);
}

fn edges_of(triangle: [u32; 3]) -> [(u32, u32); 3] {
    let mut edges = [
        (triangle[0], triangle[1]),
        (triangle[1], triangle[2]),
        (triangle[2], triangle[0]),
    ];
    for edge in &mut edges {
        if edge.0 > edge.1 {
            *edge = (edge.1, edge.0);
        }
    }
    edges
}

fn angle_rad(a: [f64; 3], b: [f64; 3]) -> f64 {
    dot(a, b).clamp(-1.0, 1.0).acos()
}

fn angle_deg(a: [f64; 3], b: [f64; 3]) -> f64 {
    angle_rad(a, b) * DEG
}

fn point_array(point: Point) -> [f64; 3] {
    [point.x, point.y, point.z]
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: [f64; 3], factor: f64) -> [f64; 3] {
    [a[0] * factor, a[1] * factor, a[2] * factor]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn norm(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}

fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    norm(sub(a, b))
}

/// Deterministic SplitMix64; no dependency and the same sequence in native
/// and Wasm.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ogeom::algo::{Built, make_box, make_cylinder, make_sphere, solid_from_mesh};
    use ogeom::math::{Direction, Frame, Point};

    fn tol() -> Tolerances {
        Tolerances::millimetres()
    }

    fn model(build: impl FnOnce(&mut ogeom::topo::Model) -> Built) -> (Document, Shape) {
        let mut document = Document::new();
        let built = build(document.model_mut());
        (document, built.shape)
    }

    fn mesh_of(document: &Document, shape: &Shape) -> Triangulation {
        ogeom::mesh::triangulate(document.model(), shape, Deflection::default(), tol()).unwrap()
    }

    fn judge_shape(document: &Document, shape: &Shape, mesh: &Triangulation) -> Verdict {
        let diagonal = diagonal(&mesh.positions);
        let tolerance = 5e-4 * diagonal * 0.98;
        judge(
            document,
            shape,
            mesh,
            tolerance,
            diagonal * 1e-6,
            JudgeOptions::default(),
        )
    }

    #[test]
    fn exact_box_follows_its_mesh() {
        let (document, shape) =
            model(|model| make_box(model, Frame::WORLD, (40.0, 30.0, 20.0), tol()).unwrap());
        let mesh = mesh_of(&document, &shape);
        let verdict = judge_shape(&document, &shape, &mesh);
        assert!(verdict.ok, "{verdict:?}");
        assert_eq!(verdict.mesh_kind, "clean");
        assert!(verdict.within > 0.999, "{verdict:?}");
        assert!(verdict.certainty > 0.9, "{verdict:?}");
    }

    #[test]
    fn exact_cylinder_and_sphere_follow_their_meshes() {
        for (document, shape) in [
            model(|model| make_cylinder(model, Frame::WORLD, 10.0, 20.0, tol()).unwrap()),
            model(|model| make_sphere(model, Frame::WORLD, 10.0, tol()).unwrap()),
        ] {
            let mesh = mesh_of(&document, &shape);
            let verdict = judge_shape(&document, &shape, &mesh);
            assert!(verdict.ok, "{verdict:?}");
        }
    }

    #[test]
    fn noisy_sphere_is_judged_as_a_scan() {
        let (document, shape) =
            model(|model| make_sphere(model, Frame::WORLD, 10.0, tol()).unwrap());
        let mut mesh = mesh_of(&document, &shape);
        for (index, point) in mesh.positions.iter_mut().enumerate() {
            let wobble = 0.08 * (index as f64 * 1.618).sin();
            point.x += wobble;
            point.y -= wobble * 0.5;
        }
        let verdict = judge_shape(&document, &shape, &mesh);
        assert_eq!(verdict.mesh_kind, "scan", "{verdict:?}");
    }

    #[test]
    fn a_coarse_cylinder_is_judged_by_its_faceting() {
        let (document, shape) =
            model(|model| make_cylinder(model, Frame::WORLD, 10.0, 20.0, tol()).unwrap());
        let mesh = mesh_of(&document, &shape);
        let verdict = judge_shape(&document, &shape, &mesh);
        assert_eq!(verdict.mesh_kind, "coarse", "{verdict:?}");
        assert!(verdict.ok, "{verdict:?}");
    }

    #[test]
    fn displaced_mesh_fails() {
        let (document, shape) =
            model(|model| make_box(model, Frame::WORLD, (40.0, 30.0, 20.0), tol()).unwrap());
        let mut mesh = mesh_of(&document, &shape);
        mesh.positions[0].x += 0.5;
        let verdict = judge_shape(&document, &shape, &mesh);
        assert!(!verdict.ok, "{verdict:?}");
        assert!(verdict.max > 0.1, "{verdict:?}");
    }

    #[test]
    fn recognised_box_matches_its_mesh() {
        let (document, shape) =
            model(|model| make_box(model, Frame::WORLD, (40.0, 30.0, 20.0), tol()).unwrap());
        let mesh = mesh_of(&document, &shape);
        let mut out_document = Document::new();
        let out = solid_from_mesh(
            out_document.model_mut(),
            &mesh,
            &ogeom::algo::MeshSolidOptions::default(),
            tol(),
        )
        .unwrap();
        let verdict = judge_shape(&out_document, &out.shape, &mesh);
        assert!(verdict.ok, "{verdict:?}");
    }

    #[test]
    fn a_hollow_box_is_judged_with_its_cavity_inward() {
        let (outer_document, outer_shape) =
            model(|model| make_box(model, Frame::WORLD, (40.0, 40.0, 40.0), tol()).unwrap());
        let (inner_document, inner_shape) = model(|model| {
            let frame = Frame::new(
                Point::new(10.0, 10.0, 10.0),
                Direction::Z,
                Direction::X,
                tol(),
            )
            .unwrap();
            make_box(model, frame, (20.0, 20.0, 20.0), tol()).unwrap()
        });
        let mut mesh = mesh_of(&outer_document, &outer_shape);
        let inner = mesh_of(&inner_document, &inner_shape);
        let offset = mesh.positions.len() as u32;
        mesh.positions.extend(inner.positions.iter().copied());
        for triangle in &inner.triangles {
            let [a, b, c] = triangle.map(|index| index + offset);
            // A cavity's wall faces into the cavity: the inner shell's
            // signed volume is negative while the outer's is positive.
            mesh.triangles.push([a, c, b]);
        }
        let mut out_document = Document::new();
        let out = solid_from_mesh(
            out_document.model_mut(),
            &mesh,
            &ogeom::algo::MeshSolidOptions::default(),
            tol(),
        )
        .unwrap();
        assert!(out.closed, "{:?}", out.report);
        assert_eq!(out.report.faces, 12, "{:?}", out.report);
        let volume = ogeom::algo::volume_properties(
            out_document.model(),
            &out.shape,
            Deflection::default(),
            tol(),
        )
        .unwrap()
        .mass;
        assert!((volume - (64_000.0 - 8_000.0)).abs() < 1.0, "{volume}");
        let verdict = judge_shape(&out_document, &out.shape, &mesh);
        assert!(verdict.ok, "{verdict:?}");
        assert_eq!(verdict.wrong_way, 0.0, "{verdict:?}");
    }
}
