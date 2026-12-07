//! Phase 2 feasibility harness: coarse proxy recognition plus an exact refit
//! back to the original mesh's vertices.
//!
//! This binary changes no conversion code, detectors, UI or library APIs. It
//! reads an STL, decimates it with [`ogeom::mesh::simplify`], builds a solid
//! from the coarse proxy with [`solid_from_mesh`], and compares the faces,
//! surface kinds and volume with full recognition on the original.
//!
//! It also asks what the public `ogeom` APIs actually offer for carrying the
//! proxy's regions back to the original mesh:
//!
//! * [`Simplified::result_vertex`] maps each source vertex to the proxy
//!   vertex it was merged into or kept as.
//! * [`MeshRegions::vertex_of`] maps a proxy input vertex to the welded
//!   vertex the regions read.
//! * [`MeshRegions::regions`] names each proxy region's triangles in the
//!   welded mesh.
//!
//! Combining those three gives a vertex-level proxy region label on the
//! original mesh. The harness measures how many original triangles and how
//! much area carry an unambiguous label, and then refits each proxy surface
//! to the original vertices with the public [`recognize_points`] (the same
//! recognition entry point `orgeom` exposes). A freeform `Swept` surface has
//! no public refit, so it is measured as-is and reported as unsupported.
//!
//! This harness does not try to build a B-rep from the refitted surfaces:
//! `ogeom` exposes no public way to construct a `MeshRegions` from an
//! externally supplied region split. `MeshRegions::find` must run on the
//! original mesh first, which is the step this experiment is trying to avoid.
//! The report says so with the measurements behind it.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::process::ExitCode;
use std::time::Instant;

use ogeom::algo::recognize::recognize_points;
use ogeom::algo::{
    Canonical, MeshRegion, MeshRegions, MeshSolid, MeshSolidOptions, solid_from_mesh,
    volume_properties,
};
use ogeom::core::Tolerances;
use ogeom::doc::Document;
use ogeom::geom::SurfaceGeometry;
use ogeom::io::stl;
use ogeom::math::{Point, Vector};
use ogeom::mesh::{Bvh, Deflection, Target, simplify};
use ogeom::topo::{ShapeType, Triangulation, explore_unique};

/// One measurement: wall clock and process CPU time, as in `profile.rs`.
#[derive(Clone, Copy)]
struct Reading {
    wall_ms: f64,
    cpu_ms: Option<f64>,
}

struct StageStart {
    wall: Instant,
    cpu: Option<f64>,
}

impl StageStart {
    fn now() -> Self {
        Self {
            wall: Instant::now(),
            cpu: process_cpu_seconds(),
        }
    }

    fn elapsed(self) -> Reading {
        Reading {
            wall_ms: elapsed_ms(self.wall),
            cpu_ms: match (self.cpu, process_cpu_seconds()) {
                (Some(start), Some(end)) => Some((end - start) * 1000.0),
                _ => None,
            },
        }
    }
}

#[cfg(windows)]
fn process_cpu_seconds() -> Option<f64> {
    use std::ffi::c_void;

    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn GetProcessTimes(
            process: *mut c_void,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
    }

    let mut creation = FileTime { low: 0, high: 0 };
    let mut exit = FileTime { low: 0, high: 0 };
    let mut kernel = FileTime { low: 0, high: 0 };
    let mut user = FileTime { low: 0, high: 0 };
    // SAFETY: the handle is the current process's pseudo-handle, and every
    // pointer is a live, properly aligned FILETIME for this call to fill.
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    };
    if ok == 0 {
        return None;
    }
    let seconds =
        |time: FileTime| (u64::from(time.high) << 32 | u64::from(time.low)) as f64 / 10_000_000.0;
    Some(seconds(kernel) + seconds(user))
}

#[cfg(not(windows))]
fn process_cpu_seconds() -> Option<f64> {
    None
}

fn elapsed_ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

fn timing_fields(reading: Reading) -> String {
    match reading.cpu_ms {
        Some(cpu) => format!("ms={:.3} cpu_ms={:.3}", reading.wall_ms, cpu),
        None => format!("ms={:.3}", reading.wall_ms),
    }
}

/// The signed volume of a triangle mesh, by the divergence theorem.
fn mesh_volume(mesh: &Triangulation) -> f64 {
    let mut six_times = 0.0;
    for &[a, b, c] in &mesh.triangles {
        let a = mesh.positions[a as usize].to_vector();
        let b = mesh.positions[b as usize].to_vector();
        let c = mesh.positions[c as usize].to_vector();
        six_times += a.dot(b.cross(c));
    }
    six_times / 6.0
}

