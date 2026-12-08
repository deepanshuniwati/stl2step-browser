//! Temporary experiment binary for phase 4 fillet/round work.
//!
//! Not part of the shipped engine. It reads one STL and reports what the
//! kernel's mesh solid builder does under a matrix of public options.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::time::Instant;

use mesh_mix_engine::fidelity::{JudgeOptions, judge};
use ogeom::algo::{
    Canonical, MeshRegions, MeshSolid, MeshSolidOptions, solid_from_mesh, volume_properties,
};
use ogeom::core::Tolerances;
use ogeom::doc::Document;
use ogeom::geom::SurfaceGeometry;
use ogeom::io::stl;
use ogeom::mesh::Deflection;
use ogeom::topo::{ShapeType, Triangulation, explore_unique};

#[derive(Default, Clone, Copy)]
struct Counts {
    planes: usize,
    cylinders: usize,
    cones: usize,
    spheres: usize,
    tori: usize,
    freeform: usize,
    total: usize,
}

impl Counts {
    fn add(&mut self, geometry: Option<&SurfaceGeometry>) {
        self.total += 1;
        match geometry {
            Some(SurfaceGeometry::Plane(_)) => self.planes += 1,
            Some(SurfaceGeometry::Cylinder(_)) => self.cylinders += 1,
            Some(SurfaceGeometry::Cone(_)) => self.cones += 1,
            Some(SurfaceGeometry::Sphere(_)) => self.spheres += 1,
            Some(SurfaceGeometry::Torus(_)) => self.tori += 1,
            Some(_) => self.freeform += 1,
            None => {}
        }
    }
}

fn count_faces(document: &Document, solid: &MeshSolid) -> Counts {
    let mut counts = Counts::default();
    if let Ok(faces) = explore_unique(document.model(), &solid.shape, ShapeType::Face) {
        for face in faces {
            let geometry = document
                .model()
                .node(&face)
                .and_then(|node| node.data().as_face())
                .and_then(|data| document.model().geometry().surface(data.surface));
            counts.add(geometry);
        }
    }
    counts
}

struct MeshInput {
    mesh: Triangulation,
    quantum: f64,
    weld: f64,
}

fn read_mesh(path: &str, tol: Tolerances) -> MeshInput {
    let bytes = fs::read(path).expect("read STL");
    let stl_mesh = stl::read_with_quantum(&bytes, tol).expect("parse STL");
    let mesh = stl_mesh.mesh;
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for point in &mesh.positions {
        for (axis, value) in [point.x, point.y, point.z].into_iter().enumerate() {
            lo[axis] = lo[axis].min(value);
            hi[axis] = hi[axis].max(value);
        }
    }
    let diagonal =
        ((hi[0] - lo[0]).powi(2) + (hi[1] - lo[1]).powi(2) + (hi[2] - lo[2]).powi(2)).sqrt();
    let weld = (stl_mesh.quantum * 2.0)
        .min(diagonal * 1e-4)
        .max(diagonal * 1e-6)
        .max(1e-9);
    MeshInput {
        mesh,
        quantum: stl_mesh.quantum,
        weld,
    }
}

fn defaults(input: &MeshInput) -> MeshSolidOptions {
    let mut options = MeshSolidOptions::default();
    options.quantum = Some(input.quantum);
    options.weld = Some(input.weld);
    options
}

fn kind_of(surface: &Option<Canonical>) -> &'static str {
    match surface {
        Some(Canonical::Plane(_)) => "plane",
        Some(Canonical::Cylinder(_)) => "cylinder",
        Some(Canonical::Cone(_)) => "cone",
        Some(Canonical::Sphere(_)) => "sphere",
        Some(Canonical::Torus(_)) => "torus",
        Some(Canonical::Swept(swept)) => match &swept.surface {
            SurfaceGeometry::Extrusion(_) => "extrusion",
            SurfaceGeometry::Revolution(_) => "revolution",
            SurfaceGeometry::BSpline(_) => "bspline",
            _ => "swept-other",
        },
        None => "none",
    }
}

