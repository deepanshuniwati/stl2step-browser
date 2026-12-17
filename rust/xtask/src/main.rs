//! Build and launch tooling for STL2STEP Browser.
//!
//! Replaces `web/build_rust.py`, `web/setup_wasm.py`, `web/wasm_target.py`
//! and `scripts/start_server.py` with one native Rust binary:
//!
//! - `xtask` (no subcommand): build bundles if missing/stale, then serve
//!   (the one-command launcher behaviour, `--port/--no-setup/--rebuild`).
//! - `xtask build [--profile release|fast] [--no-opt] [--no-compress]`:
//!   build the engine and GPU Wasm bundles into `web/`.
//! - `xtask setup [--target-only]`: install the browser Wasm target and
//!   the pinned wasm-bindgen CLI.
//!
//! Every Wasm build is compiled with the fixed SIMD128 target feature,
//! merged into any caller-provided RUSTFLAGS. The engine is built as a
//! library only: its native bins cannot run on wasm and only add link time.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

const WASM_TARGET: &str = "wasm32-unknown-unknown";
const EXPECTED_BINDGEN: &str = "0.2.130";
// Fixed SIMD128 target feature for every Wasm build. Rust's wasm32 default
// enables bulk-memory/multivalue/etc. but not SIMD; ogeom's numeric kernels
// autovectorize with it. Relaxed-SIMD is deliberately not enabled.
const WASM_TARGET_FEATURES: &str = "+simd128";

fn root() -> PathBuf {
    // Compile-time manifest dir is rust/xtask; the repo root is its parent.
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    if let Some(r) = manifest.parent().and_then(|p| p.parent())
        && r.join("web/index.html").is_file()
    {
        return r.to_path_buf();
    }
    let start = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut dir = Some(start.as_path());
    while let Some(d) = dir {
        if d.join("web/index.html").is_file() {
            return d.to_path_buf();
        }
        dir = d.parent();
    }
    start
}

fn engine_crate(root: &Path) -> PathBuf {
    root.join("rust/mesh-mix-engine")
}
fn gpu_crate(root: &Path) -> PathBuf {
    root.join("rust/mesh-mix-gpu")
}

fn print_cmd(cmd: &Command) {
    let mut text = String::from("+ ");
    for (i, part) in std::iter::once(cmd.get_program().to_os_string())
        .chain(cmd.get_args().map(OsString::from))
        .enumerate()
    {
        if i > 0 {
            text.push(' ');
        }
        text.push_str(&part.to_string_lossy());
    }
    println!("{text}");
}

/// Run a command inheriting stdio; on failure report like the Python scripts.
fn run(cmd: &mut Command) -> Result<(), String> {
    print_cmd(cmd);
    let status = cmd
        .status()
        .map_err(|e| format!("could not run command: {e}"))?;
    if !status.success() {
        return Err(format!(
            "Command failed ({}): {}",
            status.code().unwrap_or(1),
            cmd.get_program().to_string_lossy()
        ));
    }
    Ok(())
}

fn which(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    let exts: Vec<String> = std::env::var("PATHEXT")
        .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
        .split(';')
        .map(|s| s.to_lowercase())
        .collect();
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
        if std::env::consts::OS == "windows" {
            for ext in &exts {
                let with_ext = dir.join(format!("{name}{ext}"));
                if with_ext.is_file() {
                    // Prefer a real executable over a .bat/.cmd shim name
                    // only when the bare name matched nothing; keep order.
                    return Some(with_ext);
                }
            }
        }
    }
    None
}

/// First `x.y.z` version tuple in a tool's `--version` output.
fn tool_version(root: &Path, command: &str) -> Option<(u32, u32, u32)> {
    let output = Command::new(command)
        .arg("--version")
        .current_dir(root)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    parse_semver(&text)
}

fn parse_semver(text: &str) -> Option<(u32, u32, u32)> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let mut nums = Vec::new();
            let mut j = i;
            loop {
                let start = j;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if start == j {
                    break;
                }
                nums.push(text[start..j].parse::<u32>().ok()?);
                if j < bytes.len() && bytes[j] == b'.' && nums.len() < 3 {
                    j += 1;
                } else {
                    break;
                }
            }
            if nums.len() == 3 {
                return Some((nums[0], nums[1], nums[2]));
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    None
}