fn diagonal(mesh: &Triangulation) -> f64 {
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for p in &mesh.positions {
        for (axis, value) in [p.x, p.y, p.z].into_iter().enumerate() {
            low[axis] = low[axis].min(value);
            high[axis] = high[axis].max(value);
        }
    }
    let dx = high[0] - low[0];
    let dy = high[1] - low[1];
    let dz = high[2] - low[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

fn relative_difference(value: f64, reference: f64) -> f64 {
    if reference.abs() < f64::MIN_POSITIVE {
        f64::NAN
    } else {
        (value - reference).abs() / reference.abs()
    }
}

/// Counts of the surface kinds `Canonical` carries.
#[derive(Debug, Clone, Copy, Default)]
struct RegionKinds {
    plane: usize,
    cylinder: usize,
    cone: usize,
    sphere: usize,
    torus: usize,
    swept: usize,
    unsurfaced: usize,
    triangles: usize,
}

impl RegionKinds {
    fn add(&mut self, region: &MeshRegion) {
        self.triangles += region.triangles.len();
        match &region.surface {
            Some(Canonical::Plane(_)) => self.plane += 1,
            Some(Canonical::Cylinder(_)) => self.cylinder += 1,
            Some(Canonical::Cone(_)) => self.cone += 1,
            Some(Canonical::Sphere(_)) => self.sphere += 1,
            Some(Canonical::Torus(_)) => self.torus += 1,
            Some(Canonical::Swept(_)) => self.swept += 1,
            None => self.unsurfaced += 1,
        }
    }

    fn total(&self) -> usize {
        self.plane
            + self.cylinder
            + self.cone
            + self.sphere
            + self.torus
            + self.swept
            + self.unsurfaced
    }

    fn fields(&self) -> String {
        format!(
            "regions={} region_triangles={} planes={} cylinders={} cones={} spheres={} \
             tori={} swept={} unsurfaced={}",
            self.total(),
            self.triangles,
            self.plane,
            self.cylinder,
            self.cone,
            self.sphere,
            self.torus,
            self.swept,
            self.unsurfaced
        )
    }
}

fn region_kinds(regions: &MeshRegions) -> RegionKinds {
    let mut kinds = RegionKinds::default();
    for region in regions.regions() {
        kinds.add(&region);
    }
    kinds
}

/// Counts of the surface kinds the built B-rep faces actually carry.
#[derive(Debug, Clone, Copy, Default)]
struct FaceKinds {
    plane: usize,
    cylinder: usize,
    cone: usize,
    sphere: usize,
    torus: usize,
    bspline: usize,
    revolution: usize,
    extrusion: usize,
    trimmed: usize,
    offset: usize,
}

impl FaceKinds {
    fn add(&mut self, surface: &SurfaceGeometry) {
        match surface {
            SurfaceGeometry::Plane(_) => self.plane += 1,
            SurfaceGeometry::Cylinder(_) => self.cylinder += 1,
            SurfaceGeometry::Cone(_) => self.cone += 1,
            SurfaceGeometry::Sphere(_) => self.sphere += 1,
            SurfaceGeometry::Torus(_) => self.torus += 1,
            SurfaceGeometry::BSpline(_) => self.bspline += 1,
            SurfaceGeometry::Revolution(_) => self.revolution += 1,
            SurfaceGeometry::Extrusion(_) => self.extrusion += 1,
            SurfaceGeometry::Trimmed(_) => self.trimmed += 1,
            SurfaceGeometry::Offset(_) => self.offset += 1,
        }
    }

    fn fields(&self) -> String {
        format!(
            "face_planes={} face_cylinders={} face_cones={} face_spheres={} face_tori={} \
             face_bsplines={} face_revolutions={} face_extrusions={} face_trimmed={} \
             face_offsets={}",
            self.plane,
            self.cylinder,
            self.cone,
            self.sphere,
            self.torus,
            self.bspline,
            self.revolution,
            self.extrusion,
            self.trimmed,
            self.offset
        )
    }
}

fn face_kinds(document: &Document, solid: &MeshSolid) -> FaceKinds {
    let model = document.model();
    let mut kinds = FaceKinds::default();
    let Ok(faces) = explore_unique(model, &solid.shape, ShapeType::Face) else {
        return kinds;
    };
    for face in faces {
        let Some(node) = model.node(&face) else {
            continue;
        };
        let Some(data) = node.data().as_face() else {
            continue;
        };
        if let Some(surface) = model.geometry().surface(data.surface) {
            kinds.add(surface);
        }
    }
    kinds
}

fn report_fields(solid: &MeshSolid) -> String {
    let report = &solid.report;
    format!(
        "faces={} curved_faces={} patch_faces={} curved_faceted={} fallbacks={} \
         closed={} shells={} triangles={} vertices_welded={} degenerate_dropped={} \
         duplicates_dropped={} windings_flipped={} coplanar_distance={:.9e} \
         coplanar_distance_raised={} recognition_withdrawn={}",
        report.faces,
        report.curved_faces,
        report.patch_faces,
        report.curved_faceted,
        report.fallbacks.len(),
        solid.closed,
        report.shells,
        report.triangles,
        report.vertices_welded,
        report.degenerate_dropped,
        report.duplicates_dropped,
        report.windings_flipped,
        solid.coplanar_distance,
        report.coplanar_distance_raised,
        report.recognition_withdrawn,
    )
}

/// A built solid, kept long enough to report on it.
struct Built {
    document: Document,
    solid: MeshSolid,
    face_kinds: FaceKinds,
    shape_faces: usize,
}

fn built(document: Document, solid: MeshSolid) -> Built {
    let face_kinds = face_kinds(&document, &solid);
    let shape_faces = explore_unique(document.model(), &solid.shape, ShapeType::Face)
        .map(|faces| faces.len())
        .unwrap_or(0);
    Built {
        document,
        solid,
        face_kinds,
        shape_faces,
    }
}

fn volume_of(built: &Built, tol: Tolerances) -> Result<f64, String> {
    volume_properties(
        built.document.model(),
        &built.solid.shape,
        Deflection::default(),
        tol,
    )
    .map(|properties| properties.mass)
    .map_err(|error| error.to_string())
}

/// Which of the four proxy methods a run uses.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Method {
    Triangles,
    Error,
    Verified,
}

impl Method {
    const fn label(self) -> &'static str {
        match self {
            Self::Triangles => "triangles",
            Self::Error => "error",
            Self::Verified => "verified",
        }
    }
}