fn dump_regions(path: &str, options: &MeshSolidOptions, tol: Tolerances) {
    let input = read_mesh(path, tol);
    let start = Instant::now();
    let regions = MeshRegions::find(&input.mesh, options, tol).expect("find regions");
    let find_ms = start.elapsed().as_secs_f64() * 1000.0;
    let report = regions.report();
    let points = regions.points();
    let triangles = regions.triangles();
    let all = regions.regions();
    let kinds: BTreeMap<usize, &'static str> = all
        .iter()
        .map(|region| (region.id.index(), kind_of(&region.surface)))
        .collect();
    let mut by_kind: BTreeMap<&str, (usize, f64, usize)> = BTreeMap::new();
    let mut rows = Vec::new();
    for region in &all {
        let area: f64 = region
            .triangles
            .iter()
            .map(|&t| {
                let [a, b, c] = triangles[t].map(|v| points[v as usize]);
                (b - a).cross(c - a).magnitude() / 2.0
            })
            .sum();
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for &t in &region.triangles {
            for v in triangles[t] {
                let p = points[v as usize];
                for (axis, value) in [p.x, p.y, p.z].into_iter().enumerate() {
                    lo[axis] = lo[axis].min(value);
                    hi[axis] = hi[axis].max(value);
                }
            }
        }
        let kind = kind_of(&region.surface);
        let entry = by_kind.entry(kind).or_insert((0, 0.0, 0));
        entry.0 += 1;
        entry.1 += area;
        entry.2 += region.triangles.len();
        let neighbours: Vec<&str> = region
            .neighbours
            .iter()
            .filter_map(|id| kinds.get(&id.index()).copied())
            .collect();
        rows.push(format!(
            "{},{},{:.6},{:.6},{},[{:.3},{:.3},{:.3}],[{:.3},{:.3},{:.3}],{}",
            region.id.index(),
            kind,
            region.deviation.unwrap_or(f64::NAN),
            area,
            region.triangles.len(),
            lo[0],
            lo[1],
            lo[2],
            hi[0],
            hi[1],
            hi[2],
            neighbours.join("|")
        ));
    }
    eprintln!("find {:.0} ms, {} regions", find_ms, all.len());
    eprintln!(
        "report: faces {} curved {} patches {} fallbacks {} raised {}",
        report.faces,
        report.curved_faces,
        report.patch_faces,
        report.fallbacks.len(),
        report.coplanar_distance_raised
    );
    eprintln!("distance {:.3e}", regions.distance());
    for (kind, (count, area, tris)) in &by_kind {
        eprintln!("region {kind}: {count} regions, {area:.3} mm2, {tris} triangles");
    }
    println!("id,kind,deviation,area,triangles,lo_x,lo_y,lo_z,hi_x,hi_y,hi_z,neighbour_kinds");
    for row in rows {
        println!("{row}");
    }
}

fn region_area(regions: &MeshRegions, region: &ogeom::algo::MeshRegion) -> f64 {
    let points = regions.points();
    let triangles = regions.triangles();
    region
        .triangles
        .iter()
        .map(|&t| {
            let [a, b, c] = triangles[t].map(|v| points[v as usize]);
            (b - a).cross(c - a).magnitude() / 2.0
        })
        .sum()
}

