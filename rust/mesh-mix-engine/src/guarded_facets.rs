//! Optional browser simplification. Keep the original f64 vertices and only
//! accept the candidate after checking the actual STEP against the source.

use super::{
    MAX_FACET_TRIANGLES, MeshTopology, Timings, build_document, closed_topology, elapsed_ms,
    faceted_options, write_checked_step,
};
use crate::fidelity::{JudgeOptions, Verdict, judge};
use meshoptimizer_rs::{
    Attributes, Positions, SimplifyOptions, SimplifySettings, VertexFlags, Workspace, simplify,
    simplify_with_attributes,
};
use ogeom::algo::{MeshSolid, MeshSolidOptions};
use ogeom::core::Tolerances;
use ogeom::doc::Document;
use ogeom::io::StepImport;
use ogeom::mesh::{Deflection, self_intersections, triangulate};
use ogeom::topo::Triangulation;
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
/// 1.25 matches the kernel's sampled accuracy on that fixture (p99 0.0286
/// vs 0.0281 mm, max 0.0538 vs 0.0508 mm at 25,592 faces and a 45.1 MB
/// STEP); scale 1.0 is retried when 1.25 fails verification, before falling
/// back to the kernel reducer.
pub(super) const ERROR_SCALES: [f64; 2] = [1.25, 1.0];

pub(super) fn reduce(
    source: &Triangulation,
    topology: MeshTopology,
    budget: f64,
    error_scale: f64,
) -> Result<(Triangulation, f64), &'static str> {
    let target_error = budget * error_scale;
    let origin = source.positions[0];
    let positions: Vec<[f32; 3]> = source
        .positions
        .iter()
        .map(|point| {
            [
                (point.x - origin.x) as f32,
                (point.y - origin.y) as f32,
                (point.z - origin.z) as f32,
            ]
        })
        .collect();
    if !positions
        .iter()
        .flat_map(|point| point.iter())
        .all(|coordinate| coordinate.is_finite())
    {
        return Err("coordinate_range");
    }
    let indices: Vec<u32> = source.triangles.iter().flatten().copied().collect();
    // Pure-Rust meshoptimizer 1.3 (scalar build, no `simd` feature):
    // absolute-error, light-regularization settings and zero target index
    // count (error-only reduction), plus locked feature creases below.
    let settings = SimplifySettings {
        target_index_count: 0,
        target_error: target_error as f32,
        options: SimplifyOptions::ERROR_ABSOLUTE | SimplifyOptions::REGULARIZE_LIGHT,
    };
    let locked = sharp_vertex_flags(source);
    let mut workspace = Workspace::default();
    let simplified = match locked.as_deref() {
        Some(flags) => {
            // No attributes: the flags-only path keeps the existing
            // position-only geometry metric while protecting feature
            // vertices from removal.
            let attributes = Attributes::from_interleaved(&[], positions.len(), 0, 0, 0)
                .map_err(|_| "reducer_error")?;
            simplify_with_attributes(
                &indices,
                Positions::from_packed(&positions),
                attributes,
                &[],
                Some(flags),
                settings,
                &mut workspace,
            )
        }
        None => simplify(
            &indices,
            Positions::from_packed(&positions),
            settings,
            &mut workspace,
        ),
    }
    .map_err(|_| "reducer_error")?;
    let error = f64::from(simplified.error);
    if !(0.0..=target_error).contains(&error) {
        return Err("estimated_error_budget");
    }
    let count = simplified.indices.len();
    if count == 0 || count % 3 != 0 || count / 3 > MAX_FACET_TRIANGLES {
        return Err("triangle_budget");
    }
    let mesh = compact(source, &simplified.indices).ok_or("invalid_indices")?;
    if closed_topology(&mesh) != Some(topology) {
        return Err("topology");
    }
    // Uses exact predicates and rejects collinear as well as crossing faces.
    if !self_intersections(&mesh).is_ok_and(|pairs| pairs.is_empty()) {
        return Err("degenerate_or_intersecting_faces");
    }
    Ok((mesh, error))
}