/// One coarse proxy to test.
#[derive(Debug, Clone, Copy)]
struct TargetSpec {
    method: Method,
    /// Triangle count for `Triangles`, a distance ratio for `Error` and
    /// `Verified`.
    value: f64,
}

impl TargetSpec {
    fn label(self) -> String {
        match self.method {
            Method::Triangles => format!("{}:{}", self.method.label(), self.value as usize),
            Method::Error | Method::Verified => {
                format!("{}:{:.6e}", self.method.label(), self.value)
            }
        }
    }

    fn target(self, diagonal: f64) -> Target {
        match self.method {
            Method::Triangles => Target::Triangles(self.value as usize),
            Method::Error => Target::Error(diagonal * self.value),
            Method::Verified => Target::Verified {
                tolerance: diagonal * self.value,
                share: 0.999,
                max_triangles: None,
            },
        }
    }
}

/// Aggregate of the exact refit attempt for one proxy surface kind.
#[derive(Debug, Clone, Copy, Default)]
struct RefitKind {
    regions: usize,
    with_points: usize,
    tried: usize,
    ok: usize,
    kind_matches: usize,
    mismatched: usize,
    failed: usize,
    unsupported: usize,
    samples: usize,
    worst_before: f64,
    worst_after: f64,
    holds_before: usize,
    holds_after: usize,
    ms: f64,
}

/// What carrying the proxy's regions back to the original mesh gave.
#[derive(Debug, Clone, Default)]
struct CarryBack {
    source_vertices: usize,
    mapping_len: usize,
    mapped: usize,
    mapped_none: usize,
    single_region: usize,
    multi_region: usize,
    no_region: usize,
    regions: usize,
    regions_with_vertices: usize,
    triangles: usize,
    triangles_same: usize,
    triangles_majority: usize,
    triangles_none: usize,
    area_same: f64,
    area_majority: f64,
    area_none: f64,
    /// Triangles labelled by the nearest proxy triangle, through a public
    /// `Bvh` over the welded proxy mesh.
    nearest_labeled: usize,
    nearest_consistent: usize,
    nearest_area_consistent: f64,
    nearest_total_area: f64,
    nearest_max_distance: f64,
    nearest_sum_distance: f64,
    nearest_within_error: usize,
    nearest_above_error: usize,
    refit: [RefitKind; 6],
}

impl CarryBack {
    fn fields(&self) -> String {
        // `area_majority` is the whole labelled area: it was incremented by
        // `area_same` after the loop, so adding `area_same` again here would
        // count those triangles twice.
        let total_area = self.area_majority + self.area_none;
        let share = |area: f64| {
            if total_area.abs() < f64::MIN_POSITIVE {
                f64::NAN
            } else {
                area / total_area
            }
        };
        format!(
            "source_vertices={} mapping_len={} mapped={} mapped_none={} \
             vertex_single_region={} vertex_multi_region={} vertex_no_region={} \
             regions={} regions_with_vertices={} triangles={} tri_same={} \
             tri_labeled={} tri_none={} area_same={:.6e} area_labeled={:.6e} \
             area_none={:.6e} area_same_share={:.6} area_labeled_share={:.6} \
             area_none_share={:.6} nearest_labeled={} nearest_consistent={} \
             nearest_area_consistent={:.6e} nearest_area_share={:.6} \
             nearest_max_distance={:.6e} nearest_mean_distance={:.6e} \
             nearest_within_error={} nearest_above_error={}",
            self.source_vertices,
            self.mapping_len,
            self.mapped,
            self.mapped_none,
            self.single_region,
            self.multi_region,
            self.no_region,
            self.regions,
            self.regions_with_vertices,
            self.triangles,
            self.triangles_same,
            self.triangles_majority,
            self.triangles_none,
            self.area_same,
            self.area_majority,
            self.area_none,
            share(self.area_same),
            share(self.area_majority),
            share(self.area_none),
            self.nearest_labeled,
            self.nearest_consistent,
            self.nearest_area_consistent,
            if self.nearest_total_area.abs() < f64::MIN_POSITIVE {
                f64::NAN
            } else {
                self.nearest_area_consistent / self.nearest_total_area
            },
            self.nearest_max_distance,
            if self.nearest_labeled == 0 {
                f64::NAN
            } else {
                self.nearest_sum_distance / self.nearest_labeled as f64
            },
            self.nearest_within_error,
            self.nearest_above_error
        )
    }
}

