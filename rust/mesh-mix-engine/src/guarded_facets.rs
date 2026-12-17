//! Optional browser simplification. Keep the original f64 vertices and only
//! accept the candidate after checking the actual STEP against the source.

use super::{
    MAX_FACET_TRIANGLES, MeshTopology, Timings, build_document, closed_topology, elapsed_ms,
    faceted_options, write_checked_step,
};
use crate::fidelity::{JudgeOptions, Verdict, judge};
use js_sys::{Float32Array, Function, Promise, Uint32Array};
use ogeom::algo::{MeshSolid, MeshSolidOptions};
use ogeom::core::Tolerances;
use ogeom::doc::Document;
use ogeom::io::StepImport;
use ogeom::mesh::{Deflection, self_intersections, triangulate};
use ogeom::topo::Triangulation;
use wasm_bindgen::{JsCast, JsValue};
use web_time::Instant;

pub(super) struct GuardedFacets {
    pub mesh: Triangulation,
    pub document: Document,
    pub solid: MeshSolid,
    pub verdict: Verdict,
    pub text: String,
    pub read: StepImport,
    pub tessellated: Triangulation,
    pub estimated_error: f64,
}

/// Error scales tried, in order, as multiples of the decimation budget.
/// Meshoptimizer's own error estimate at scale 1.0 keeps roughly twice as
/// many triangles as the kernel simplifier at the same budget on the
/// lumpy-torus fixture (38,225 vs 17,309), because `RegularizeLight`
/// refuses most collapses that would disturb triangle regularity. Scale
/// 1.5 lands near the kernel's face count on that fixture; scale 1.0 is
/// retried when the 1.5 candidate fails verification, before falling
/// back to the kernel reducer.
pub(super) const ERROR_SCALES: [f64; 2] = [1.5, 1.0];

pub(super) async fn reduce(
    source: &Triangulation,
    topology: MeshTopology,
    budget: f64,
    error_scale: f64,
    simplify: &Function,
) -> Result<(Triangulation, f64), &'static str> {
    let target_error = budget * error_scale;
    let origin = source.positions[0];
    let positions: Vec<_> = source
        .positions
        .iter()
        .flat_map(|point| {
            [
                (point.x - origin.x) as f32,
                (point.y - origin.y) as f32,
                (point.z - origin.z) as f32,
            ]
        })
        .collect();
    if !positions.iter().all(|coordinate| coordinate.is_finite()) {
        return Err("coordinate_range");
    }
    let positions_js = Float32Array::from(positions.as_slice());
    drop(positions);
    let indices_js = Uint32Array::from(source.triangles.as_flattened());
    let result = simplify
        .call3(
            &JsValue::NULL,
            &indices_js,
            &positions_js,
            &JsValue::from_f64(target_error),
        )
        .and_then(JsValue::dyn_into::<Promise>)
        .map_err(|_| "module_unavailable")?
        .await
        .map_err(|_| "module_unavailable")?;
    let result = result
        .dyn_into::<js_sys::Array>()
        .map_err(|_| "invalid_result")?;
    let indices = result
        .get(0)
        .dyn_into::<Uint32Array>()
        .map_err(|_| "invalid_result")?;
    let error = result.get(1).as_f64().ok_or("invalid_result")?;
    if !(0.0..=target_error).contains(&error) {
        return Err("estimated_error_budget");
    }
    let count = indices.length() as usize;
    if count == 0 || count % 3 != 0 || count / 3 > MAX_FACET_TRIANGLES {
        return Err("triangle_budget");
    }
    let mesh = compact(source, &indices.to_vec()).ok_or("invalid_indices")?;
    if closed_topology(&mesh) != Some(topology) {
        return Err("topology");
    }
    // Uses exact predicates and rejects collinear as well as crossing faces.
    if !self_intersections(&mesh).is_ok_and(|pairs| pairs.is_empty()) {
        return Err("degenerate_or_intersecting_faces");
    }
    Ok((mesh, error))
}

fn compact(source: &Triangulation, indices: &[u32]) -> Option<Triangulation> {
    let mut mesh = Triangulation::new();
    let mut remap = vec![u32::MAX; source.positions.len()];
    mesh.triangles.reserve(indices.len() / 3);
    for triangle in indices.chunks_exact(3) {
        let mut face = [0; 3];
        for (index, corner) in triangle.iter().zip(&mut face) {
            let slot = remap.get_mut(*index as usize)?;
            if *slot == u32::MAX {
                *slot = mesh.positions.len() as u32;
                mesh.positions.push(source.positions[*index as usize]);
            }
            *corner = *slot;
        }
        mesh.triangles.push(face);
    }
    Some(mesh)
}

pub(super) fn verify(
    mesh: Triangulation,
    source: &Triangulation,
    topology: MeshTopology,
    estimated_error: f64,
    budget: f64,
    weld: f64,
    options: MeshSolidOptions,
    tol: Tolerances,
    progress: &mut dyn FnMut(&str),
    timings: &mut Timings,
) -> Result<GuardedFacets, &'static str> {
    progress("building faceted result");
    let stage = Instant::now();
    let built = build_document(&mesh, &faceted_options(options, weld), tol);
    timings.fallback_ms += elapsed_ms(stage);
    let (mut document, solid) = built.map_err(|_| "faceted_build")?;
    if !solid.closed || solid.report.shells != topology.shells || !solid.report.fallbacks.is_empty()
    {
        return Err("faceted_build");
    }
    let (text, read) = write_checked_step(&mut document, &solid, tol, progress, timings)
        .map_err(|_| "step_readback")?;
    let [shape] = read.solids.as_slice() else {
        return Err("step_readback");
    };
    let stage = Instant::now();
    let tessellated = triangulate(read.document.model(), shape, Deflection::default(), tol);
    let checked = tessellated.as_ref().is_ok_and(|surface| {
        let source_volume = source.volume().abs();
        let result_volume = surface.volume();
        closed_topology(&surface.welded(tol)) == Some(topology)
            && source_volume.is_finite()
            && result_volume > 0.0
            && (result_volume - source_volume).abs() <= source_volume * 0.01
    });
    timings.bounds_ms += elapsed_ms(stage);
    if !checked {
        return Err("step_topology_or_volume");
    }
    let tessellated = tessellated.map_err(|_| "step_topology_or_volume")?;
    progress("checking result against the mesh");
    let stage = Instant::now();
    let verdict = judge(
        &read.document,
        shape,
        source,
        budget,
        weld,
        JudgeOptions::default(),
    );
    timings.judge_ms += elapsed_ms(stage);
    if !verdict.ok || !verdict.fit_ok {
        return Err("step_fidelity");
    }
    Ok(GuardedFacets {
        mesh,
        document,
        solid,
        verdict,
        text,
        read,
        tessellated,
        estimated_error,
    })
}
