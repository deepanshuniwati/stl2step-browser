use std::env;
use std::fs;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    if args.len() != 3 {
        eprintln!("usage: mm-convert input.stl output.step");
        return ExitCode::FAILURE;
    }
    let bytes = match fs::read(&args[1]) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("read {}: {error}", args[1]);
            return ExitCode::FAILURE;
        }
    };
    match mesh_mix_engine::convert_stl_bytes(&bytes) {
        Ok((step, report)) => {
            if let Err(error) = fs::write(&args[2], step) {
                eprintln!("write {}: {error}", args[2]);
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