/// Merge the many small regions left between recognized surfaces at a
/// blend into one and fit a B-spline patch over it, as the native engine's
/// corner blends are built. Experimental.
fn corner_patch(regions: &MeshRegions, limit: f64) -> Option<MeshRegions> {
    use ogeom::algo::{FitConstraints, RegionId, SurfaceKind};

    let all = regions.regions();
    let largest = all
        .iter()
        .map(|region| region_area(regions, region))
        .fold(0.0_f64, f64::max);
    let limit = if limit > 0.0 { limit } else { largest * 1e-3 };
    let small: Vec<(RegionId, Vec<RegionId>)> = all
        .iter()
        .filter(|region| region_area(regions, region) < limit)
        .map(|region| (region.id, region.neighbours.clone()))
        .collect();
    eprintln!(
        "corner_patch: largest {largest:.3}, limit {limit:.4}, {} small of {} regions",
        small.len(),
        all.len()
    );
    if small.len() < 3 {
        return None;
    }
    let ids: std::collections::BTreeSet<RegionId> = small.iter().map(|(id, _)| *id).collect();
    let mut by_id: BTreeMap<RegionId, Vec<RegionId>> = BTreeMap::new();
    for (id, neighbours) in &small {
        by_id.insert(
            *id,
            neighbours
                .iter()
                .copied()
                .filter(|n| ids.contains(n))
                .collect(),
        );
    }
    // Connected clusters of small regions.
    let mut seen = std::collections::BTreeSet::new();
    let mut clusters: Vec<Vec<RegionId>> = Vec::new();
    for &start in &ids {
        if !seen.insert(start) {
            continue;
        }
        let mut cluster = vec![start];
        let mut at = 0;
        while at < cluster.len() {
            let current = cluster[at];
            at += 1;
            for &next in by_id.get(&current).into_iter().flatten() {
                if seen.insert(next) {
                    cluster.push(next);
                }
            }
        }
        if cluster.len() >= 3 {
            clusters.push(cluster);
        }
    }
    eprintln!(
        "corner_patch: {} clusters {:?}",
        clusters.len(),
        clusters.iter().map(Vec::len).collect::<Vec<_>>()
    );
    if clusters.is_empty() {
        return None;
    }
    let mut out = regions.clone();
    let mut patched = false;
    for cluster in clusters {
        // Work on a copy: a cluster that cannot be merged and fitted
        // changes nothing.
        let mut candidate = out.clone();
        let root = cluster[0];
        let mut merged = std::collections::BTreeSet::from([root]);
        let mut queue = vec![root];
        let mut ok = true;
        while let Some(current) = queue.pop() {
            for &next in by_id.get(&current).into_iter().flatten() {
                if !merged.insert(next) {
                    continue;
                }
                if candidate.merge(root, next).is_err() {
                    ok = false;
                    break;
                }
                queue.push(next);
            }
            if !ok {
                break;
            }
        }
        if !ok {
            eprintln!(
                "corner_patch: cluster merge failed at root {}",
                root.index()
            );
            continue;
        }
        match candidate.fit(root, SurfaceKind::Patch, &FitConstraints::default()) {
            Ok(deviation) => {
                eprintln!(
                    "corner_patch: cluster of {} patched at {} (dev {deviation:.3e})",
                    cluster.len(),
                    root.index()
                );
                out = candidate;
                patched = true;
            }
            Err(error) => eprintln!(
                "corner_patch: cluster of {} refused at {}: {error:?}",
                cluster.len(),
                root.index()
            ),
        }
    }
    patched.then_some(out)
}