const KIND_NAMES: [&str; 6] = ["plane", "cylinder", "cone", "sphere", "torus", "swept"];

fn canonical_index(surface: &Canonical) -> usize {
    match surface {
        Canonical::Plane(_) => 0,
        Canonical::Cylinder(_) => 1,
        Canonical::Cone(_) => 2,
        Canonical::Sphere(_) => 3,
        Canonical::Torus(_) => 4,
        Canonical::Swept(_) => 5,
    }
}

fn triangle_area(mesh: &Triangulation, triangle: [u32; 3]) -> f64 {
    let [a, b, c] = triangle.map(|v| mesh.positions[v as usize]);
    0.5 * (b - a).cross(c - a).magnitude()
}

fn triangle_normal(mesh: &Triangulation, triangle: [u32; 3]) -> Vector {
    let [a, b, c] = triangle.map(|v| mesh.positions[v as usize]);
    (b - a).cross(c - a)
}

fn majority(labels: [Option<usize>; 3]) -> Option<usize> {
    for first in 0..3 {
        let Some(label) = labels[first] else {
            continue;
        };
        if labels.iter().filter(|other| **other == Some(label)).count() >= 2 {
            return Some(label);
        }
    }
    None
}

fn worst_distance(surface: &Canonical, points: &[Point]) -> f64 {
    points
        .iter()
        .map(|point| surface.distance_to(*point))
        .fold(0.0, f64::max)
}

