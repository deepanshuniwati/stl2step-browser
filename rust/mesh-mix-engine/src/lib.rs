#![recursion_limit = "256"]

//! Browser-native STL to STEP engine.
//!
//! The geometry kernel is `ogeom`, a pure-Rust B-rep kernel. Its
//! `solid_from_mesh` recognises planes, cylinders, cones, spheres, tori,
//! sweeps and fitted B-spline patches, the reverse-engineering step this
//! browser build needs.

pub mod fidelity;
mod guarded_facets;
mod repair;
mod shapes;
mod stl_bounds;

// A STEP is judged against the same repaired and oriented mesh the converter
// recognised its surfaces in, and that a cavity's inner wall faces into the
// cavity. Both are useful to the test tools as well.
pub use repair::{RepairReport, orient as orient_mesh, repair as repair_mesh};

use fidelity::{JudgeOptions, Verdict, box_like, judge};
use ogeom::algo::{
    MeshRegions, MeshSolid, MeshSolidOptions, MeshSolidReport, make_sphere, solid_from_mesh,
    volume_properties,
};
use ogeom::core::Tolerances;
use ogeom::doc::Document;
use ogeom::geom::SurfaceGeometry;
use ogeom::io::{StepImport, stl};
use ogeom::math::{Direction, Frame, Point};
use ogeom::mesh::{Deflection, Target, simplify};
use ogeom::topo::{ShapeType, Triangulation, explore_unique};
use wasm_bindgen::prelude::*;
use web_time::Instant;

#[derive(Default)]
struct Timings {
    read_ms: f64,
    simplify_ms: f64,
    recognize_ms: f64,
    repair_ms: f64,
    volume_ms: f64,
    judge_ms: f64,
    blend_ms: f64,
    fallback_ms: f64,
    faces_ms: f64,
    write_ms: f64,
    readback_ms: f64,
    bounds_ms: f64,
    total_ms: f64,
}

fn elapsed_ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

fn build_document(
    mesh: &Triangulation,
    options: &MeshSolidOptions,
    tol: Tolerances,
) -> Result<(Document, MeshSolid), String> {
    let mut document = Document::new();
    let out = solid_from_mesh(document.model_mut(), mesh, options, tol)
        .map_err(|error| format!("Mesh reconstruction failed: {error}"))?;
    Ok((document, out))
}

#[derive(Debug, Clone, Copy)]
struct SphereHint {
    center: [f64; 3],
    radius: f64,
}

fn parse_sphere_hint(text: &str) -> Option<SphereHint> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    if value.get("kind")?.as_str()? != "sphere" {
        return None;
    }
    let center = value.get("center")?.as_array()?;
    if center.len() != 3 {
        return None;
    }
    let center = [
        center[0].as_f64()?,
        center[1].as_f64()?,
        center[2].as_f64()?,
    ];
    let radius = value.get("radius")?.as_f64()?;
    if !radius.is_finite() || radius <= 0.0 {
        return None;
    }
    Some(SphereHint { center, radius })
}

/// Build an exact sphere when the browser's GPU preflight says the mesh is
/// one. The engine verifies every vertex and the closedness itself; the hint
/// only chooses which reconstruction to try first.
fn sphere_from_hint(
    mesh: &Triangulation,
    hint: SphereHint,
    tol: Tolerances,
) -> Option<(Document, MeshSolid)> {
    if !mesh.is_closed() || mesh.volume() <= 0.0 {
        return None;
    }
    let center = Point::new(hint.center[0], hint.center[1], hint.center[2]);
    let tolerance = (hint.radius * 1e-3).max(1e-6);
    if mesh
        .positions
        .iter()
        .any(|point| (point.distance(center) - hint.radius).abs() > tolerance)
    {
        return None;
    }
    let frame = Frame::new(center, Direction::Z, Direction::X, tol).ok()?;
    let mut document = Document::new();
    let built = make_sphere(document.model_mut(), frame, hint.radius, tol).ok()?;
    let report = MeshSolidReport {
        triangles: mesh.triangles.len(),
        faces: 1,
        curved_faces: 1,
        shells: 1,
        ..MeshSolidReport::default()
    };
    Some((
        document,
        MeshSolid {
            shape: built.shape,
            closed: true,
            coplanar_distance: 0.0,
            report,
        },
    ))
}

fn mesh_spans(mesh: &Triangulation) -> [f64; 3] {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for point in &mesh.positions {
        for (axis, value) in [point.x, point.y, point.z].into_iter().enumerate() {
            lo[axis] = lo[axis].min(value);
            hi[axis] = hi[axis].max(value);
        }
    }
    std::array::from_fn(|axis| hi[axis] - lo[axis])
}

fn diagonal(mesh: &Triangulation) -> f64 {
    mesh_spans(mesh)
        .iter()
        .map(|span| span.powi(2))
        .sum::<f64>()
        .sqrt()
}

/// Dense closed meshes use bounded faceting if exact recognition is unavailable.
const DENSE_TRIANGLES: usize = 500_000;
/// Keep faceted STEP construction and read-back within a browser-sized budget.
const MAX_FACET_TRIANGLES: usize = 48_000;

/// A mesh whose triangles fall into more than this many components when
/// joined only across edges sharper than about a degree is a candidate for
/// the many-region shortcut below; the recognizer's own region count must
/// also exceed `MANY_REGION_REGIONS` before the shortcut fires. Thread
/// helicoids are the motivating case: 17,864 triangles in ~8,500 sharp-edge
/// components take minutes to build as analytic faces in the browser, while
/// the exact faceted build is near-instant and passes the same judge.
const MANY_REGION_COMPONENTS: usize = 4_000;
const MANY_REGION_REGIONS: usize = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MeshTopology {
    shells: usize,
    handles: i64,
}

