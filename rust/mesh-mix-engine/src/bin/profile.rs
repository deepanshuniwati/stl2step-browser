//! Native profiling harness for the STL-to-B-rep engine.
//!
//! One `key=value` line is printed per stage, so the numbers can be collected
//! by a shell, a spreadsheet or a benchmark script. This binary does not
//! change conversion behaviour: it reads a mesh and runs the same `ogeom`
//! calls the library runs, one at a time, so the cost of each step can be
//! told apart.
//!
//! The engine's own default call is `solid_from_mesh` with
//! `MeshSolidOptions::default()` and `quantum` set from the STL reader. That
//! call is reported as `options=default_quantum`; `options=default` is the
//! literal default, with no encoding quantum, and the three `*_off` rows
//! each change one field of that literal default. `regions_find` and
//! `regions_build` split the same work `solid_from_mesh` does at the two
//! public steps of `MeshRegions`.

use std::env;
use std::fs;
use std::process::ExitCode;
use std::time::Instant;

use ogeom::algo::{
    Canonical, MeshRegions, MeshSolid, MeshSolidOptions, solid_from_mesh, volume_properties,
};
use ogeom::core::Tolerances;
use ogeom::doc::Document;
use ogeom::io::stl;
use ogeom::mesh::Deflection;
use ogeom::topo::{ShapeType, Triangulation, explore_unique};

/// One way of calling `solid_from_mesh`.
#[derive(Clone, Copy)]
enum Variant {
    /// `MeshSolidOptions::default()`, literally.
    Default,
    /// The default, with the STL reader's encoding quantum: the engine's call.
    DefaultQuantum,
    /// The literal default with `sweeps: false`.
    NoSweeps,
    /// The literal default with `patches: false`.
    NoPatches,
    /// The literal default with `recognize: false`.
    NoRecognize,
}

const VARIANTS: [Variant; 5] = [
    Variant::Default,
    Variant::DefaultQuantum,
    Variant::NoSweeps,
    Variant::NoPatches,
    Variant::NoRecognize,
];

impl Variant {
    /// The name accepted by `--only`.
    const fn selector(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::DefaultQuantum => "quantum",
            Self::NoSweeps => "sweeps",
            Self::NoPatches => "patches",
            Self::NoRecognize => "recognize",
        }
    }

    /// The name printed in `options=`.
    const fn label(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::DefaultQuantum => "default_quantum",
            Self::NoSweeps => "sweeps_off",
            Self::NoPatches => "patches_off",
            Self::NoRecognize => "recognize_off",
        }
    }

    fn options(self, quantum: f64) -> MeshSolidOptions {
        let mut options = MeshSolidOptions::default();
        match self {
            Self::Default => {}
            Self::DefaultQuantum => options.quantum = Some(quantum),
            Self::NoSweeps => options.sweeps = false,
            Self::NoPatches => options.patches = false,
            Self::NoRecognize => options.recognize = false,
        }
        options
    }
}

/// One measurement: the wall clock the user feels, and the processor time
/// the work took across every thread the kernel used.
#[derive(Clone, Copy)]
struct Reading {
    wall_ms: f64,
    cpu_ms: Option<f64>,
}

/// The start of a stage, for both clocks.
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

/// The CPU time this process has used, from Windows' process times. On a
/// target without that call the harness reports wall time alone.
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

fn median(values: &[f64]) -> f64 {
    if values.is_empty() {
        return f64::NAN;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let middle = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        sorted[middle]
    } else {
        (sorted[middle - 1] + sorted[middle]) / 2.0
    }
}

/// Timings of one stage over its repeats.
#[derive(Default)]
struct StageTimes {
    wall: Vec<f64>,
    cpu: Vec<f64>,
}

impl StageTimes {
    fn record(&mut self, reading: Reading) {
        self.wall.push(reading.wall_ms);
        if let Some(cpu_ms) = reading.cpu_ms {
            self.cpu.push(cpu_ms);
        }
    }

    fn field(&self) -> String {
        format!(
            "ms={:.3} cpu_ms={:.3} runs={} ms_min={:.3} ms_max={:.3}",
            median(&self.wall),
            median(&self.cpu),
            self.wall.len(),
            self.wall.iter().copied().fold(f64::INFINITY, f64::min),
            self.wall.iter().copied().fold(f64::NEG_INFINITY, f64::max)
        )
    }
}

/// A built solid, kept long enough to report on it.
struct Built {
    document: Document,
    solid: MeshSolid,
    shape_faces: usize,
    face_query_ms: f64,
}

fn elapsed_ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

/// The signed volume of the triangle mesh, by the divergence theorem: an
/// independent number to compare the B-rep volume with.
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

fn count_shape_faces(built: &mut Built) {
    let start = Instant::now();
    built.shape_faces = explore_unique(built.document.model(), &built.solid.shape, ShapeType::Face)
        .map(|faces| faces.len())
        .unwrap_or(0);
    built.face_query_ms = elapsed_ms(start);
}