/// Carry the proxy's region labels back to the original mesh and refit every
/// proxy surface to the original vertices.
///
/// `flat` is the original mesh's coplanar distance, used as the tolerance a
/// refit must meet. `None` falls back to the proxy's own distance.
fn carry_back(
    original: &Triangulation,
    simplified: &ogeom::mesh::Simplified,
    regions: &MeshRegions,
    flat: Option<f64>,
    tol: Tolerances,
) -> CarryBack {
    let list = regions.regions();
    let mut out = CarryBack {
        source_vertices: original.positions.len(),
        mapping_len: simplified.result_vertex.len(),
        regions: list.len(),
        triangles: original.triangles.len(),
        ..CarryBack::default()
    };

    // Each welded point belongs to how many proxy regions? A point used by
    // two regions lies on a region boundary and cannot name one region.
    let mut owner: Vec<Option<usize>> = vec![None; regions.points().len()];
    let mut ambiguous = vec![false; regions.points().len()];
    for (index, region) in list.iter().enumerate() {
        for &triangle in &region.triangles {
            let corners = regions.triangles()[triangle];
            for corner in corners {
                match owner[corner as usize] {
                    None => owner[corner as usize] = Some(index),
                    Some(previous) if previous != index => ambiguous[corner as usize] = true,
                    Some(_) => {}
                }
            }
        }
    }

    // Original vertex -> proxy region, through simplify's result_vertex and
    // MeshRegions::vertex_of. Vertices merged onto a region boundary get no
    // label, as do vertices the mapping did not keep.
    let mut vertex_region: Vec<Option<usize>> = vec![None; original.positions.len()];
    for (source, result) in simplified.result_vertex.iter().enumerate() {
        let Some(result) = result else {
            out.mapped_none += 1;
            continue;
        };
        out.mapped += 1;
        let Some(welded) = regions.vertex_of(*result as usize) else {
            continue;
        };
        let welded = welded as usize;
        if welded >= owner.len() || ambiguous[welded] {
            out.multi_region += 1;
            continue;
        }
        match owner[welded] {
            Some(index) => {
                if source < vertex_region.len() {
                    vertex_region[source] = Some(index);
                    out.single_region += 1;
                }
            }
            None => out.no_region += 1,
        }
    }

    // A triangle takes the label at least two of its corners agree on. Its
    // area says how much of the surface that label actually covers.
    let mut majority_label = vec![None; original.triangles.len()];
    for (index, &triangle) in original.triangles.iter().enumerate() {
        let labels = triangle.map(|v| vertex_region[v as usize]);
        let area = triangle_area(original, triangle);
        if labels[0].is_some() && labels[0] == labels[1] && labels[1] == labels[2] {
            out.triangles_same += 1;
            out.area_same += area;
            majority_label[index] = labels[0];
        } else if let Some(label) = majority(labels) {
            out.triangles_majority += 1;
            out.area_majority += area;
            majority_label[index] = Some(label);
        } else {
            out.triangles_none += 1;
            out.area_none += area;
        }
    }
    out.triangles_majority += out.triangles_same;
    out.area_majority += out.area_same;

    // The direct vertex map above needs a proxy vertex that is interior to one
    // region. A coarse proxy made of one triangle per patch has none, so also
    // try the public nearest-triangle route: a `Bvh` over the proxy's welded
    // triangles, each original triangle labelled by the region of the proxy
    // triangle nearest its centre. `MeshRegions::region_of` names that region.
    let welded = Triangulation {
        positions: regions.points().to_vec(),
        triangles: regions.triangles().to_vec(),
        ..Triangulation::new()
    };
    let highest = list
        .iter()
        .map(|region| region.id.index())
        .max()
        .unwrap_or(0);
    let mut region_index = vec![usize::MAX; highest + 1];
    for (index, region) in list.iter().enumerate() {
        region_index[region.id.index()] = index;
    }
    let mut nearest_label: Vec<Option<usize>> = vec![None; original.triangles.len()];
    let nearest_bound = simplified.error.max(tol.confusion());
    if let Ok(bvh) = Bvh::build(&welded) {
        let centres: Vec<Point> = original
            .triangles
            .iter()
            .map(|&[a, b, c]| {
                let a = original.positions[a as usize];
                let b = original.positions[b as usize];
                let c = original.positions[c as usize];
                Point::new(
                    (a.x + b.x + c.x) / 3.0,
                    (a.y + b.y + c.y) / 3.0,
                    (a.z + b.z + c.z) / 3.0,
                )
            })
            .collect();
        for (index, hit) in bvh
            .nearest_many(&centres, f64::INFINITY)
            .into_iter()
            .enumerate()
        {
            let Some(hit) = hit else {
                continue;
            };
            out.nearest_max_distance = out.nearest_max_distance.max(hit.distance);
            out.nearest_sum_distance += hit.distance;
            if hit.distance <= nearest_bound {
                out.nearest_within_error += 1;
            } else {
                out.nearest_above_error += 1;
            }
            let Some(id) = regions.region_of(hit.triangle as usize) else {
                continue;
            };
            let Some(&label) = region_index.get(id.index()) else {
                continue;
            };
            if label != usize::MAX {
                nearest_label[index] = Some(label);
                out.nearest_labeled += 1;
            }
        }
    }

    // A vertex keeps a label only where every triangle using it agrees: a
    // crease or a region boundary vertex is ambiguous and is left out.
    let mut vertex_label: Vec<Option<usize>> = vec![None; original.positions.len()];
    let mut vertex_seen = vec![false; original.positions.len()];
    for (index, &triangle) in original.triangles.iter().enumerate() {
        let label = nearest_label[index];
        for corner in triangle {
            let vertex = corner as usize;
            if !vertex_seen[vertex] {
                vertex_seen[vertex] = true;
                vertex_label[vertex] = label;
            } else if vertex_label[vertex] != label {
                vertex_label[vertex] = None;
            }
        }
    }

    // How much original area is labelled the same at all three corners.
    for (index, &triangle) in original.triangles.iter().enumerate() {
        let area = triangle_area(original, triangle);
        out.nearest_total_area += area;
        let Some(label) = nearest_label[index] else {
            continue;
        };
        if triangle
            .iter()
            .all(|corner| vertex_label[*corner as usize] == Some(label))
        {
            out.nearest_consistent += 1;
            out.nearest_area_consistent += area;
        }
    }

    // Region normals at the original vertices, from triangles whose nearest
    // label is that region. Area-weighted, then normalized per sample.
    let mut samples_by_position: HashMap<(usize, u64, u64, u64), Vector> = HashMap::new();
    for (index, &triangle) in original.triangles.iter().enumerate() {
        let Some(label) = nearest_label[index] else {
            continue;
        };
        let normal = triangle_normal(original, triangle);
        for corner in triangle {
            let point = original.positions[corner as usize];
            let key = (
                label,
                point.x.to_bits(),
                point.y.to_bits(),
                point.z.to_bits(),
            );
            *samples_by_position.entry(key).or_insert(Vector::ZERO) += normal;
        }
    }

    let mut points: Vec<Vec<Point>> = vec![Vec::new(); list.len()];
    let mut samples: Vec<Vec<Vector>> = vec![Vec::new(); list.len()];
    for ((label, x, y, z), normal) in samples_by_position {
        let magnitude = normal.magnitude();
        if magnitude <= f64::MIN_POSITIVE {
            continue;
        }
        points[label].push(Point::new(
            f64::from_bits(x),
            f64::from_bits(y),
            f64::from_bits(z),
        ));
        samples[label].push(normal * (1.0 / magnitude));
    }

    let tolerance = flat.unwrap_or_else(|| regions.distance());

    for (index, region) in list.iter().enumerate() {
        let kind = region.surface.as_ref().map(canonical_index);
        let Some(kind) = kind else {
            continue;
        };
        let stat = &mut out.refit[kind];
        stat.regions += 1;
        if points[index].is_empty() {
            continue;
        }
        stat.with_points += 1;
        out.regions_with_vertices += 1;
        let before = worst_distance(
            region.surface.as_ref().expect("kind came from a surface"),
            &points[index],
        );
        stat.worst_before = stat.worst_before.max(before);
        if before <= tolerance {
            stat.holds_before += 1;
        }
        stat.samples += points[index].len();

        // A swept/patch surface has no public refit from points alone.
        if kind == 5 {
            stat.unsupported += 1;
            continue;
        }
        if points[index].len() < 3 || points[index].len() != samples[index].len() {
            stat.failed += 1;
            continue;
        }

        let start = Instant::now();
        match recognize_points(&points[index], &samples[index], tolerance, tol) {
            Ok(Some(recognized)) => {
                let after = recognized.deviation;
                stat.worst_after = stat.worst_after.max(after);
                if after <= tolerance {
                    stat.holds_after += 1;
                }
                stat.tried += 1;
                stat.ok += 1;
                if canonical_index(&recognized.surface) == kind {
                    stat.kind_matches += 1;
                } else {
                    stat.mismatched += 1;
                }
            }
            Ok(None) => {
                stat.tried += 1;
                stat.failed += 1;
            }
            Err(_) => {
                stat.tried += 1;
                stat.failed += 1;
            }
        }
        stat.ms += elapsed_ms(start);
    }

    out
}