fn root(parents: &mut [usize], mut index: usize) -> usize {
    while parents[index] != index {
        parents[index] = parents[parents[index]];
        index = parents[index];
    }
    index
}

/// Traverse paired, oppositely directed edges. Their face adjacency gives
/// shell count even when two shells share a vertex. In that case the mesh
/// has a pinched vertex and is not eligible for closed-manifold faceting.
fn closed_topology(mesh: &Triangulation) -> Option<MeshTopology> {
    if mesh.triangles.is_empty() {
        return None;
    }
    let mut edges = Vec::with_capacity(mesh.triangles.len() * 3);
    for (face, triangle) in mesh.triangles.iter().enumerate() {
        for (a, b) in [
            (triangle[0], triangle[1]),
            (triangle[1], triangle[2]),
            (triangle[2], triangle[0]),
        ] {
            if a == b {
                return None;
            }
            let key = (u64::from(a.min(b)) << 32) | u64::from(a.max(b));
            edges.push((key, 2 * face + usize::from(a > b)));
        }
    }
    edges.sort_unstable();
    let mut parents: Vec<_> = (0..mesh.triangles.len()).collect();
    let mut shells = parents.len();
    let mut previous = None;
    for pair in edges.chunks(2) {
        let [(key, a), (next, b)] = pair else {
            return None;
        };
        if key != next || previous == Some(*key) || (a ^ b) & 1 == 0 {
            return None;
        }
        previous = Some(*key);
        let left = root(&mut parents, a / 2);
        let right = root(&mut parents, b / 2);
        if left != right {
            parents[left.max(right)] = left.min(right);
            shells -= 1;
        }
    }
    let mut vertex_shell = vec![usize::MAX; mesh.positions.len()];
    for (face, triangle) in mesh.triangles.iter().enumerate() {
        let shell = root(&mut parents, face);
        for &index in triangle {
            let seen = &mut vertex_shell[index as usize];
            if *seen != usize::MAX && *seen != shell {
                return None;
            }
            *seen = shell;
        }
    }
    let vertices = vertex_shell
        .iter()
        .filter(|&&shell| shell != usize::MAX)
        .count();
    let euler = vertices as i64 - (edges.len() / 2) as i64 + mesh.triangles.len() as i64;
    let twice_handles = 2 * shells as i64 - euler;
    (twice_handles >= 0 && twice_handles % 2 == 0).then_some(MeshTopology {
        shells,
        handles: twice_handles / 2,
    })
}

/// Connected components of triangles joined across edges whose dihedral
/// angle is at most about one degree, or `None` when the mesh is not a
/// closed edge-manifold. This is a cheap over-approximation of the
/// recognizer's region count: curved strips split into many components
/// here (each tessellation facet its own plane), so callers must confirm
/// with `MeshRegions::find` before acting on the count.
fn sharp_edge_components(mesh: &Triangulation) -> Option<usize> {
    const COS_ONE_DEGREE: f64 = 0.999_847_695_156_391_3;
    let mut normals: Vec<[f64; 3]> = Vec::with_capacity(mesh.triangles.len());
    for triangle in &mesh.triangles {
        let [a, b, c] = triangle.map(|index| mesh.positions[index as usize]);
        let u = [b.x - a.x, b.y - a.y, b.z - a.z];
        let v = [c.x - a.x, c.y - a.y, c.z - a.z];
        let cross = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        let length = cross.iter().map(|value| value * value).sum::<f64>().sqrt();
        normals.push(if length > 0.0 && length.is_finite() {
            cross.map(|value| value / length)
        } else {
            [0.0; 3]
        });
    }
    let mut edges = Vec::with_capacity(mesh.triangles.len() * 3);
    for (face, triangle) in mesh.triangles.iter().enumerate() {
        for step in 0..3 {
            let a = triangle[step];
            let b = triangle[(step + 1) % 3];
            if a == b {
                return None;
            }
            let key = (u64::from(a.min(b)) << 32) | u64::from(a.max(b));
            edges.push((key, face));
        }
    }
    edges.sort_unstable();
    let mut parents: Vec<usize> = (0..mesh.triangles.len()).collect();
    for pair in edges.chunks(2) {
        let [(key, left), (next, right)] = pair else {
            return None;
        };
        if key != next {
            return None;
        }
        let dot: f64 = normals[*left]
            .iter()
            .zip(&normals[*right])
            .map(|(x, y)| x * y)
            .sum();
        if dot >= COS_ONE_DEGREE {
            let left_root = root(&mut parents, *left);
            let right_root = root(&mut parents, *right);
            if left_root != right_root {
                parents[left_root.max(right_root)] = left_root.min(right_root);
            }
        }
    }
    Some(
        (0..mesh.triangles.len())
            .filter(|&index| root(&mut parents, index) == index)
            .count(),
    )
}

/// Accept a planar candidate only if its tessellated boundary has the
/// same shell count, handles and volume as the original mesh.
fn planar_topology_matches(
    document: &Document,
    solid: &MeshSolid,
    source: &Triangulation,
    topology: MeshTopology,
    tol: Tolerances,
) -> bool {
    if !solid.closed
        || solid.report.shells != 1
        || solid.report.faces > 64
        || !solid.report.fallbacks.is_empty()
    {
        return false;
    }
    let Ok(tessellated) =
        ogeom::mesh::triangulate(document.model(), &solid.shape, Deflection::default(), tol)
    else {
        return false;
    };
    let surface = tessellated.welded(tol);
    let volume = source.volume().abs();
    volume > 0.0
        && (surface.volume().abs() - volume).abs() <= volume * 1e-4
        && closed_topology(&surface) == Some(topology)
}