/// Lock the vertices of sharp creases (and edges with more or fewer than two
/// owners, should a future caller pass a non-closed surface) so collapses do
/// not round off bores, ribs or other feature lines. Returns `None` when no
/// vertex needs locking or when locking would pin too much of the mesh to
/// leave simplification a useful working set.
fn sharp_vertex_flags(source: &Triangulation) -> Option<Vec<VertexFlags>> {
    // 60 degrees keeps real bores, ribs and creases while ignoring the
    // shallow dihedral angles of a finely tessellated curved surface.
    const SHARP_COS: f64 = 0.5;
    const MAX_LOCKED_SHARE: f64 = 0.5;
    if source.triangles.is_empty() {
        return None;
    }
    let mut normals = Vec::with_capacity(source.triangles.len());
    for triangle in &source.triangles {
        let [a, b, c] = triangle.map(|index| source.positions[index as usize]);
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
    let mut edges: Vec<(u64, u32)> = Vec::with_capacity(source.triangles.len() * 3);
    for (face, triangle) in source.triangles.iter().enumerate() {
        for step in 0..3 {
            let a = triangle[step];
            let b = triangle[(step + 1) % 3];
            let key = (u64::from(a.min(b)) << 32) | u64::from(a.max(b));
            edges.push((key, face as u32));
        }
    }
    edges.sort_unstable();
    let mut flags = vec![VertexFlags::EMPTY; source.positions.len()];
    let mut locked = 0usize;
    let mut index = 0usize;
    while index < edges.len() {
        let key = edges[index].0;
        let start = index;
        while index < edges.len() && edges[index].0 == key {
            index += 1;
        }
        let owners = &edges[start..index];
        let sharp = if owners.len() == 2 {
            let first = normals[owners[0].1 as usize];
            let second = normals[owners[1].1 as usize];
            let dot = first[0] * second[0] + first[1] * second[1] + first[2] * second[2];
            dot < SHARP_COS
        } else {
            true
        };
        if sharp {
            let a = (key >> 32) as usize;
            let b = (key & 0xffff_ffff) as usize;
            for vertex in [a, b] {
                if flags[vertex] == VertexFlags::EMPTY {
                    flags[vertex] = VertexFlags::LOCK;
                    locked += 1;
                }
            }
        }
    }
    if locked == 0 || locked as f64 > flags.len() as f64 * MAX_LOCKED_SHARE {
        return None;
    }
    Some(flags)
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

#[cfg(test)]
mod tests {
    use super::*;
    use ogeom::math::Point;
    use std::collections::HashMap;

    /// A welded subdivided cube surface (20 mm), `n` cells per edge.
    fn subdivided_cube(n: i32) -> Triangulation {
        let mut mesh = Triangulation::new();
        let mut index_of: HashMap<(i32, i32, i32), u32> = HashMap::new();
        let mut vertex = |p: (i32, i32, i32), mesh: &mut Triangulation| {
            *index_of.entry(p).or_insert_with(|| {
                mesh.positions.push(Point::new(
                    p.0 as f64 * 20.0 / n as f64,
                    p.1 as f64 * 20.0 / n as f64,
                    p.2 as f64 * 20.0 / n as f64,
                ));
                (mesh.positions.len() - 1) as u32
            })
        };
        // Outward-oriented (origin, du, dv) per face (normal = du x dv)
        // so shared edges are consistently directed, as a welded closed
        // mesh requires.
        let faces: [((i32, i32, i32), (i32, i32, i32), (i32, i32, i32)); 6] = [
            ((0, 0, 0), (0, 1, 0), (1, 0, 0)),
            ((0, 0, n), (1, 0, 0), (0, 1, 0)),
            ((0, 0, 0), (1, 0, 0), (0, 0, 1)),
            ((n, n, 0), (-1, 0, 0), (0, 0, 1)),
            ((0, n, 0), (0, -1, 0), (0, 0, 1)),
            ((n, 0, 0), (0, 1, 0), (0, 0, 1)),
        ];
        for (origin, du, dv) in faces {
            let at = |i: i32, j: i32| {
                (
                    origin.0 + i * du.0 + j * dv.0,
                    origin.1 + i * du.1 + j * dv.1,
                    origin.2 + i * du.2 + j * dv.2,
                )
            };
            for j in 0..n {
                for i in 0..n {
                    let a = vertex(at(i, j), &mut mesh);
                    let b = vertex(at(i + 1, j), &mut mesh);
                    let c = vertex(at(i + 1, j + 1), &mut mesh);
                    let d = vertex(at(i, j + 1), &mut mesh);
                    mesh.triangles.push([a, b, c]);
                    mesh.triangles.push([a, c, d]);
                }
            }
        }
        mesh
    }

    #[test]
    fn rust_reducer_respects_budget_and_topology() {
        let mesh = subdivided_cube(10);
        let topology = closed_topology(&mesh).expect("closed cube topology");
        assert_eq!(topology.shells, 1);
        let (reduced, error) = reduce(&mesh, topology, 2.0, 1.5).expect("reduction succeeds");
        assert!(
            error <= 3.0 * 1.001,
            "estimated error {error} exceeds budget"
        );
        assert!(
            reduced.triangles.len() < mesh.triangles.len(),
            "expected fewer triangles, got {} of {}",
            reduced.triangles.len(),
            mesh.triangles.len()
        );
        assert_eq!(closed_topology(&reduced), Some(topology));
    }
}