fn refit_fields(kind: &RefitKind) -> String {
    let mean_ms = if kind.tried == 0 {
        f64::NAN
    } else {
        kind.ms / kind.tried as f64
    };
    format!(
        "regions={} with_points={} samples={} tried={} ok={} kind_matches={} \
         mismatched={} failed={} unsupported={} holds_before={} holds_after={} \
         worst_before={:.6e} worst_after={:.6e} ms={:.3} mean_ms={:.3}",
        kind.regions,
        kind.with_points,
        kind.samples,
        kind.tried,
        kind.ok,
        kind.kind_matches,
        kind.mismatched,
        kind.failed,
        kind.unsupported,
        kind.holds_before,
        kind.holds_after,
        kind.worst_before,
        kind.worst_after,
        kind.ms,
        mean_ms
    )
}

/// One proxy: decimated, recognized, carried back and refitted.
fn run_proxy(
    original: &Triangulation,
    original_mesh_volume: f64,
    spec: TargetSpec,
    diagonal: f64,
    options: &MeshSolidOptions,
    tol: Tolerances,
    full_volume: Option<f64>,
    full_flat: Option<f64>,
    widen: f64,
) {
    let target = spec.label();
    let simplify_start = StageStart::now();
    let simplified = match simplify(original, spec.target(diagonal), tol) {
        Ok(simplified) => simplified,
        Err(error) => {
            println!(
                "proxy target={target} simplify error={:?} {}",
                error.to_string(),
                timing_fields(simplify_start.elapsed())
            );
            return;
        }
    };
    let simplify_time = simplify_start.elapsed();
    let proxy = &simplified.mesh;
    let proxy_mesh_volume = mesh_volume(proxy);
    println!(
        "proxy target={target} simplify {} triangles={} error={:.6e} target_met={} \
         collapsed={} mesh_volume={:.9} mesh_volume_vs_original={:.6e} closed={}",
        timing_fields(simplify_time),
        proxy.triangles.len(),
        simplified.error,
        simplified.target_met,
        simplified.collapsed,
        proxy_mesh_volume,
        relative_difference(proxy_mesh_volume, original_mesh_volume),
        proxy.is_closed()
    );
    if proxy.triangles.is_empty() {
        return;
    }

    // Recognition's distance is the original mesh's coplanar scatter, far
    // below the error a coarse proxy introduces. `--widen` asks whether the
    // proxy recognizes its surfaces again once that distance covers the
    // decimation error, and says so in the output.
    let mut proxy_options = *options;
    if widen > 0.0 {
        let distance = (simplified.error * widen).max(diagonal * 1e-6);
        proxy_options.coplanar_distance = Some(distance);
        println!(
            "proxy target={target} widen factor={widen:.3} proxy_coplanar_distance={distance:.6e}"
        );
    }

    // The engine's call, literally: solid_from_mesh on the proxy. This is
    // the number the product would pay if it built the proxy.
    let solid_start = StageStart::now();
    let mut document = Document::new();
    let solid_built = match solid_from_mesh(document.model_mut(), proxy, &proxy_options, tol) {
        Ok(solid) => built(document, solid),
        Err(error) => {
            println!(
                "proxy target={target} solid_from_mesh error={:?} {}",
                error.to_string(),
                timing_fields(solid_start.elapsed())
            );
            return;
        }
    };
    let solid_time = solid_start.elapsed();
    let solid_volume = volume_of(&solid_built, tol).ok();
    println!(
        "proxy target={target} solid_from_mesh {} shape_faces={} {} {} volume={} \
         volume_vs_original_mesh={} volume_vs_full={}",
        timing_fields(solid_time),
        solid_built.shape_faces,
        report_fields(&solid_built.solid),
        solid_built.face_kinds.fields(),
        solid_volume.map_or_else(|| "none".to_string(), |v| format!("{v:.9}")),
        solid_volume.map_or(f64::NAN, |v| relative_difference(v, original_mesh_volume)),
        match (solid_volume, full_volume) {
            (Some(v), Some(full)) => format!("{:.6e}", relative_difference(v, full)),
            _ => "none".to_string(),
        }
    );

    // The region split on the same proxy: needed for surface kinds and for
    // carrying labels back. Timed separately from solid_from_mesh above.
    let find_start = StageStart::now();
    let found = match MeshRegions::find(proxy, &proxy_options, tol) {
        Ok(found) => found,
        Err(error) => {
            println!(
                "proxy target={target} regions_find error={:?} {}",
                error.to_string(),
                timing_fields(find_start.elapsed())
            );
            return;
        }
    };
    let find_time = find_start.elapsed();
    let kinds = region_kinds(&found);
    println!(
        "proxy target={target} regions_find {} distance={:.6e} {}",
        timing_fields(find_time),
        found.distance(),
        kinds.fields()
    );

    let build_start = StageStart::now();
    let mut build_document = Document::new();
    match found.build(build_document.model_mut()) {
        Ok(solid) => {
            let build_time = build_start.elapsed();
            let regions_built = built(build_document, solid);
            println!(
                "proxy target={target} regions_build {} shape_faces={} {} {}",
                timing_fields(build_time),
                regions_built.shape_faces,
                report_fields(&regions_built.solid),
                regions_built.face_kinds.fields()
            );
        }
        Err(error) => {
            println!(
                "proxy target={target} regions_build error={:?} {}",
                error.to_string(),
                timing_fields(build_start.elapsed())
            );
        }
    }

    let carry = carry_back(original, &simplified, &found, full_flat, tol);
    println!("proxy target={target} carryback {}", carry.fields());
    for (index, stat) in carry.refit.iter().enumerate() {
        if stat.regions == 0 {
            continue;
        }
        println!(
            "proxy target={target} refit kind={} {}",
            KIND_NAMES[index],
            refit_fields(stat)
        );
    }
}

