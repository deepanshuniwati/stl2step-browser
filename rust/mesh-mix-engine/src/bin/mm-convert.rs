use std::env;
use std::fs;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args: Vec<String> = env::args().skip(1).collect();
    let meshoptimizer = args.first().is_some_and(|arg| arg == "--meshoptimizer");
    if meshoptimizer {
        args.remove(0);
    }
    if args.len() != 2 {
        eprintln!("usage: mm-convert [--meshoptimizer] input.stl output.step");
        return ExitCode::FAILURE;
    }
    let bytes = match fs::read(&args[0]) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("read {}: {error}", args[0]);
            return ExitCode::FAILURE;
        }
    };
    let converted = if meshoptimizer {
        mesh_mix_engine::convert_stl_bytes_with_meshoptimizer(&bytes)
    } else {
        mesh_mix_engine::convert_stl_bytes(&bytes)
    };
    match converted {
        Ok((step, report)) => {
            if let Err(error) = fs::write(&args[1], step) {
                eprintln!("write {}: {error}", args[1]);
                return ExitCode::FAILURE;
            }
            println!("{report}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