fn run_patched(
    label: &str,
    path: &str,
    options: &MeshSolidOptions,
    limit: f64,
    tol: Tolerances,
    out: Option<&str>,
) {
    let input = read_mesh(path, tol);
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for point in &input.mesh.positions {
        for (axis, value) in [point.x, point.y, point.z].into_iter().enumerate() {
            lo[axis] = lo[axis].min(value);
            hi[axis] = hi[axis].max(value);
        }
    }
    let diagonal =
        ((hi[0] - lo[0]).powi(2) + (hi[1] - lo[1]).powi(2) + (hi[2] - lo[2]).powi(2)).sqrt();
    let judge_tolerance = 5e-4 * diagonal * 0.98;
    let start = Instant::now();
    let regions = match MeshRegions::find(&input.mesh, options, tol) {
        Ok(regions) => regions,
        Err(error) => {
            println!("{label}: find failed: {error}");
            return;
        }
    };
    let before = regions.regions().len();
    let chosen = corner_patch(&regions, limit);
    let patched = chosen.is_some();
    let regions = chosen.unwrap_or(regions);
    let after = regions.regions().len();
    let mut document = Document::new();
    match regions.build(document.model_mut()) {
        Ok(solid) => {
            let elapsed = start.elapsed().as_secs_f64();
            let counts = count_faces(&document, &solid);
            let verdict = judge(
                &document,
                &solid.shape,
                &input.mesh,
                judge_tolerance,
                input.weld,
                JudgeOptions {
                    recheck: true,
                    ..JudgeOptions::default()
                },
            );
            let volume =
                volume_properties(document.model(), &solid.shape, Deflection::default(), tol)
                    .map(|p| p.mass)
                    .unwrap_or(f64::NAN);
            println!(
                "{label:44} {:7.2}s faces={:5} P={:4} C={:3} K={:2} S={:3} T={:2} F={:3} \
                 closed={} fallbacks={} vol={:.3} judge_ok={} p99={:.5} max={:.5} \
                 regions {before}->{after} patched={patched}",
                elapsed,
                counts.total,
                counts.planes,
                counts.cylinders,
                counts.cones,
                counts.spheres,
                counts.tori,
                counts.freeform,
                solid.closed,
                solid.report.fallbacks.len(),
                volume,
                verdict.ok,
                verdict.p99,
                verdict.max
            );
            if let Some(path) = out {
                document.add_part("probe", solid.shape.clone());
                if let Ok(text) = ogeom::io::write_step(&document, tol) {
                    fs::write(path, text).expect("write STEP");
                    println!("wrote {path}");
                }
            }
        }
        Err(error) => println!("{label}: build failed: {error}"),
    }
}

fn run_one(
    label: &str,
    path: &str,
    options: &MeshSolidOptions,
    tol: Tolerances,
    out: Option<&str>,
) {
    let input = read_mesh(path, tol);
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for point in &input.mesh.positions {
        for (axis, value) in [point.x, point.y, point.z].into_iter().enumerate() {
            lo[axis] = lo[axis].min(value);
            hi[axis] = hi[axis].max(value);
        }
    }
    let diagonal =
        ((hi[0] - lo[0]).powi(2) + (hi[1] - lo[1]).powi(2) + (hi[2] - lo[2]).powi(2)).sqrt();
    let judge_tolerance = 5e-4 * diagonal * 0.98;
    let start = Instant::now();
    let mut document = Document::new();
    let result = solid_from_mesh(document.model_mut(), &input.mesh, options, tol);
    let elapsed = start.elapsed().as_secs_f64();
    match result {
        Ok(solid) => {
            let counts = count_faces(&document, &solid);
            let verdict = judge(
                &document,
                &solid.shape,
                &input.mesh,
                judge_tolerance,
                input.weld,
                JudgeOptions {
                    recheck: true,
                    ..JudgeOptions::default()
                },
            );
            let volume =
                volume_properties(document.model(), &solid.shape, Deflection::default(), tol)
                    .map(|p| p.mass)
                    .unwrap_or(f64::NAN);
            println!(
                "{label:44} {:7.2}s faces={:5} P={:4} C={:3} K={:2} S={:3} T={:2} F={:3} \
                 closed={} fallbacks={} vol={:.3} judge_ok={} fit_ok={} p99={:.5} max={:.5}",
                elapsed,
                counts.total,
                counts.planes,
                counts.cylinders,
                counts.cones,
                counts.spheres,
                counts.tori,
                counts.freeform,
                solid.closed,
                solid.report.fallbacks.len(),
                volume,
                verdict.ok,
                verdict.fit_ok,
                verdict.p99,
                verdict.max
            );
            if let Some(path) = out {
                document.add_part("probe", solid.shape.clone());
                match ogeom::io::write_step(&document, tol) {
                    Ok(text) => {
                        fs::write(path, text).expect("write STEP");
                        println!("wrote {path}");
                    }
                    Err(error) => println!("write failed: {error}"),
                }
            }
        }
        Err(error) => println!("{label:44} {elapsed:7.2}s ERROR {error}"),
    }
}