fn run_full(
    mesh: &Triangulation,
    mesh_volume_value: f64,
    options: &MeshSolidOptions,
    tol: Tolerances,
) -> (Option<f64>, Option<f64>) {
    let find_start = StageStart::now();
    let regions = match MeshRegions::find(mesh, options, tol) {
        Ok(regions) => regions,
        Err(error) => {
            println!(
                "full regions_find error={:?} {}",
                error.to_string(),
                timing_fields(find_start.elapsed())
            );
            return (None, None);
        }
    };
    let find_time = find_start.elapsed();
    let kinds = region_kinds(&regions);
    let flat = regions.distance();
    println!(
        "full regions_find {} distance={:.6e} {}",
        timing_fields(find_time),
        flat,
        kinds.fields()
    );

    let build_start = StageStart::now();
    let mut document = Document::new();
    let solid = match regions.build(document.model_mut()) {
        Ok(solid) => solid,
        Err(error) => {
            println!(
                "full regions_build error={:?} {}",
                error.to_string(),
                timing_fields(build_start.elapsed())
            );
            return (None, Some(flat));
        }
    };
    let build_time = build_start.elapsed();
    let built = built(document, solid);
    let volume_start = Instant::now();
    let volume = volume_of(&built, tol).ok();
    println!(
        "full regions_build {} shape_faces={} {} {}",
        timing_fields(build_time),
        built.shape_faces,
        report_fields(&built.solid),
        built.face_kinds.fields()
    );
    println!(
        "full volume ms={:.3} value={} mesh_value={:.9} mesh_relative={}",
        elapsed_ms(volume_start),
        volume.map_or_else(|| "none".to_string(), |v| format!("{v:.9}")),
        mesh_volume_value,
        volume.map_or(f64::NAN, |v| relative_difference(v, mesh_volume_value))
    );
    (volume, Some(flat))
}