fn commas(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn cargo_env() -> Vec<(OsString, OsString)> {
    let extra = format!("-C target-feature={WASM_TARGET_FEATURES}");
    let existing = std::env::var("RUSTFLAGS").unwrap_or_default();
    let merged = format!("{} {}", existing.trim(), extra).trim().to_string();
    vec![(OsString::from("RUSTFLAGS"), OsString::from(merged))]
}

// ---------------------------------------------------------------------------
// setup
// ---------------------------------------------------------------------------

fn setup(target_only: bool) -> Result<(), String> {
    if which("rustup").is_none() {
        return Err("rustup is not on PATH. Install Rust with rustup first.".into());
    }
    run(Command::new("rustup").args(["target", "add", WASM_TARGET]))?;
    if !target_only {
        if which("cargo").is_none() {
            return Err("cargo is not on PATH. Install Rust with rustup first.".into());
        }
        run(Command::new("cargo").args([
            "install",
            "wasm-bindgen-cli",
            "--version",
            EXPECTED_BINDGEN,
            "--locked",
        ]))?;
    }
    println!("Browser WebAssembly target ready.");
    Ok(())
}

// ---------------------------------------------------------------------------
// build
// ---------------------------------------------------------------------------

fn target_wasm(crate_dir: &Path, profile: &str, engine: bool) -> PathBuf {
    crate_dir
        .join("target")
        .join(WASM_TARGET)
        .join(profile)
        .join(if engine {
            "mesh_mix_engine.wasm"
        } else {
            "mesh_mix_gpu.wasm"
        })
}

fn wasm_opt_command(root: &Path) -> Option<Vec<OsString>> {
    for name in ["wasm-opt.exe", "wasm-opt.cmd", "wasm-opt"] {
        let local = root.join("node_modules/.bin").join(name);
        if local.is_file() {
            return Some(vec![local.into_os_string()]);
        }
    }
    if let Some(direct) = which("wasm-opt") {
        return Some(vec![direct.into_os_string()]);
    }
    let npx = which("npx").or_else(|| which("npx.cmd"));
    npx.map(|n| {
        vec![
            n.into_os_string(),
            "--yes".into(),
            "--package".into(),
            "binaryen@132.0.0".into(),
            "wasm-opt".into(),
        ]
    })
}

fn read_leb(data: &[u8], mut pos: usize) -> Option<(usize, usize)> {
    let mut value = 0usize;
    let mut shift = 0;
    loop {
        if shift >= 64 {
            return None;
        }
        let byte = *data.get(pos)?;
        pos += 1;
        value |= ((byte & 0x7f) as usize) << shift;
        if byte & 0x80 == 0 {
            return Some((value, pos));
        }
        shift += 7;
    }
}

/// Remove the wasm `name` custom section without touching any code.
fn strip_name_section(path: &Path) {
    let Ok(data) = std::fs::read(path) else {
        return;
    };
    if data.len() < 8 || &data[..4] != b"\0asm" {
        return;
    }
    let mut out = data[..8].to_vec();
    let mut pos = 8;
    let mut removed = 0usize;
    while pos < data.len() {
        let start = pos;
        let section = data[pos];
        pos += 1;
        let Some((size, after)) = read_leb(&data, pos) else {
            return;
        };
        pos = after;
        let payload = pos;
        let end = payload + size;
        if end > data.len() {
            return;
        }
        let mut keep = true;
        if section == 0
            && let Some((name_len, name_start)) = read_leb(&data, payload)
            && let Some(name_end) = name_start.checked_add(name_len)
            && data.get(name_start..name_end) == Some(b"name".as_slice())
        {
            keep = false;
            removed += size + (payload - start);
        }
        if keep {
            out.extend_from_slice(&data[start..end]);
        }
        pos = end;
    }
    if removed > 0 {
        let _ = std::fs::write(path, out);
        println!("  stripped {} bytes of wasm names", commas(removed as u64));
    }
}

fn optimize(root: &Path, path: &Path, enabled: bool) -> Result<(), String> {
    if !enabled {
        return Ok(());
    }
    let Some(mut command) = wasm_opt_command(root) else {
        println!("  wasm-opt not found; stripping names only");
        strip_name_section(path);
        return Ok(());
    };
    let temporary = path.with_extension("wasm.opt");
    command.push("-O3".into());
    command.push("--enable-simd".into());
    command.push(path.as_os_str().to_os_string());
    command.push("-o".into());
    command.push(temporary.as_os_str().to_os_string());
    let mut cmd = Command::new(&command[0]);
    cmd.args(&command[1..]).current_dir(root);
    match run(&mut cmd) {
        Ok(()) => std::fs::rename(&temporary, path).map_err(|e| {
            format!(
                "could not replace {} with optimized wasm: {e}",
                path.display()
            )
        }),
        Err(error) => {
            // Fallback is explicit and printed, never silent.
            println!("  wasm-opt failed ({error}); stripping names only");
            let _ = std::fs::remove_file(&temporary);
            strip_name_section(path);
            Ok(())
        }
    }
}

fn compress(path: &Path, enabled: bool) -> Result<(), String> {
    let gz = path.with_extension("wasm.gz");
    let br = path.with_extension("wasm.br");
    if !enabled || !path.is_file() {
        let _ = std::fs::remove_file(&gz);
        let _ = std::fs::remove_file(&br);
        return Ok(());
    }
    let data =
        std::fs::read(path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    // gzip level 9 with mtime 0, matching Python's gzip.compress(..., mtime=0).
    let mut encoder = flate2::GzBuilder::new()
        .mtime(0)
        .write(Vec::new(), flate2::Compression::best());
    encoder
        .write_all(&data)
        .map_err(|e| format!("gzip compression failed: {e}"))?;
    let finished = encoder
        .finish()
        .map_err(|e| format!("gzip compression failed: {e}"))?;
    std::fs::write(&gz, &finished).map_err(|e| format!("could not write {}: {e}", gz.display()))?;
    let size = std::fs::metadata(&gz).map(|m| m.len()).unwrap_or(0);
    println!(
        "  gzip {}: {} bytes",
        gz.file_name().unwrap_or_default().to_string_lossy(),
        commas(size)
    );
    // brotli quality 11, matching Python's brotli.compress(data, quality=11).
    let mut writer = brotli::CompressorWriter::new(Vec::new(), 4096, 11, 22);
    writer
        .write_all(&data)
        .map_err(|e| format!("brotli compression failed: {e}"))?;
    let mut finished = writer.into_inner();
    finished
        .flush()
        .map_err(|e| format!("brotli compression failed: {e}"))?;
    std::fs::write(&br, &finished).map_err(|e| format!("could not write {}: {e}", br.display()))?;
    let size = std::fs::metadata(&br).map(|m| m.len()).unwrap_or(0);
    println!(
        "  brotli {}: {} bytes",
        br.file_name().unwrap_or_default().to_string_lossy(),
        commas(size)
    );
    Ok(())
}

fn build_crate(
    root: &Path,
    crate_dir: &Path,
    out: &Path,
    name: &str,
    profile: &str,
    optimize_wasm: bool,
    compress_wasm: bool,
) -> Result<(), String> {
    let engine = crate_dir == engine_crate(root);
    let wasm = target_wasm(crate_dir, profile, engine);
    println!(
        "+ cargo build --lib --profile {profile} --target {WASM_TARGET} --manifest-path {}",
        crate_dir.join("Cargo.toml").display()
    );
    let mut cmd = Command::new("cargo");
    cmd.args([
        "build",
        "--lib",
        "--profile",
        profile,
        "--target",
        WASM_TARGET,
        "--manifest-path",
    ])
    .arg(crate_dir.join("Cargo.toml"))
    .current_dir(root)
    .envs(cargo_env());
    let status = cmd
        .status()
        .map_err(|e| format!("could not run cargo: {e}"))?;
    if !status.success() {
        return Err(format!(
            "cargo build failed ({})",
            status.code().unwrap_or(1)
        ));
    }
    std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
    run(Command::new("wasm-bindgen")
        .args(["--target", "web", "--out-dir"])
        .arg(out)
        .args(["--out-name", name])
        .arg(&wasm)
        .current_dir(root))?;
    let built = out.join(format!("{name}_bg.wasm"));
    optimize(root, &built, optimize_wasm)?;
    compress(&built, compress_wasm)?;
    let size = std::fs::metadata(&built).map(|m| m.len()).unwrap_or(0);
    println!("Built {} ({} bytes).", built.display(), commas(size));
    Ok(())
}

fn build_bundles(
    root: &Path,
    profile: &str,
    optimize_wasm: bool,
    compress_wasm: bool,
) -> Result<(), String> {
    for tool in ["cargo", "wasm-bindgen"] {
        if which(tool).is_none() {
            return Err(format!(
                "{tool} is not on PATH. Install Rust, the wasm32 target and wasm-bindgen-cli."
            ));
        }
    }
    let version = Command::new("wasm-bindgen")
        .arg("--version")
        .current_dir(root)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    if !version.contains(EXPECTED_BINDGEN) {
        println!(
            "warning: wasm-bindgen is {:?}; Cargo.lock pins {EXPECTED_BINDGEN}.",
            version.trim()
        );
    }
    build_crate(
        root,
        &engine_crate(root),
        &root.join("web/rust-engine"),
        "mesh_mix_engine",
        profile,
        optimize_wasm,
        compress_wasm,
    )?;
    build_crate(
        root,
        &gpu_crate(root),
        &root.join("web/gpu-engine"),
        "mesh_mix_gpu",
        profile,
        optimize_wasm,
        compress_wasm,
    )
}

// ---------------------------------------------------------------------------
// launcher (start_server.py equivalent)
// ---------------------------------------------------------------------------

fn bundle_paths(root: &Path) -> [PathBuf; 4] {
    [
        root.join("web/rust-engine/mesh_mix_engine.js"),
        root.join("web/rust-engine/mesh_mix_engine_bg.wasm"),
        root.join("web/gpu-engine/mesh_mix_gpu.js"),
        root.join("web/gpu-engine/mesh_mix_gpu_bg.wasm"),
    ]
}

fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rs(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn needs_build(root: &Path) -> bool {
    let bundles = bundle_paths(root);
    if !bundles
        .iter()
        .all(|p| p.is_file() && std::fs::metadata(p).map(|m| m.len() > 0).unwrap_or(false))
    {
        return true;
    }
    let newest_output = bundles
        .iter()
        .filter_map(|p| std::fs::metadata(p).ok().and_then(|m| m.modified().ok()))
        .min();
    let Some(oldest) = newest_output else {
        return true;
    };
    let mut inputs: Vec<PathBuf> = vec![
        root.join("rust/xtask/Cargo.toml"),
        root.join("rust/xtask/Cargo.lock"),
        root.join("package-lock.json"),
    ];
    collect_rs(&root.join("rust/xtask/src"), &mut inputs);
    for crate_dir in [engine_crate(root), gpu_crate(root)] {
        inputs.push(crate_dir.join("Cargo.toml"));
        inputs.push(crate_dir.join("Cargo.lock"));
        collect_rs(&crate_dir.join("src"), &mut inputs);
    }
    inputs.iter().any(|p| {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .map(|t| t > oldest)
            .unwrap_or(false)
    })
}

fn launcher_build(root: &Path) -> Result<(), String> {
    let rust_ok = tool_version(root, "rustc").is_some_and(|v| v >= (1, 90, 0))
        && which("rustup").is_some()
        && which("cargo").is_some();
    if !rust_ok {
        let hint = if std::env::consts::OS == "windows" {
            r".\scripts\run-server.ps1 -InstallPrerequisites"
        } else {
            "./scripts/run-server.sh --install-prerequisites"
        };
        return Err(format!(
            "A build requires Rust through rustup (1.90 or newer) and a native C toolchain.\n\
             On a fresh machine, run {hint}.\n\
             If Rust is already installed, update the active toolchain and check PATH."
        ));
    }
    let pinned: (u32, u32, u32) = (0, 2, 130);
    let target_only = tool_version(root, "wasm-bindgen") == Some(pinned);
    if target_only {
        setup(true)?;
    } else {
        setup(false)?;
    }
    let npm_name = if std::env::consts::OS == "windows" {
        "npm.cmd"
    } else {
        "npm"
    };
    let node = if which(npm_name).is_some() {
        tool_version(root, "node")
    } else {
        None
    };
    if node.is_some_and(|v| v >= (22, 0, 0)) {
        match run(Command::new(npm_name).arg("ci").current_dir(root)) {
            Ok(()) => return build_bundles(root, "release", true, true),
            Err(_) => println!("npm ci failed. Building without post-link optimization."),
        }
    } else {
        println!("Node.js 22+ and npm enable post-link optimization. Building without it.");
    }
    // `--no-opt` equivalent: skip wasm-opt but keep the .gz/.br sidecars.
    build_bundles(root, "release", false, true)
}

fn run_server(root: &Path, port: u16) -> Result<(), String> {
    let target = engine_crate(root).join("target/release");
    let server_bin = target.join(if std::env::consts::OS == "windows" {
        "serve.exe"
    } else {
        "serve"
    });
    let inputs = [
        engine_crate(root).join("src/bin/serve.rs"),
        engine_crate(root).join("Cargo.toml"),
        engine_crate(root).join("Cargo.lock"),
    ];
    let built_at = std::fs::metadata(&server_bin)
        .and_then(|m| m.modified())
        .ok();
    let stale = built_at.is_none()
        || inputs.iter().any(|p| {
            std::fs::metadata(p)
                .and_then(|m| m.modified())
                .map(|t| t > built_at.unwrap())
                .unwrap_or(true)
        });
    if stale {
        run(Command::new("cargo")
            .args(["build", "--release", "--bin", "serve", "--manifest-path"])
            .arg(engine_crate(root).join("Cargo.toml"))
            .current_dir(root))?;
    }
    let status = Command::new(&server_bin)
        .args(["--port", &port.to_string(), "--root"])
        .arg(root)
        .current_dir(root)
        .status()
        .map_err(|e| format!("could not run server: {e}"))?;
    std::process::exit(status.code().unwrap_or(1));
}

fn launcher(port: u16, no_setup: bool, rebuild: bool) -> Result<(), String> {
    let root = root();
    if no_setup {
        if !bundle_paths(&root)
            .iter()
            .all(|p| p.is_file() && std::fs::metadata(p).map(|m| m.len() > 0).unwrap_or(false))
        {
            return Err(
                "browser bundles are missing or empty. Run the launcher without --no-setup.".into(),
            );
        }
    } else if rebuild || needs_build(&root) {
        launcher_build(&root)?;
    }
    run_server(&root, port)
}

// ---------------------------------------------------------------------------

fn usage() {
    eprintln!(
        "Usage:\n  \
         xtask [--port N] [--no-setup | --rebuild]   build if stale, then serve\n  \
         xtask build [--profile release|fast] [--no-opt] [--no-compress]\n  \
         xtask setup [--target-only]"
    );
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result: Result<(), String> = match args.first().map(String::as_str) {
        Some("build") => {
            let mut profile = String::from("release");
            let mut no_opt = false;
            let mut no_compress = false;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--profile" if i + 1 < args.len() => {
                        match args[i + 1].as_str() {
                            "release" | "fast" => profile = args[i + 1].clone(),
                            other => {
                                eprintln!("unknown profile: {other}");
                                return ExitCode::from(2);
                            }
                        }
                        i += 2;
                    }
                    "--no-opt" => {
                        no_opt = true;
                        i += 1;
                    }
                    "--no-compress" => {
                        no_compress = true;
                        i += 1;
                    }
                    "-h" | "--help" => {
                        usage();
                        return ExitCode::SUCCESS;
                    }
                    other => {
                        eprintln!("unknown argument: {other}");
                        usage();
                        return ExitCode::from(2);
                    }
                }
            }
            let release = profile == "release";
            build_bundles(
                &root(),
                &profile,
                release && !no_opt,
                release && !no_compress,
            )
        }
        Some("setup") => {
            if args[1..].iter().any(|a| a == "-h" || a == "--help") {
                usage();
                return ExitCode::SUCCESS;
            }
            let target_only = args[1..].iter().any(|a| a == "--target-only");
            if args[1..].iter().any(|a| a != "--target-only") {
                usage();
                return ExitCode::from(2);
            }
            setup(target_only)
        }
        Some("-h") | Some("--help") => {
            usage();
            return ExitCode::SUCCESS;
        }
        _ => {
            // Launcher mode (start_server.py equivalent).
            let mut port: u16 = 8765;
            let mut no_setup = false;
            let mut rebuild = false;
            let mut i = 0;
            while i < args.len() {
                match args[i].as_str() {
                    "--port" if i + 1 < args.len() => {
                        match args[i + 1].parse() {
                            Ok(v) if (1..=65535).contains(&v) => port = v,
                            _ => {
                                eprintln!("--port must be between 1 and 65535");
                                return ExitCode::from(2);
                            }
                        }
                        i += 2;
                    }
                    "--no-setup" => {
                        no_setup = true;
                        i += 1;
                    }
                    "--rebuild" => {
                        rebuild = true;
                        i += 1;
                    }
                    other => {
                        eprintln!("unknown argument: {other}");
                        usage();
                        return ExitCode::from(2);
                    }
                }
            }
            if no_setup && rebuild {
                eprintln!("Use either --no-setup or --rebuild.");
                return ExitCode::from(2);
            }
            launcher(port, no_setup, rebuild)
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