fn set_option(options: &mut MeshSolidOptions, key: &str, value: f64) {
    match key {
        "crease" => options.crease = value.to_radians(),
        "coplanar_angle" => options.coplanar_angle = value,
        "coplanar_distance" => {
            options.coplanar_distance = (value > 0.0).then_some(value);
        }
        "quantum" => options.quantum = (value > 0.0).then_some(value),
        "weld" => options.weld = (value >= 0.0).then_some(value),
        "sweeps" => options.sweeps = value != 0.0,
        "patches" => options.patches = value != 0.0,
        "recognize" => options.recognize = value != 0.0,
        "merge_coplanar" => options.merge_coplanar = value != 0.0,
        other => panic!("unknown option {other}"),
    }
}

fn apply_args(options: &mut MeshSolidOptions, args: &[String]) {
    for arg in args {
        if let Some((key, value)) = arg.split_once('=')
            && !matches!(key, "out" | "limit")
        {
            let number: f64 = value.parse().expect("numeric option");
            set_option(options, key, number);
        }
    }
}

fn matrix(path: &str, tol: Tolerances) {
    let input = read_mesh(path, tol);
    let base = defaults(&input);
    println!(
        "matrix on {path}: quantum={:.3e} weld={:.3e}",
        input.quantum, input.weld
    );
    let mut cases: Vec<(String, MeshSolidOptions)> = Vec::new();
    let mut push =
        |label: &str, options: MeshSolidOptions| cases.push((label.to_string(), options));

    push("default (quantum+weld)", base);

    for degrees in [10.0_f64, 15.0, 20.0, 25.0, 30.0, 35.0, 40.0, 45.0, 60.0] {
        let mut o = base;
        o.crease = degrees.to_radians();
        push(&format!("crease {degrees:.0} deg"), o);
    }
    for value in [1e-5, 1e-4, 1e-3, 1e-2, 5e-2] {
        let mut o = base;
        o.coplanar_angle = value;
        push(&format!("coplanar_angle {value:.0e}"), o);
    }
    for value in [1e-5, 5e-5, 1e-4, 2e-4, 5e-4, 1e-3, 2e-3, 5e-3] {
        let mut o = base;
        o.coplanar_distance = Some(value);
        push(&format!("distance {value:.0e}"), o);
    }
    for value in [1e-6, 1e-5, 1e-4, 1e-3] {
        let mut o = base;
        o.weld = Some(value);
        push(&format!("weld {value:.0e}"), o);
    }
    for (label, sweeps, patches) in [
        ("no sweeps", false, true),
        ("no patches", true, false),
        ("no sweeps, no patches", false, false),
    ] {
        let mut o = base;
        o.sweeps = sweeps;
        o.patches = patches;
        push(label, o);
    }
    {
        let mut o = base;
        o.quantum = None;
        o.weld = None;
        push("no quantum, no weld", o);
    }
    {
        let mut o = base;
        o.recognize = false;
        push("recognize off", o);
    }
    for (label, options) in cases {
        run_one(&label, path, &options, tol, None);
    }
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: rounds_probe <regions|matrix|one> <model.stl> [key=value...] [out=step]");
        return;
    }
    let tol = Tolerances::millimetres();
    let mode = args[1].as_str();
    let path = &args[2];
    let input = read_mesh(path, tol);
    let mut options = defaults(&input);
    apply_args(&mut options, &args[3..]);
    match mode {
        "regions" => dump_regions(path, &options, tol),
        "matrix" => matrix(path, tol),
        "one" => {
            let out = args
                .iter()
                .find_map(|arg| arg.strip_prefix("out="))
                .map(str::to_string);
            run_one("one", path, &options, tol, out.as_deref());
        }
        "patched" => {
            let out = args
                .iter()
                .find_map(|arg| arg.strip_prefix("out="))
                .map(str::to_string);
            let limit = args
                .iter()
                .find_map(|arg| arg.strip_prefix("limit="))
                .and_then(|value| value.parse().ok())
                .unwrap_or(-1.0);
            run_patched("patched", path, &options, limit, tol, out.as_deref());
        }
        other => eprintln!("unknown mode {other}"),
    }
}