fn faceted_options(mut options: MeshSolidOptions, weld: f64) -> MeshSolidOptions {
    options.recognize = false;
    options.sweeps = false;
    options.patches = false;
    options.weld = Some(weld);
    options
}

fn write_checked_step(
    document: &mut Document,
    out: &MeshSolid,
    tol: Tolerances,
    progress: &mut dyn FnMut(&str),
    timings: &mut Timings,
) -> Result<(String, StepImport), String> {
    progress("writing STEP");
    let stage = Instant::now();
    document.add_part("STL2STEP Browser", out.shape.clone());
    let text = ogeom::io::write_step(document, tol);
    timings.write_ms += elapsed_ms(stage);
    let text = text.map_err(|error| format!("STEP export failed: {error}"))?;

    progress("checking STEP");
    let stage = Instant::now();
    let read = ogeom::io::read_step(&text, tol);
    timings.readback_ms += elapsed_ms(stage);
    let read = read.map_err(|error| format!("STEP read-back failed: {error}"))?;
    if read.solids.is_empty() {
        return Err("The STEP read-back found no solid.".into());
    }
    Ok((text, read))
}

/// Convert a binary or ASCII STL to STEP.
///
/// Returns the STEP bytes and a small JSON report. The caller must treat the
/// report as untrusted text; it is generated here, not read from the file.
pub fn convert_stl_bytes(bytes: &[u8]) -> Result<(Vec<u8>, String), String> {
    convert_stl_bytes_with_progress_hint(bytes, "", &mut |_| {})
}

/// Convert STL bytes with the in-engine dense mesh reducer enabled, for
/// native benchmarks and tests of the opt-in browser path.
pub fn convert_stl_bytes_with_meshoptimizer(bytes: &[u8]) -> Result<(Vec<u8>, String), String> {
    convert_scaled_stl(bytes, "", 1.0, &mut |_| {}, None, true)
}

/// Convert STL bytes, reporting each long stage to the caller.
pub fn convert_stl_bytes_with_progress(
    bytes: &[u8],
    progress: &mut dyn FnMut(&str),
) -> Result<(Vec<u8>, String), String> {
    convert_stl_bytes_with_progress_hint(bytes, "", progress)
}

/// Convert STL bytes with an optional JSON shape hint from the WebGPU
/// preflight. The hint is only a first choice; the engine verifies it.
pub fn convert_stl_bytes_with_progress_hint(
    bytes: &[u8],
    hint_json: &str,
    progress: &mut dyn FnMut(&str),
) -> Result<(Vec<u8>, String), String> {
    convert_without_optimizer(bytes, hint_json, 1.0, progress, None)
}

fn convert_without_optimizer(
    bytes: &[u8],
    hint: &str,
    scale: f64,
    progress: &mut dyn FnMut(&str),
    preview: Option<&mut Vec<f32>>,
) -> Result<(Vec<u8>, String), String> {
    convert_scaled_stl(bytes, hint, scale, progress, preview, false)
}

