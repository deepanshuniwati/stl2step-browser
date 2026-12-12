#![recursion_limit = "256"]

//! Browser-native STL to STEP engine.
//!
//! The geometry kernel is `ogeom`, a pure-Rust B-rep kernel. Its
//! `solid_from_mesh` recognises planes, cylinders, cones, spheres, tori,
//! sweeps and fitted B-spline patches, the reverse-engineering step this
//! browser build needs.

pub mod fidelity;
mod repair;
mod shapes;

// A STEP is judged against the same repaired and oriented mesh the converter
// recognised its surfaces in, and that a cavity's inner wall faces into the
// cavity. Both are useful to the test tools as well.
pub use repair::{RepairReport, orient as orient_mesh, repair as repair_mesh};

use fidelity::{JudgeOptions, Verdict, box_like, judge};
use ogeom::algo::{
    MeshSolid, MeshSolidOptions, MeshSolidReport, make_sphere, solid_from_mesh, volume_properties,
};
use ogeom::core::Tolerances;
use ogeom::doc::Document;
use ogeom::geom::SurfaceGeometry;
use ogeom::io::stl;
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
    if !mesh.is_closed() {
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

/// A closed mesh this large is decimated before general recognition. The
/// general path takes minutes in native code and far longer in the
/// browser's Wasm build. Genus two or more decimates immediately (no
/// single primitive has that genus); genus zero or one first tries the
/// exact detectors whose cost stays flat at this size.
const COMPLEX_MESH_TRIANGLES: usize = 500_000;

/// How many triangles the dense-mesh route keeps. The existing bracket family
/// is about 12k triangles; the decimated mesh is built as facets and judged
/// against the original, so detail lost here is still caught by that judge.
const SIMPLIFIED_TRIANGLES: usize = 12_000;

/// The Euler characteristic of a closed, edge-manifold triangle mesh.
///
/// `None` when the mesh is open or an edge is not shared by exactly two
/// triangles: the count is only exact for a closed manifold.
fn closed_manifold_euler_characteristic(mesh: &Triangulation) -> Option<i64> {
    if !mesh.is_closed() {
        return None;
    }
    let mut edges = Vec::with_capacity(mesh.triangles.len().saturating_mul(3));
    for triangle in &mesh.triangles {
        for step in 0..3 {
            let a = triangle[step];
            let b = triangle[(step + 1) % 3];
            let (low, high) = if a < b { (a, b) } else { (b, a) };
            edges.push((u64::from(low) << 32) | u64::from(high));
        }
    }
    edges.sort_unstable();
    let mut unique = 0_i64;
    let mut index = 0;
    while index < edges.len() {
        let mut next = index + 1;
        while next < edges.len() && edges[next] == edges[index] {
            next += 1;
        }
        if next - index != 2 {
            return None;
        }
        unique += 1;
        index = next;
    }
    Some(mesh.positions.len() as i64 - unique + mesh.triangles.len() as i64)
}

/// The genus of a large closed, edge-manifold mesh of any genus, or `None`
/// when the mesh is below the size floor, open, or non-manifold. The floor
/// is a parameter so the topology check can be tested on small fixtures.
fn closed_dense_genus(mesh: &Triangulation, triangle_floor: usize) -> Option<i64> {
    if mesh.triangles.len() < triangle_floor {
        return None;
    }
    let euler = closed_manifold_euler_characteristic(mesh)?;
    (euler <= 2 && euler % 2 == 0).then(|| (2 - euler) / 2)
}

/// Decimate a dense mesh to the faceted-route target, returning the reduced
/// mesh with its triangle count, measured error and target flag.
fn decimate_for_facets(
    mesh: &Triangulation,
    tol: Tolerances,
) -> Result<(Triangulation, usize, f64, bool), String> {
    let simplified = simplify(mesh, Target::Triangles(SIMPLIFIED_TRIANGLES), tol)
        .map_err(|error| error.to_string())?;
    let count = simplified.mesh.triangles.len();
    Ok((
        simplified.mesh,
        count,
        simplified.error,
        simplified.target_met,
    ))
}

/// Convert a binary or ASCII STL to STEP.
///
/// Returns the STEP bytes and a small JSON report. The caller must treat the
/// report as untrusted text; it is generated here, not read from the file.
pub fn convert_stl_bytes(bytes: &[u8]) -> Result<(Vec<u8>, String), String> {
    convert_stl_bytes_with_progress_hint(bytes, "", &mut |_| {})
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
    convert_scaled_stl(bytes, hint_json, 1.0, progress)
}

fn convert_scaled_stl(
    bytes: &[u8],
    hint_json: &str,
    mm_per_unit: f64,
    progress: &mut dyn FnMut(&str),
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

    // A large closed mesh cannot go through general recognition in a
    // browser session: on dense curved probes the primitive detectors alone
    // took minutes each to reject, and recognition did not finish at all.
    // Genus two or more also cannot be any single primitive, so those
    // meshes decimate immediately. Genus zero or one meshes first get the
    // sphere hint and the cheap exact detectors below, and only decimate
    // when none of them match. The reduced mesh is built as facets and
    // kept honest by judging it against the original, retained for that
    // judge only.
    let mut judge_mesh: Option<Triangulation> = None;
    let mut decimation: Option<(usize, f64, bool)> = None;
    let mut simplified_faceted = false;
    let mut dense_closed_genus: Option<i64> = None;
    if mesh.triangles.len() >= COMPLEX_MESH_TRIANGLES {
        progress("checking mesh complexity");
        dense_closed_genus = closed_dense_genus(&mesh, COMPLEX_MESH_TRIANGLES);
        if let Some(genus) = dense_closed_genus.filter(|genus| *genus >= 2) {
            progress("simplifying dense mesh");
            let stage = Instant::now();
            let (reduced, count, error, target_met) =
                decimate_for_facets(&mesh, tol).map_err(|error| {
                    format!(
                        "This mesh has {original_triangles} triangles with genus {genus}, \
                         and it could not be simplified for browser conversion: {error}"
                    )
                })?;
            timings.simplify_ms = elapsed_ms(stage);
            decimation = Some((count, error, target_met));
            judge_mesh = Some(mesh);
            mesh = reduced;
            simplified_faceted = true;
        }
    }
    let mut repair_report: Option<repair::RepairReport> = None;

    // The browser's GPU preflight may have recognized a sphere. The engine
    // verifies the hint against the mesh before using it; a wrong hint just
    // falls through to normal reconstruction.
    let mut fast_path: Option<&'static str> = None;
    let mut hinted = if simplified_faceted {
        None
    } else if let Some(mut hint) = parse_sphere_hint(hint_json) {
        hint.center = hint.center.map(|coordinate| coordinate * mm_per_unit);
        hint.radius *= mm_per_unit;
        progress("checking shape hint");
        let stage = Instant::now();
        let pair = sphere_from_hint(&mesh, hint, tol);
        if pair.is_some() {
            timings.recognize_ms = elapsed_ms(stage);
            fast_path = Some("sphere");
        }
        pair
    } else {
        None
    };

    if !simplified_faceted && hinted.is_none() {
        progress("checking primitives");
        let stage = Instant::now();
        let found = if dense_closed_genus.is_some() {
            shapes::try_build_dense(&mesh, tol)
        } else {
            shapes::try_build(&mesh, tol)
        };
        if let Some((kind, document, out)) = found {
            timings.recognize_ms = elapsed_ms(stage);
            fast_path = Some(kind);
            hinted = Some((document, out));
        }
    }

    // A dense closed mesh that no cheap exact detector matched: decimate
    // and build facets instead of paying for the expensive detectors and
    // general recognition that do not finish in a browser session.
    if !simplified_faceted && hinted.is_none() {
        if let Some(genus) = dense_closed_genus {
            progress("simplifying dense mesh");
            let stage = Instant::now();
            let (reduced, count, error, target_met) =
                decimate_for_facets(&mesh, tol).map_err(|error| {
                    format!(
                        "This mesh has {original_triangles} triangles with genus {genus}, \
                         and it could not be simplified for browser conversion: {error}"
                    )
                })?;
            timings.simplify_ms = elapsed_ms(stage);
            decimation = Some((count, error, target_met));
            judge_mesh = Some(mesh);
            mesh = reduced;
            simplified_faceted = true;
        }
    }

    let judge_tolerance = 5e-4 * diagonal(judge_mesh.as_ref().unwrap_or(&mesh)) * 0.98;
    let mut method = "cad";
    let mut blend_verdict: Option<Verdict> = None;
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
                blend_verdict = Some(candidate);
                blend_first_used = true;
                method = "blend";
            }
        }
        timings.blend_ms = elapsed_ms(blend_start);
    }

    // Fast path first. Only a shape that is open or cannot be recognised is
    // handed to the repair pipeline.
    let (mut document, mut out) = if simplified_faceted {
        progress("building faceted result");
        let mut faceted = options;
        faceted.recognize = false;
        faceted.sweeps = false;
        faceted.patches = false;
        faceted.weld = Some(weld);
        let stage = Instant::now();
        let pair = build_document(&mesh, &faceted, tol)?;
        timings.fallback_ms = elapsed_ms(stage);
        method = "faceted";
        pair
    } else if let Some(pair) = hinted {
        pair
    } else {
        progress("recognising surfaces");
        let stage = Instant::now();
        let first = build_document(&mesh, &options, tol);
        timings.recognize_ms = elapsed_ms(stage);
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
    };

    progress("checking result against the mesh");
    let judge_start = Instant::now();
    let judge_target = judge_mesh.as_ref().unwrap_or(&mesh);
    let dense_box =
        !blend_first_used && out.report.faces == 6 && box_like(judge_target, judge_tolerance);
    let judge_options = JudgeOptions {
        clean: dense_box,
        points: dense_box.then_some(30_000),
        recheck: !dense_box,
    };
    let mut verdict = if let Some(precomputed) = blend_verdict {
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
    if !blend_first_used {
        timings.judge_ms = elapsed_ms(judge_start);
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

    progress("measuring volume");
    let stage = Instant::now();
    let volume = volume_properties(document.model(), &out.shape, Deflection::default(), tol)
        .map(|properties| properties.mass)
        .unwrap_or(f64::NAN);
    timings.volume_ms = elapsed_ms(stage);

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

    progress("writing STEP");
    let stage = Instant::now();
    document.add_part("STL2STEP Browser", out.shape.clone());
    let text = ogeom::io::write_step(&document, tol)
        .map_err(|error| format!("STEP export failed: {error}"))?;
    timings.write_ms = elapsed_ms(stage);

    // Read the bytes back with the same kernel. This is intentionally not a
    // trust in the writer: the file must produce at least one solid again.
    progress("checking STEP");
    let stage = Instant::now();
    let read = ogeom::io::read_step(&text, tol)
        .map_err(|error| format!("STEP read-back failed: {error}"))?;
    timings.readback_ms = elapsed_ms(stage);
    if read.solids.is_empty() {
        return Err("The STEP read-back found no solid.".into());
    }

    // Bounds of the final trimmed shape: tessellate it and take the vertex
    // extents. `shape_bounds` can report an untrimmed B-spline carrier, which
    // is wrong for a fitted freeform face.
    let stage = Instant::now();
    if let Some(solid) = read.solids.first()
        && let Ok(tessellated) =
            ogeom::mesh::triangulate(read.document.model(), solid, Deflection::default(), tol)
    {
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
        }
    }
    timings.bounds_ms = elapsed_ms(stage);
    timings.total_ms = elapsed_ms(total_start);

    let report = serde_json::json!({
        "triangles": original_triangles,
        "repaired_triangles": mesh.triangles.len(),
        "simplified": simplified_faceted,
        "simplified_triangles": decimation.map(|(triangles, _, _)| triangles),
        "decimation_error": decimation.map(|(_, error, _)| error),
        "decimation_target_met": decimation.map(|(_, _, met)| met),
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
}

#[wasm_bindgen]
impl Conversion {
    #[wasm_bindgen(getter)]
    pub fn step(&self) -> Vec<u8> {
        self.step.clone()
    }

    #[wasm_bindgen(getter)]
    pub fn report(&self) -> String {
        self.report.clone()
    }
}

/// Convert STL bytes to STEP bytes. Errors are user-readable messages.
#[wasm_bindgen]
pub fn convert(bytes: &[u8]) -> Result<Conversion, JsValue> {
    convert_stl_bytes(bytes)
        .map(|(step, report)| Conversion { step, report })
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
    let mesh = stl::read(bytes, Tolerances::inches())
        .map_err(|error| JsValue::from_str(&error.to_string()))?;
    let spans = mesh_spans(&mesh);
    if mesh.triangles.is_empty() || !spans.iter().all(|span| span.is_finite()) {
        return Err(JsValue::from_str("The STL has no measurable dimensions."));
    }
    Ok(spans.to_vec())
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
    convert_scaled_stl(bytes, hint, mm_per_unit, &mut report)
        .map(|(step, report)| Conversion { step, report })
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
    fn euler_characteristic_matches_closed_fixtures() {
        let box_mesh = fixture("output/playwright/box-primitive.stl");
        assert_eq!(closed_manifold_euler_characteristic(&box_mesh), Some(2));
        let torus_mesh = fixture("output/playwright/torus-2560.stl");
        assert_eq!(closed_manifold_euler_characteristic(&torus_mesh), Some(0));
        let plate_mesh = fixture("tests/models/cad_plate_holes.stl");
        assert_eq!(closed_manifold_euler_characteristic(&plate_mesh), Some(-8));
    }

    #[test]
    fn dense_genus_gate_covers_boxes_tori_and_rejects_open_meshes() {
        let box_mesh = fixture("output/playwright/box-primitive.stl");
        assert_eq!(closed_dense_genus(&box_mesh, 0), Some(0));
        let torus_mesh = fixture("output/playwright/torus-2560.stl");
        assert_eq!(closed_dense_genus(&torus_mesh, 0), Some(1));
        let plate_mesh = fixture("tests/models/cad_plate_holes.stl");
        assert_eq!(closed_dense_genus(&plate_mesh, 0), Some(5));
        assert!(closed_dense_genus(&box_mesh, 1_000_000).is_none());
        let open_mesh = fixture("output/playwright/open.stl");
        assert!(closed_dense_genus(&open_mesh, 0).is_none());
    }
}