fn main() -> ExitCode {
    let started = Instant::now();
    let mut path: Option<String> = None;
    let mut targets: Option<Vec<usize>> = None;
    let mut error_ratios: Option<Vec<f64>> = None;
    let mut verified_ratios: Option<Vec<f64>> = None;
    let mut full = true;
    let mut full_only = false;
    let mut threads = 1_usize;
    let mut widen = 0.0_f64;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                usage();
                return ExitCode::SUCCESS;
            }
            "--targets" => {
                let Some(value) = args.next() else {
                    eprintln!("--targets needs a comma-separated list");
                    return ExitCode::FAILURE;
                };
                match parse_counts(&value) {
                    Some(list) => targets = Some(list),
                    None if value.trim().eq_ignore_ascii_case("none") => {
                        targets = Some(Vec::new());
                    }
                    None => {
                        eprintln!("--targets needs positive triangle counts, not {value:?}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            "--error-ratios" => {
                let Some(value) = args.next() else {
                    eprintln!("--error-ratios needs a comma-separated list");
                    return ExitCode::FAILURE;
                };
                match parse_ratios(&value) {
                    Some(list) => error_ratios = Some(list),
                    None => {
                        eprintln!("--error-ratios needs positive distances, not {value:?}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            "--verified-ratios" => {
                let Some(value) = args.next() else {
                    eprintln!("--verified-ratios needs a comma-separated list");
                    return ExitCode::FAILURE;
                };
                match parse_ratios(&value) {
                    Some(list) => verified_ratios = Some(list),
                    None => {
                        eprintln!("--verified-ratios needs positive distances, not {value:?}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            "--no-full" => full = false,
            "--full-only" => {
                full = true;
                full_only = true;
            }
            "--widen" => {
                let Some(value) = args.next() else {
                    eprintln!("--widen needs a factor");
                    return ExitCode::FAILURE;
                };
                match value.parse::<f64>() {
                    Ok(factor) if factor.is_finite() && factor >= 0.0 => widen = factor,
                    _ => {
                        eprintln!("--widen needs a non-negative factor, not {value:?}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            "--threads" => {
                let Some(value) = args.next() else {
                    eprintln!("--threads needs a count");
                    return ExitCode::FAILURE;
                };
                match value.parse::<usize>() {
                    Ok(count) if count > 0 => threads = count,
                    _ => {
                        eprintln!("--threads needs a positive count, not {value:?}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            other if other.starts_with("--") => {
                eprintln!("unknown option {other:?}");
                usage();
                return ExitCode::FAILURE;
            }
            other => {
                if path.is_some() {
                    eprintln!("only one STL path is profiled at a time");
                    return ExitCode::FAILURE;
                }
                path = Some(other.to_string());
            }
        }
    }

    let Some(path) = path else {
        usage();
        return ExitCode::FAILURE;
    };
    let targets = targets.unwrap_or_else(|| vec![20_000, 50_000, 100_000]);
    let error_ratios = error_ratios.unwrap_or_default();
    let verified_ratios = verified_ratios.unwrap_or_default();
    let target_count = targets.len() + error_ratios.len() + verified_ratios.len();

    ogeom::core::parallel::set_threads(threads);
    println!(
        "engine version={} ogeom={} threads={threads}",
        env!("CARGO_PKG_VERSION"),
        ogeom::VERSION
    );

    let io_start = Instant::now();
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            println!("input file={path:?} error={:?}", error.to_string());
            return ExitCode::FAILURE;
        }
    };
    println!(
        "input file={path:?} bytes={} io_ms={:.3}",
        bytes.len(),
        elapsed_ms(io_start)
    );

    let tol = Tolerances::millimetres();
    let read_start = StageStart::now();
    let stl_mesh = match stl::read_with_quantum(&bytes, tol) {
        Ok(mesh) => mesh,
        Err(error) => {
            println!(
                "read error={:?} {}",
                error.to_string(),
                timing_fields(read_start.elapsed())
            );
            return ExitCode::FAILURE;
        }
    };
    let read_time = read_start.elapsed();
    let original_mesh_volume = mesh_volume(&stl_mesh.mesh);
    let diagonal = diagonal(&stl_mesh.mesh);
    println!(
        "read {} triangles={} positions={} quantum={:.3e} mesh_volume={:.9} \
         diagonal={:.6e} closed={}",
        timing_fields(read_time),
        stl_mesh.mesh.triangles.len(),
        stl_mesh.mesh.positions.len(),
        stl_mesh.quantum,
        original_mesh_volume,
        diagonal,
        stl_mesh.mesh.is_closed()
    );
    if stl_mesh.mesh.triangles.is_empty() {
        println!("read error=\"the STL has no triangles\"");
        return ExitCode::FAILURE;
    }

    let mut options = MeshSolidOptions::default();
    options.quantum = Some(stl_mesh.quantum);

    let (full_volume, full_flat) = if full {
        run_full(&stl_mesh.mesh, original_mesh_volume, &options, tol)
    } else {
        (None, None)
    };

    if full_only {
        println!("total ms={:.3} targets=0 errors=0", elapsed_ms(started));
        return ExitCode::SUCCESS;
    }

    for count in targets {
        run_proxy(
            &stl_mesh.mesh,
            original_mesh_volume,
            TargetSpec {
                method: Method::Triangles,
                value: count as f64,
            },
            diagonal,
            &options,
            tol,
            full_volume,
            full_flat,
            widen,
        );
    }
    for ratio in error_ratios {
        run_proxy(
            &stl_mesh.mesh,
            original_mesh_volume,
            TargetSpec {
                method: Method::Error,
                value: ratio,
            },
            diagonal,
            &options,
            tol,
            full_volume,
            full_flat,
            widen,
        );
    }
    for ratio in verified_ratios {
        run_proxy(
            &stl_mesh.mesh,
            original_mesh_volume,
            TargetSpec {
                method: Method::Verified,
                value: ratio,
            },
            diagonal,
            &options,
            tol,
            full_volume,
            full_flat,
            widen,
        );
    }

    println!(
        "total ms={:.3} targets={target_count} errors=0",
        elapsed_ms(started)
    );
    ExitCode::SUCCESS
}

fn parse_counts(value: &str) -> Option<Vec<usize>> {
    let list: Vec<usize> = value
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    (!list.is_empty() && list.iter().all(|count| *count > 0)).then_some(list)
}

fn parse_ratios(value: &str) -> Option<Vec<f64>> {
    let list: Vec<f64> = value
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    (!list.is_empty() && list.iter().all(|ratio| ratio.is_finite() && *ratio > 0.0)).then_some(list)
}

fn usage() {
    eprintln!(
        "usage: proxy [--targets 20000,50000,100000|none] [--error-ratios R,...] \
         [--verified-ratios R,...] [--no-full] [--full-only] [--widen F] \
         [--threads N] input.stl\n\
         \n\
         Decimates the mesh and builds a solid from each proxy, then compares\n\
         its faces, surface kinds and volume with full recognition on the\n\
         original. `--error-ratios` and `--verified-ratios` are fractions of\n\
         the mesh's bounding-box diagonal; `--widen` sets the proxy's\n\
         coplanar distance to that factor times the decimation error;\n\
         `--no-full` skips the expensive original run and `--full-only` runs\n\
         nothing else. One key=value line is printed per stage."
    );
}