fn convert_scaled_stl(
    bytes: &[u8],
    hint_json: &str,
    mm_per_unit: f64,
    progress: &mut dyn FnMut(&str),
    preview: Option<&mut Vec<f32>>,
    use_meshoptimizer: bool,
) -> Result<(Vec<u8>, String), String> {
    let total_start = Instant::now();
    let mut timings = Timings::default();
    let tol = Tolerances::millimetres();
    progress("reading STL");
    let stage = Instant::now();
    // The reader welds in source units. Reconstruction and STEP output use mm.
    let input_tol = Tolerances::with_scale(mm_per_unit).map_err(|error| error.to_string())?;
    let stl_mesh = stl::read_with_quantum(bytes, input_tol).map_err(|error| error.to_string())?;
    timings.read_ms = elapsed_ms(stage);
    let mut mesh = stl_mesh.mesh;
    if mesh.triangles.is_empty() {
        return Err("The STL has no triangles.".into());
    }

    if mm_per_unit != 1.0 {
        for point in &mut mesh.positions {
            *point = Point::new(
                point.x * mm_per_unit,
                point.y * mm_per_unit,
                point.z * mm_per_unit,
            );
        }
    }
    let quantum = stl_mesh.quantum * mm_per_unit;
    let original_diagonal = diagonal(&mesh);
    let original_triangles = mesh.triangles.len();
    // The encoding quantum says how far a writer could have moved a vertex,
    // but a coarse ASCII file printed in whole millimetres must not make the
    // weld swallow real sub-millimetre features. Cap it at a small share of
    // the part, and keep a floor so a tiny model still welds its duplicates.
    let weld = (quantum * 2.0)
        .min(original_diagonal * 1e-4)
        .max(original_diagonal * 1e-6)
        .max(1e-9);
    let mut options = MeshSolidOptions::default();
    options.quantum = Some(quantum);

    let judge_tolerance = 5e-4 * original_diagonal * 0.98;
    let dense_topology = if original_triangles >= DENSE_TRIANGLES {
        progress("checking mesh complexity");
        closed_topology(&mesh)
    } else {
        None
    };
    let try_exact =
        dense_topology.is_none_or(|topology| topology.shells == 1 && topology.handles < 2);
    let mut repair_report: Option<repair::RepairReport> = None;

    // The browser's GPU preflight may have recognized a sphere. The engine
    // verifies the hint against the mesh before using it; a wrong hint just
    // falls through to normal reconstruction.
    let mut fast_path: Option<&'static str> = None;
    let mut hinted = if !try_exact {
        None
    } else if let Some(mut hint) = parse_sphere_hint(hint_json) {
        hint.center = hint.center.map(|coordinate| coordinate * mm_per_unit);
        hint.radius *= mm_per_unit;
        progress("checking shape hint");
        let stage = Instant::now();
        let pair = sphere_from_hint(&mesh, hint, tol);
        timings.recognize_ms += elapsed_ms(stage);
        if pair.is_some() {
            fast_path = Some("sphere");
        }
        pair
    } else {
        None
    };

    if try_exact && hinted.is_none() {
        progress("checking primitives");
        let stage = Instant::now();
        let found = if dense_topology.is_some() {
            shapes::try_build_dense(&mesh, tol)
        } else {
            shapes::try_build(&mesh, tol)
        };
        // Failed detectors are real recognition work; count them even when
        // they fall through to planar merging or faceting.
        timings.recognize_ms += elapsed_ms(stage);
        if let Some((kind, document, out)) = found {
            fast_path = Some(kind);
            hinted = Some((document, out));
        }
    }

    let mut verified_candidate = None;
    if fast_path == Some("spline_revolution")
        && let Some((document, out)) = &hinted
    {
        progress("checking spline revolution against the mesh");
        let stage = Instant::now();
        let verdict = judge(
            document,
            &out.shape,
            &mesh,
            judge_tolerance,
            weld,
            JudgeOptions {
                clean: false,
                points: None,
                recheck: true,
            },
        );
        timings.judge_ms += elapsed_ms(stage);
        if verdict.fit_ok && verdict.ok {
            verified_candidate = Some(verdict);
        } else {
            fast_path = None;
            hinted = None;
        }
    }

    // Merge planar regions before paying for edge collapses. Keep a separate
    // checked candidate so curved or ambiguous meshes still use the existing route.
    if let Some(topology) =
        dense_topology.filter(|topology| topology.shells == 1 && hinted.is_none())
    {
        let plane_distance = (2.0 * quantum)
            .min(original_diagonal * 1e-6)
            .max(tol.confusion());
        if shapes::planar::has_few_support_planes(&mesh, plane_distance) {
            progress("merging coplanar faces");
            let stage = Instant::now();
            let planar = MeshSolidOptions {
                recognize: false,
                sweeps: false,
                patches: false,
                coplanar_angle: 1e-3,
                coplanar_distance: Some(plane_distance),
                ..options
            };
            if let Ok((document, out)) = build_document(&mesh, &planar, tol)
                && planar_topology_matches(&document, &out, &mesh, topology, tol)
            {
                timings.recognize_ms += elapsed_ms(stage);
                progress("checking planar result against the mesh");
                let stage = Instant::now();
                let verdict = judge(
                    &document,
                    &out.shape,
                    &mesh,
                    judge_tolerance,
                    weld,
                    JudgeOptions {
                        clean: false,
                        points: None,
                        recheck: true,
                    },
                );
                timings.judge_ms += elapsed_ms(stage);
                if verdict.fit_ok && verdict.ok {
                    fast_path = Some("planar");
                    verified_candidate = Some(verdict);
                    hinted = Some((document, out));
                }
            }
        }
    }

    // For browser-sized faceted STEP, bound the local collapse error first.
    // A hard output ceiling prevents a detail-heavy scan from creating a
    // second huge workload in STEP construction and independent read-back.
    let mut judge_mesh = None;
    let mut decimation = None;
    let mut optimized_step = None;
    let mut meshoptimizer_status = None;
    let mut meshoptimizer_error = None;
    let mut meshoptimizer_ms = None;
    let decimation_budget = judge_tolerance;
    if let Some(topology) = dense_topology.filter(|_| hinted.is_none()) {
        progress("simplifying dense mesh");
        let optimized = if use_meshoptimizer && topology.shells == 1 {
            let mut optimized = None;
            let mut attempts_ms = 0.0;
            for error_scale in guarded_facets::ERROR_SCALES {
                let attempt = Instant::now();
                let candidate =
                    guarded_facets::reduce(&mesh, topology, decimation_budget, error_scale);
                timings.simplify_ms += elapsed_ms(attempt);
                let result = candidate.and_then(|(reduced, error)| {
                    guarded_facets::verify(
                        reduced,
                        &mesh,
                        topology,
                        error,
                        decimation_budget,
                        weld,
                        options,
                        tol,
                        progress,
                        &mut timings,
                    )
                });
                attempts_ms += elapsed_ms(attempt);
                match result {
                    Ok(candidate) => {
                        meshoptimizer_status = Some("accepted");
                        optimized = Some(candidate);
                        break;
                    }
                    Err(reason) => {
                        meshoptimizer_status = Some(reason);
                        progress("simplifying dense mesh");
                    }
                }
            }
            meshoptimizer_ms = Some(attempts_ms);
            optimized
        } else {
            None
        };
        let reduced = if let Some(candidate) = optimized {
            decimation = Some((candidate.mesh.triangles.len(), None, None));
            meshoptimizer_error = Some(candidate.estimated_error);
            verified_candidate = Some(candidate.verdict);
            hinted = Some((candidate.document, candidate.solid));
            optimized_step = Some((candidate.text, candidate.read, candidate.tessellated));
            candidate.mesh
        } else {
            let stage = Instant::now();
            let reduced = simplify(&mesh, Target::Error(decimation_budget), tol)
                .map_err(|error| format!("Dense mesh simplification failed: {error}"))?;
            let count = reduced.mesh.triangles.len();
            if count > MAX_FACET_TRIANGLES {
                return Err(format!(
                    "Preserving detail within {decimation_budget:.4} mm would leave {count} triangles.                  The faceted STEP limit is {MAX_FACET_TRIANGLES} triangles. Try a smaller section of the model."
                ));
            }
            if closed_topology(&reduced.mesh) != Some(topology) {
                return Err("Simplification changed the number of shells or through-holes. No STEP was exported.".into());
            }
            timings.simplify_ms += elapsed_ms(stage);
            decimation = Some((count, Some(reduced.error), Some(reduced.target_met)));
            reduced.mesh
        };
        judge_mesh = Some(mesh);
        mesh = reduced;
    }
    let simplified_faceted = decimation.is_some();
    let mut method = "cad";
    let mut blend_first_used = false;
    let mut fallback: Option<&'static str> = if simplified_faceted {
        Some("faceted")
    } else {
        None
    };
    // The measured bracket-like gate lets the blend candidate run before the
    // expensive general recognition. The candidate still has to pass the same
    // judge and stay at or below 100 faces; otherwise the ordinary path runs.
    if !simplified_faceted && hinted.is_none() && shapes::blend::first_gate(&mesh) {
        progress("trying blend patches first");
        let blend_start = Instant::now();
        if let Some((blend_document, blend_solid)) =
            shapes::blend::try_build(&mesh, tol, options.quantum, Some(weld))
        {
            let blend_judge_start = Instant::now();
            let candidate = judge(
                &blend_document,
                &blend_solid.shape,
                &mesh,
                judge_tolerance,
                weld,
                JudgeOptions {
                    clean: false,
                    points: None,
                    recheck: true,
                },
            );
            timings.judge_ms = elapsed_ms(blend_judge_start);
            if candidate.fit_ok && candidate.ok && blend_solid.report.faces <= 100 {
                hinted = Some((blend_document, blend_solid));
                verified_candidate = Some(candidate);
                blend_first_used = true;
                method = "blend";
            }
        }
        timings.blend_ms = elapsed_ms(blend_start);
    }

    let mut sharp_components_report: Option<usize> = None;
    let mut mesh_region_count: Option<usize> = None;

    // Fast path first. Only a shape that is open or cannot be recognised is
    // handed to the repair pipeline.
    let (mut document, mut out) = if simplified_faceted {
        method = "faceted";
        if let Some(pair) = hinted {
            pair
        } else {
            progress("building faceted result");
            let stage = Instant::now();
            let pair = build_document(&mesh, &faceted_options(options, weld), tol)?;
            timings.fallback_ms += elapsed_ms(stage);
            pair
        }
    } else if let Some(pair) = hinted {
        pair
    } else {
        progress("recognising surfaces");
        let stage = Instant::now();
        // Many-region meshes (thread helicoids tessellated into thousands
        // of tiny facets) make general recognition spend minutes building
        // thousands of tiny faces. A cheap sharp-edge component count
        // screens for that shape; the recognizer's own region count under
        // conversion options confirms it. Only then take the exact faceted
        // build, which the judge below still verifies against the mesh.
        let many_regions = if mesh.triangles.len() > MANY_REGION_REGIONS {
            match sharp_edge_components(&mesh) {
                Some(components) => {
                    sharp_components_report = Some(components);
                    if components > MANY_REGION_COMPONENTS {
                        match MeshRegions::find(&mesh, &options, tol) {
                            Ok(found) => {
                                mesh_region_count = Some(found.regions().len());
                                found.regions().len() > MANY_REGION_REGIONS
                            }
                            Err(_) => false,
                        }
                    } else {
                        false
                    }
                }
                None => false,
            }
        } else {
            false
        };
        if many_regions {
            progress("building faceted result");
            let mut faceted = options;
            faceted.recognize = false;
            faceted.sweeps = false;
            faceted.patches = false;
            faceted.weld = Some(weld);
            let faceted_stage = Instant::now();
            let pair = build_document(&mesh, &faceted, tol)?;
            timings.fallback_ms = elapsed_ms(faceted_stage);
            timings.recognize_ms += elapsed_ms(stage);
            method = "faceted";
            fallback = Some("faceted");
            pair
        } else {
            let first = build_document(&mesh, &options, tol);
            timings.recognize_ms += elapsed_ms(stage);
            match first {
                Ok(pair) if pair.1.closed => pair,
                first => {
                    progress("repairing mesh");
                    let stage = Instant::now();
                    let (repaired, report) = repair::repair(&mesh, weld, original_diagonal, tol);
                    timings.repair_ms = elapsed_ms(stage);
                    if !report.closed {
                        let first_error = first.err().unwrap_or_else(|| {
                            "the mesh is open and the repair could not close it".to_string()
                        });
                        return Err(format!(
                            "{first_error}. Repair left {} open edge(s) and {} non-manifold edge(s); \
                     {} hole(s) could not be filled and {} self-intersection(s) were found.",
                            report.open_edges,
                            report.non_manifold_edges,
                            report.holes_unfilled,
                            report.self_intersections_found
                        ));
                    }
                    mesh = repaired;
                    repair_report = Some(report);
                    progress("recognising surfaces");
                    let stage = Instant::now();
                    let pair = build_document(&mesh, &options, tol).map_err(|error| {
                        format!("{error}. Repair closed the mesh but recognition failed.")
                    })?;
                    timings.recognize_ms += elapsed_ms(stage);
                    if !pair.1.closed {
                        return Err(
                            "The repair closed the mesh, but the recognised solid is still open."
                                .into(),
                        );
                    }
                    (pair.0, pair.1)
                }
            }
        }
    };

    if verified_candidate.is_none() {
        progress("checking result against the mesh");
    }
    let judge_start = Instant::now();
    let judge_target = judge_mesh.as_ref().unwrap_or(&mesh);
    let dense_box =
        !blend_first_used && out.report.faces == 6 && box_like(judge_target, judge_tolerance);
    let judge_options = JudgeOptions {
        clean: dense_box,
        points: dense_box.then_some(30_000),
        recheck: !dense_box,
    };
    let reused_judge = verified_candidate.is_some();
    let mut verdict = if let Some(precomputed) = verified_candidate {
        precomputed
    } else if dense_box {
        Verdict::exact_box(judge_tolerance)
    } else {
        judge(
            &document,
            &out.shape,
            judge_target,
            judge_tolerance,
            weld,
            judge_options,
        )
    };
    if !reused_judge {
        timings.judge_ms += elapsed_ms(judge_start);
    }
    // A fillet network can leave hundreds of small planar strips. Try the
    // public region-union + patch candidate when the ordinary result is
    // face-heavy; the candidate must pass the same judge and a close volume
    // check before it replaces anything.
    if !simplified_faceted
        && !blend_first_used
        && verdict.fit_ok
        && out.report.faces > 100
        && out.report.faces <= 1_500
    {
        progress("trying blend patches");
        let blend_start = Instant::now();
        if let Some((blend_document, blend_solid)) =
            shapes::blend::try_build(&mesh, tol, options.quantum, Some(weld))
        {
            let blend_verdict = judge(
                &blend_document,
                &blend_solid.shape,
                judge_target,
                judge_tolerance,
                weld,
                judge_options,
            );
            if blend_verdict.fit_ok
                && blend_verdict.ok
                && blend_solid.report.faces < out.report.faces
            {
                document = blend_document;
                out = blend_solid;
                verdict = blend_verdict;
                method = "blend";
                fast_path = None;
            }
        }
        timings.blend_ms += elapsed_ms(blend_start);
    }
    if !simplified_faceted && !verdict.fit_ok {
        // The CAD result did not follow the mesh. Try the exact faceted
        // build before saving it; this is the native engine's other method
        // for a part whose surfaces could not be recognised. It has many
        // more faces, but it is the mesh's own surface.
        progress("trying exact facets");
        let fallback_start = Instant::now();
        let mut faceted = options;
        faceted.recognize = false;
        faceted.sweeps = false;
        faceted.patches = false;
        if let Ok((faceted_document, faceted_solid)) = build_document(&mesh, &faceted, tol) {
            let second = judge(
                &faceted_document,
                &faceted_solid.shape,
                judge_target,
                judge_tolerance,
                weld,
                judge_options,
            );
            if second.ok {
                document = faceted_document;
                out = faceted_solid;
                verdict = second;
                method = "faceted";
                fallback = Some("faceted");
                fast_path = None;
            }
        }
        timings.fallback_ms = elapsed_ms(fallback_start);
    }
    let shape_hint = fast_path == Some("sphere");

    let mut spans = {
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for point in &mesh.positions {
            for (axis, value) in [point.x, point.y, point.z].into_iter().enumerate() {
                lo[axis] = lo[axis].min(value);
                hi[axis] = hi[axis].max(value);
            }
        }
        [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]]
    };

    let mut planes = 0usize;
    let mut cylinders = 0usize;
    let mut cones = 0usize;
    let mut spheres = 0usize;
    let mut tori = 0usize;
    let mut freeform = 0usize;
    let stage = Instant::now();
    if let Ok(faces) = explore_unique(document.model(), &out.shape, ShapeType::Face) {
        for face in faces {
            let Some(data) = document
                .model()
                .node(&face)
                .and_then(|node| node.data().as_face())
            else {
                continue;
            };
            match document.model().geometry().surface(data.surface) {
                Some(SurfaceGeometry::Plane(_)) => planes += 1,
                Some(SurfaceGeometry::Cylinder(_)) => cylinders += 1,
                Some(SurfaceGeometry::Cone(_)) => cones += 1,
                Some(SurfaceGeometry::Sphere(_)) => spheres += 1,
                Some(SurfaceGeometry::Torus(_)) => tori += 1,
                Some(_) => freeform += 1,
                None => {}
            }
        }
    }
    timings.faces_ms = elapsed_ms(stage);

    // Reuse the read-back tessellation for mass properties of dense planar
    // facets. Its oriented triangles cover the same planar face regions.
    let use_faceted_volume =
        planes == out.report.faces && (simplified_faceted || method == "faceted");
    let mut measured_volume = None;
    let measure_volume = |document: &Document| {
        volume_properties(document.model(), &out.shape, Deflection::default(), tol)
            .map(|properties| properties.mass)
            .unwrap_or(f64::NAN)
    };
    if !use_faceted_volume {
        progress("measuring volume");
        let stage = Instant::now();
        measured_volume = Some(measure_volume(&document));
        timings.volume_ms = elapsed_ms(stage);
    }

    let (text, read, verified_tessellation) = if let Some((text, read, tessellation)) =
        optimized_step
    {
        (text, read, Some(tessellation))
    } else {
        let (text, read) = write_checked_step(&mut document, &out, tol, progress, &mut timings)?;
        (text, read, None)
    };

    // Bounds of the final trimmed shape: tessellate it and take the vertex
    // extents. `shape_bounds` can report an untrimmed B-spline carrier, which
    // is wrong for a fitted freeform face.
    let stage = Instant::now();
    if let Some(solid) = read.solids.first()
        && let Ok(tessellated) = verified_tessellation.map(Ok).unwrap_or_else(|| {
            ogeom::mesh::triangulate(read.document.model(), solid, Deflection::default(), tol)
        })
    {
        if use_faceted_volume && read.solids.len() == 1 {
            let stage = Instant::now();
            if tessellated.is_closed() {
                let mass = tessellated.volume();
                if mass.is_finite() && mass > 0.0 {
                    measured_volume = Some(mass);
                }
            }
            timings.volume_ms = elapsed_ms(stage);
        }
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for point in &tessellated.positions {
            for (axis, value) in [point.x, point.y, point.z].into_iter().enumerate() {
                lo[axis] = lo[axis].min(value);
                hi[axis] = hi[axis].max(value);
            }
        }
        if hi.iter().all(|value| value.is_finite()) {
            spans = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
            if let Some(preview) = preview
                && read.solids.len() == 1
            {
                let span = spans.into_iter().fold(0.0_f64, f64::max);
                let count = tessellated.triangles.len();
                // Match the lightweight viewer's triangle budget. Normalize
                // before converting to f32 so far-off-origin meshes stay sharp.
                let samples = count.min(2_400);
                if span.is_finite() && span > 0.0 {
                    let center =
                        std::array::from_fn::<_, 3, _>(|axis| lo[axis] + spans[axis] * 0.5);
                    preview.reserve(samples * 9);
                    for index in 0..samples {
                        let sampled_index = (index as u64 * count as u64 / samples as u64) as usize;
                        let triangle = tessellated.triangles[sampled_index];
                        for vertex in triangle {
                            let point = tessellated.positions[vertex as usize];
                            let coordinates = [point.x, point.y, point.z];
                            preview
                                .extend((0..3).map(|axis| {
                                    ((coordinates[axis] - center[axis]) / span) as f32
                                }));
                        }
                    }
                }
            }
        }
    }
    timings.bounds_ms += elapsed_ms(stage);
    if use_faceted_volume {
        timings.bounds_ms = (timings.bounds_ms - timings.volume_ms).max(0.0);
    }
    let volume = measured_volume.unwrap_or_else(|| {
        progress("measuring volume");
        let stage = Instant::now();
        let mass = measure_volume(&document);
        timings.volume_ms += elapsed_ms(stage);
        mass
    });
    timings.total_ms = elapsed_ms(total_start);

    let report = serde_json::json!({
        "triangles": original_triangles,
        "repaired_triangles": mesh.triangles.len(),
        "simplified": simplified_faceted,
        "simplified_triangles": decimation.map(|(triangles, _, _)| triangles),
        "decimation_error": decimation.and_then(|(_, error, _)| error),
        "decimation_budget": simplified_faceted.then_some(decimation_budget),
        "decimation_target_met": decimation.and_then(|(_, _, met)| met),
        "meshoptimizer_status": meshoptimizer_status,
        "meshoptimizer_estimated_error": meshoptimizer_error,
        "meshoptimizer_ms": meshoptimizer_ms,
        "sharp_edge_components": sharp_components_report,
        "mesh_region_count": mesh_region_count,
        "repair": repair_report,
        "judge": verdict,
        "method": method,
        "fallback": fallback,
        "shape_hint": shape_hint,
        "fast_path": fast_path,
        "faces": out.report.faces,
        "curved_faces": out.report.curved_faces,
        "patch_faces": out.report.patch_faces,
        "vertices_welded": out.report.vertices_welded,
        "degenerate_dropped": out.report.degenerate_dropped,
        "duplicates_dropped": out.report.duplicates_dropped,
        "windings_flipped": out.report.windings_flipped,
        "edges_used_once": out.report.edges_used_once,
        "edges_used_more": out.report.edges_used_more,
        "shells": out.report.shells,
        "closed": out.closed,
        "volume": volume,
        "spans": spans,
        "planes": planes,
        "cylinders": cylinders,
        "cones": cones,
        "spheres": spheres,
        "tori": tori,
        "freeform_faces": freeform,
        "coplanar_distance": out.coplanar_distance,
        "fallbacks": out.report.fallbacks.len(),
        "step_solids": read.solids.len(),
        "step_faces": read.faces.len(),
        "timings": {
            "read_ms": timings.read_ms,
            "simplify_ms": timings.simplify_ms,
            "recognize_ms": timings.recognize_ms,
            "repair_ms": timings.repair_ms,
            "volume_ms": timings.volume_ms,
            "judge_ms": timings.judge_ms,
            "blend_ms": timings.blend_ms,
            "fallback_ms": timings.fallback_ms,
            "faces_ms": timings.faces_ms,
            "write_ms": timings.write_ms,
            "readback_ms": timings.readback_ms,
            "bounds_ms": timings.bounds_ms,
            "total_ms": timings.total_ms,
        },
    })
    .to_string();

    Ok((text.into_bytes(), report))
}

