//! Compare a STEP file with the STL it was made from, using the same judge
//! the browser engine runs after conversion.
//!
//! ```text
//! judge model.stl model.step
//! judge model.stl model.step --quality 0.7 --no-recheck
//! ```

use std::env;
use std::fs;
use std::process::ExitCode;

use ogeom::core::Tolerances;
use ogeom::io::stl;
use ogeom::topo::Triangulation;

use mesh_mix_engine::fidelity::{JudgeOptions, judge};

fn diagonal(mesh: &Triangulation) -> f64 {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for point in &mesh.positions {
        for (axis, value) in [point.x, point.y, point.z].into_iter().enumerate() {
            lo[axis] = lo[axis].min(value);
            hi[axis] = hi[axis].max(value);
        }
    }
    ((hi[0] - lo[0]).powi(2) + (hi[1] - lo[1]).powi(2) + (hi[2] - lo[2]).powi(2)).sqrt()
}

fn run(args: &[String]) -> Result<(), String> {
    if args.len() < 3 {
        return Err(
            "usage: judge input.stl output.step [--quality Q] [--tolerance MM] [--no-recheck]"
                .into(),
        );
    }
    let mut quality = 0.7;
    let mut tolerance = None;
    let mut recheck = true;
    let mut index = 3;
    while index < args.len() {
        match args[index].as_str() {
            "--quality" => {
                index += 1;
                quality = args
                    .get(index)
                    .ok_or("--quality needs a number")?
                    .parse::<f64>()
                    .map_err(|error| format!("--quality: {error}"))?;
            }
            "--tolerance" => {
                index += 1;
                tolerance = Some(
                    args.get(index)
                        .ok_or("--tolerance needs a number")?
                        .parse::<f64>()
                        .map_err(|error| format!("--tolerance: {error}"))?,
                );
            }
            "--no-recheck" => recheck = false,
            other => return Err(format!("unknown option {other}")),
        }
        index += 1;
    }
    if !(0.0..=1.0).contains(&quality) {
        return Err("--quality must be between 0 and 1".into());
    }

    let bytes = fs::read(&args[1]).map_err(|error| format!("read {}: {error}", args[1]))?;
    let stl_mesh = stl::read_with_quantum(&bytes, Tolerances::millimetres())
        .map_err(|error| format!("read {}: {error}", args[1]))?;
    let mut mesh = stl_mesh.mesh;
    let diag = diagonal(&mesh);
    if !diag.is_finite() || diag <= 0.0 {
        return Err("the mesh has no usable extent".into());
    }
    let tolerance = tolerance.unwrap_or_else(|| {
        let factor = 1.4 - 0.6 * quality;
        5e-4 * diag * factor
    });
    let weld = (stl_mesh.quantum * 2.0)
        .min(diag * 1e-4)
        .max(diag * 1e-6)
        .max(1e-9);

    // The converter recognises surfaces in a repaired mesh when the STL is
    // open, and the browser judges that same mesh. An open STL judged as it
    // stands would be missing the filled faces and disagree with the result
    // the shape was built from. Judge the repaired mesh, as the native
    // judge's `load_and_prepare` does.
    if !mesh.is_closed() {
        let (repaired, report) =
            mesh_mix_engine::repair_mesh(&mesh, weld, diag, Tolerances::millimetres());
        if report.closed {
            mesh = repaired;
        }
    }

    let text =
        fs::read_to_string(&args[2]).map_err(|error| format!("read {}: {error}", args[2]))?;
    let read = ogeom::io::read_step(&text, Tolerances::millimetres())
        .map_err(|error| format!("read {}: {error}", args[2]))?;
    let shape = read.solids.first().ok_or("the STEP file has no solid")?;

    let verdict = judge(
        &read.document,
        shape,
        &mesh,
        tolerance,
        weld,
        JudgeOptions {
            recheck,
            points: None,
            clean: false,
        },
    );
    println!(
        "{}",
        serde_json::to_string_pretty(&verdict).map_err(|error| error.to_string())?
    );
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