/// `solid_from_mesh`, then the face count of the shape it built.
fn build(
    mesh: &Triangulation,
    options: &MeshSolidOptions,
    tol: Tolerances,
) -> Result<Built, String> {
    let mut document = Document::new();
    let solid = solid_from_mesh(document.model_mut(), mesh, options, tol)
        .map_err(|error| error.to_string())?;
    let mut built = Built {
        document,
        solid,
        shape_faces: 0,
        face_query_ms: 0.0,
    };
    count_shape_faces(&mut built);
    Ok(built)
}

fn report_fields(solid: &MeshSolid) -> String {
    let report = &solid.report;
    format!(
        "faces={} curved_faces={} patch_faces={} curved_faceted={} fallbacks={} \
         closed={} shells={} triangles={} vertices_welded={} degenerate_dropped={} \
         duplicates_dropped={} windings_flipped={} coplanar_distance={:.9e} \
         coplanar_distance_raised={}",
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
    )
}

/// Count the regions by the kind of surface recognition put on each.
fn region_kinds(regions: &MeshRegions) -> (usize, usize, [usize; 7]) {
    let list = regions.regions();
    let mut kinds = [0_usize; 7];
    for region in &list {
        let slot = match &region.surface {
            Some(Canonical::Plane(_)) => 0,
            Some(Canonical::Cylinder(_)) => 1,
            Some(Canonical::Cone(_)) => 2,
            Some(Canonical::Sphere(_)) => 3,
            Some(Canonical::Torus(_)) => 4,
            Some(Canonical::Swept(_)) => 5,
            None => 6,
        };
        kinds[slot] += 1;
    }
    (
        list.len(),
        list.iter().map(|region| region.triangles.len()).sum(),
        kinds,
    )
}