/// WASM result. `step` is a `Uint8Array`; `report` is JSON text.
#[wasm_bindgen]
pub struct Conversion {
    step: Vec<u8>,
    report: String,
    preview: Vec<f32>,
}

#[wasm_bindgen]
impl Conversion {
    #[wasm_bindgen(getter)]
    pub fn step(&self) -> Vec<u8> {
        self.step.clone()
    }

    /// Move the STEP bytes out without cloning a potentially multi-megabyte
    /// buffer; the worker uses this before freeing the conversion.
    pub fn take_step(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.step)
    }

    #[wasm_bindgen(getter)]
    pub fn report(&self) -> String {
        self.report.clone()
    }

    pub fn take_preview(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.preview)
    }
}

/// Convert STL bytes to STEP bytes. Errors are user-readable messages.
#[wasm_bindgen]
pub fn convert(bytes: &[u8]) -> Result<Conversion, JsValue> {
    convert_stl_bytes(bytes)
        .map(|(step, report)| Conversion {
            step,
            report,
            preview: Vec::new(),
        })
        .map_err(|error| JsValue::from_str(&error))
}

/// As [`convert`], calling `progress` with a short stage name as work starts.
#[wasm_bindgen]
pub fn convert_with_progress(
    bytes: &[u8],
    progress: js_sys::Function,
) -> Result<Conversion, JsValue> {
    convert_with_progress_and_hint(bytes, progress, "")
}

/// As [`convert_with_progress`], with an optional GPU shape hint.
#[wasm_bindgen]
pub fn convert_with_progress_and_hint(
    bytes: &[u8],
    progress: js_sys::Function,
    hint: &str,
) -> Result<Conversion, JsValue> {
    convert_with_units(bytes, progress, hint, 1.0)
}

/// Read input dimensions for the picker independently of WebGPU.
#[wasm_bindgen]
pub fn stl_dimensions(bytes: &[u8]) -> Result<Vec<f64>, JsValue> {
    stl_bounds::spans(bytes)
        .map(|spans| spans.to_vec())
        .map_err(JsValue::from_str)
}

/// Interpret source coordinates in the chosen units and write a millimetre STEP.
#[wasm_bindgen]
pub fn convert_with_units(
    bytes: &[u8],
    progress: js_sys::Function,
    hint: &str,
    mm_per_unit: f64,
) -> Result<Conversion, JsValue> {
    let mut report = |stage: &str| {
        let _ = progress.call1(&JsValue::NULL, &JsValue::from_str(stage));
    };
    let mut preview = Vec::new();
    convert_without_optimizer(bytes, hint, mm_per_unit, &mut report, Some(&mut preview))
        .map(|(step, report)| Conversion {
            step,
            report,
            preview,
        })
        .map_err(|error| JsValue::from_str(&error))
}