fn main() -> ExitCode {
    let started = Instant::now();
    let mut path: Option<String> = None;
    let mut runs = 1_usize;
    let mut threads = 1_usize;
    let mut only: Option<Vec<String>> = None;
    let mut errors = 0_usize;

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                usage();
                return ExitCode::SUCCESS;
            }
            "--repeat" => {
                let Some(value) = args.next() else {
                    eprintln!("--repeat needs a count");
                    return ExitCode::FAILURE;
                };
                match value.parse::<usize>() {
                    Ok(count) if count > 0 => runs = count,
                    _ => {
                        eprintln!("--repeat needs a positive count, not {value:?}");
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
            "--only" => {
                let Some(value) = args.next() else {
                    eprintln!("--only needs a comma-separated list");
                    return ExitCode::FAILURE;
                };
                only = Some(
                    value
                        .split(',')
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .map(str::to_string)
                        .collect(),
                );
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
    let wanted = |name: &str| {
        only.as_ref()
            .is_none_or(|names| names.iter().any(|item| item == name))
    };

    // The browser build cannot start threads, so one worker is the default
    // here: the numbers model what the wasm engine does. `--threads` asks
    // what the native kernel does with more.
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
    let mut read_times = StageTimes::default();
    let mut last_read: Option<stl::StlMesh> = None;
    for _ in 0..runs {
        let start = StageStart::now();
        match stl::read_with_quantum(&bytes, tol) {
            Ok(mesh) => {
                read_times.record(start.elapsed());
                last_read = Some(mesh);
            }
            Err(error) => {
                println!(
                    "read error={:?} ms={:.3}",
                    error.to_string(),
                    start.elapsed().wall_ms
                );
                return ExitCode::FAILURE;
            }
        }
    }
    let stl_mesh = last_read.expect("read runs at least once");
    let quantum = stl_mesh.quantum;
    let mesh = stl_mesh.mesh;
    let mesh_volume_value = mesh_volume(&mesh);
    println!(
        "read {} triangles={} positions={} quantum={:.3e} mesh_volume={:.9} closed={}",
        read_times.field(),
        mesh.triangles.len(),
        mesh.positions.len(),
        quantum,
        mesh_volume_value,
        mesh.is_closed()
    );
    if mesh.triangles.is_empty() {
        println!("read error=\"the STL has no triangles\"");
        return ExitCode::FAILURE;
    }

    if wanted("regions") {
        let options = MeshSolidOptions::default();
        let mut find_times = StageTimes::default();
        let mut found: Option<MeshRegions> = None;
        let mut failed = false;
        for _ in 0..runs {
            let start = StageStart::now();
            match MeshRegions::find(&mesh, &options, tol) {
                Ok(regions) => {
                    find_times.record(start.elapsed());
                    found = Some(regions);
                }
                Err(error) => {
                    println!(
                        "regions_find error={:?} ms={:.3}",
                        error.to_string(),
                        start.elapsed().wall_ms
                    );
                    failed = true;
                    break;
                }
            }
        }
        if failed {
            errors += 1;
        } else if let Some(regions) = found {
            let report = regions.report();
            println!(
                "regions_find {} regions={} distance={:.9e} triangles={} faces={} \
                 vertices_welded={} degenerate_dropped={} duplicates_dropped={} \
                 windings_flipped={} edges_used_once={} edges_used_more={} \
                 orientation_conflicts={} shells={} recognition_withdrawn={}",
                find_times.field(),
                regions.ids().len(),
                regions.distance(),
                report.triangles,
                report.faces,
                report.vertices_welded,
                report.degenerate_dropped,
                report.duplicates_dropped,
                report.windings_flipped,
                report.edges_used_once,
                report.edges_used_more,
                report.orientation_conflicts,
                report.shells,
                report.recognition_withdrawn,
            );

            let list_start = Instant::now();
            let (count, triangles, kinds) = region_kinds(&regions);
            println!(
                "regions_list ms={:.3} regions={} region_triangles={} planes={} \
                 cylinders={} cones={} spheres={} tori={} swept={} unsurfaced={}",
                elapsed_ms(list_start),
                count,
                triangles,
                kinds[0],
                kinds[1],
                kinds[2],
                kinds[3],
                kinds[4],
                kinds[5],
                kinds[6],
            );

            let mut build_times = StageTimes::default();
            let mut region_built: Option<Built> = None;
            let mut build_failed = false;
            for _ in 0..runs {
                let mut document = Document::new();
                let start = StageStart::now();
                match regions.build(document.model_mut()) {
                    Ok(solid) => {
                        build_times.record(start.elapsed());
                        let mut built = Built {
                            document,
                            solid,
                            shape_faces: 0,
                            face_query_ms: 0.0,
                        };
                        count_shape_faces(&mut built);
                        region_built = Some(built);
                    }
                    Err(error) => {
                        println!(
                            "regions_build error={:?} ms={:.3}",
                            error.to_string(),
                            start.elapsed().wall_ms
                        );
                        build_failed = true;
                        break;
                    }
                }
            }
            if build_failed {
                errors += 1;
            } else if let Some(built) = region_built {
                println!(
                    "regions_build {} shape_faces={} face_query_ms={:.3} {}",
                    build_times.field(),
                    built.shape_faces,
                    built.face_query_ms,
                    report_fields(&built.solid)
                );
            }
        }
    }

    for variant in VARIANTS {
        if !wanted(variant.selector()) {
            continue;
        }
        let options = variant.options(quantum);
        let mut times = StageTimes::default();
        let mut last: Option<Built> = None;
        let mut failed = false;
        for _ in 0..runs {
            let start = StageStart::now();
            match build(&mesh, &options, tol) {
                Ok(built) => {
                    times.record(start.elapsed());
                    last = Some(built);
                }
                Err(error) => {
                    println!(
                        "solid options={} error={error:?} ms={:.3}",
                        variant.label(),
                        start.elapsed().wall_ms
                    );
                    failed = true;
                    break;
                }
            }
        }
        if failed {
            errors += 1;
            continue;
        }
        let built = last.expect("build runs at least once");
        println!(
            "solid options={} {} shape_faces={} face_query_ms={:.3} {}",
            variant.label(),
            times.field(),
            built.shape_faces,
            built.face_query_ms,
            report_fields(&built.solid)
        );

        if matches!(variant, Variant::Default) {
            let start = Instant::now();
            match volume_properties(
                built.document.model(),
                &built.solid.shape,
                Deflection::default(),
                tol,
            ) {
                Ok(properties) => {
                    let difference = (properties.mass - mesh_volume_value).abs()
                        / mesh_volume_value.abs().max(1.0);
                    println!(
                        "volume options=default ms={:.3} value={:.9} mesh_value={:.9} \
                         relative_difference={:.3e}",
                        elapsed_ms(start),
                        properties.mass,
                        mesh_volume_value,
                        difference
                    );
                }
                Err(error) => {
                    println!(
                        "volume options=default ms={:.3} error={:?}",
                        elapsed_ms(start),
                        error.to_string()
                    );
                    errors += 1;
                }
            }
        }
    }

    println!(
        "total ms={:.3} runs={runs} errors={errors}",
        elapsed_ms(started)
    );
    ExitCode::SUCCESS
}

fn usage() {
    eprintln!(
        "usage: profile [--repeat N] [--threads N] [--only names] input.stl\n\
         \n\
         Prints one key=value line per stage. `--repeat N` runs each timed\n\
         stage N times and reports the median, minimum and maximum. `--threads\n\
         N` sets the kernel's worker count (default 1, as in the browser).\n\
         `--only` keeps a comma-separated subset of: regions, default, quantum,\n\
         sweeps, patches, recognize. Reading the STL always runs."
    );
}