/// Browser worker entry point with the in-engine dense reducer enabled.
/// The reducer is pure Rust (`meshoptimizer-rs`), so this entry point is
/// synchronous like `convert_with_units`; the opt-in flag only selects
/// which reducer a dense candidate attempts first.
#[wasm_bindgen]
pub fn convert_with_meshoptimizer(
    bytes: &[u8],
    progress: js_sys::Function,
    hint: &str,
    mm_per_unit: f64,
) -> Result<Conversion, JsValue> {
    let mut report = |stage: &str| {
        let _ = progress.call1(&JsValue::NULL, &JsValue::from_str(stage));
    };
    let mut preview = Vec::new();
    convert_scaled_stl(
        bytes,
        hint,
        mm_per_unit,
        &mut report,
        Some(&mut preview),
        true,
    )
    .map(|(step, report)| Conversion {
        step,
        report,
        preview,
    })
    .map_err(|error| JsValue::from_str(&error))
}

#[cfg(test)]
mod complexity_tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    fn fixture(relative: &str) -> Triangulation {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../web/tests/fixtures")
            .join(relative);
        let bytes =
            fs::read(&path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        stl::read_with_quantum(&bytes, Tolerances::millimetres())
            .expect("the tracked fixture reads")
            .mesh
    }

    #[test]
    fn closed_topology_counts_shells_and_handles() {
        let mut box_mesh = fixture("output/playwright/box-primitive.stl");
        assert_eq!(
            closed_topology(&box_mesh),
            Some(MeshTopology {
                shells: 1,
                handles: 0
            })
        );
        let torus = fixture("output/playwright/torus-2560.stl");
        assert_eq!(
            closed_topology(&torus),
            Some(MeshTopology {
                shells: 1,
                handles: 1
            })
        );
        let plate = fixture("tests/models/cad_plate_holes.stl");
        assert_eq!(
            closed_topology(&plate),
            Some(MeshTopology {
                shells: 1,
                handles: 5
            })
        );
        let open = fixture("output/playwright/open.stl");
        assert_eq!(closed_topology(&open), None);

        let offset = box_mesh.positions.len() as u32;
        box_mesh.positions.extend(
            box_mesh
                .positions
                .clone()
                .into_iter()
                .map(|p| Point::new(p.x + 100.0, p.y, p.z)),
        );
        box_mesh.triangles.extend(
            box_mesh
                .triangles
                .clone()
                .into_iter()
                .map(|face| face.map(|index| offset + index)),
        );
        assert_eq!(
            closed_topology(&box_mesh),
            Some(MeshTopology {
                shells: 2,
                handles: 0
            })
        );
        box_mesh.triangles[0].swap(1, 2);
        assert_eq!(closed_topology(&box_mesh), None);
    }

    #[test]
    fn sharp_edge_components_count_box_faces_and_reject_open_meshes() {
        let box_mesh = fixture("output/playwright/box-primitive.stl");
        assert_eq!(sharp_edge_components(&box_mesh), Some(6));
        let open_mesh = fixture("output/playwright/open.stl");
        assert_eq!(sharp_edge_components(&open_mesh), None);
    }
}
