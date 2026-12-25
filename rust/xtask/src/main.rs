//! Build and launch tooling for STL2STEP Browser.
//!
//! Replaces `web/build_rust.py`, `web/setup_wasm.py`, `web/wasm_target.py`
//! and `scripts/start_server.py` with one native Rust binary:
//!
//! - `xtask` (no subcommand): build bundles if missing/stale, then serve
//!   (the one-command launcher behaviour,
//!   `--port/--no-setup/--rebuild/--fast`).
//! - `xtask build [--profile release|fast] [--no-opt] [--no-compress]`:
//!   build the engine and GPU Wasm bundles into `web/`.
//! - `xtask setup [--target-only]`: install the browser Wasm target and
//!   the pinned wasm-bindgen CLI.
//!
//! Builds are incremental: per-crate stamps under `target/xtask/` record
//! the cargo Wasm hash plus every setting that affects the outputs, so a
//! rebuild with unchanged inputs skips bindgen/wasm-opt/compression
//! entirely. Optimized Wasm is additionally cached content-addressed
//! under `target/xtask-cache/`. The two crates build concurrently, and
//! each crate's gzip/brotli sidecars encode in parallel.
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
/// wasm-opt level for release bundles. `-O2` measured ~30% faster than
/// `-O3` on the engine bundle for ~1% larger output; `-Oz` was both
/// slower and barely smaller, `-O1` trades ~4% size for speed and is
/// reserved for the never-ship `fast` profile's workflow (which skips
/// wasm-opt entirely).
const OPT_LEVEL: &str = "-O2";
/// Compression levels for the precompressed sidecars, kept at the
/// maximum-ratio settings deliberately. Measured on the engine
/// bundle: brotli q11 costs ~15 s vs ~1 s for q7 but produces 14%
/// smaller output on the encoding browsers actually download, and
/// gzip 9 vs 6 differs by 0.1 s / 5 KB. With skip-if-unchanged
/// stamps, compression now runs only when the Wasm actually changes
/// (and gzip/brotli encode in parallel), so size wins over encode
/// speed. Revisit only if compression becomes a measured bottleneck.
const GZIP_LEVEL: u32 = 9;
const BROTLI_QUALITY: u32 = 11;
const BROTLI_LGWIN: u32 = 22;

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
// fingerprints (build skip + wasm-opt cache)
// ---------------------------------------------------------------------------

/// FNV-1a 64-bit over `data`, continuing from `hash`. Local build-cache
/// keys only — accidental-collision risk is negligible for this use and
/// the file length is mixed into every key as well.
fn fnv1a64(mut hash: u64, data: &[u8]) -> u64 {
    for &byte in data {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    hash
}

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

/// Hash a file's contents; returns `"<16 hex>:<len>"`.
fn hash_file(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    let mut hash = FNV_OFFSET;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("could not read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hash = fnv1a64(hash, &buf[..n]);
    }
    let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    Ok(format!("{hash:016x}:{len}"))
}

/// Hash a sequence of key parts with unambiguous separators.
fn hash_key(parts: &[&str]) -> String {
    let mut hash = FNV_OFFSET;
    for part in parts {
        hash = fnv1a64(hash, part.as_bytes());
        hash = fnv1a64(hash, &[0xff]);
    }
    format!("{hash:016x}")
}

fn stamp_path(crate_dir: &Path, name: &str) -> PathBuf {
    crate_dir.join("target/xtask").join(format!("{name}.stamp"))
}

fn opt_cache_path(crate_dir: &Path, name: &str, key: &str) -> PathBuf {
    crate_dir
        .join("target/xtask-cache")
        .join(format!("{name}-{key}.cache"))
}

/// Manual stamp-format version. Bump whenever post-processing logic
/// changes in a way the tokens below cannot express (e.g. the
/// name-strip algorithm), so old stamps can never false-hit.
// Version 2 could stamp a broken bundle restored from an unchecked cache.
const STAMP_VERSION: u32 = 3;
const WASM_HEADER: &[u8] = b"\0asm\x01\0\0\0";

/// Input-side stamp prefix: everything that determines the bundle
/// outputs for a crate, plus the cargo Wasm fingerprint it was built
/// from. The recorded wasm-opt outcome (`opt=...`) and final bundle
/// fingerprint (`out=...`) are appended when the stamp is written.
fn build_stamp(
    profile: &str,
    compress_wasm: bool,
    bindgen_version: &str,
    wasm_fingerprint: &str,
) -> String {
    // `wasm-bindgen --version` prints extra words; keep only the
    // version-looking token so the stamp stays whitespace-tokenizable.
    let bindgen = bindgen_version
        .split_whitespace()
        .find(|w| w.as_bytes().first().is_some_and(u8::is_ascii_digit))
        .unwrap_or("unknown");
    format!(
        "v{STAMP_VERSION} cv={STAMP_VERSION} profile={profile} compress={compress_wasm} \
         optlevel={OPT_LEVEL} gzlevel={GZIP_LEVEL} brlevel={BROTLI_QUALITY} lgwin={BROTLI_LGWIN} \
         bindgen={bindgen} wasm={wasm_fingerprint}"
    )
}

/// True when a stored stamp proves the current outputs are exactly
/// what this build would produce: every input token matches, the
/// wasm-opt outcome is the requested one (`applied`, never a silent
/// strip-only fallback), and the bundle on disk still hashes to the
/// recorded final fingerprint.
fn stamp_matches(
    stored: &str,
    expected_pre: &str,
    optimize_wasm: bool,
    compress_wasm: bool,
    out: &Path,
    name: &str,
) -> bool {
    for key in [
        "cv", "profile", "compress", "optlevel", "gzlevel", "brlevel", "lgwin", "bindgen", "wasm",
    ] {
        if stamp_token(stored, key) != stamp_token(expected_pre, key) {
            return false;
        }
    }
    let want_opt = if optimize_wasm { "applied" } else { "off" };
    if stamp_token(stored, "opt") != Some(want_opt) {
        return false;
    }
    outputs_match_stamp(stored, out, name, compress_wasm)
}

/// Check the same generated files before skipping a build or serving them.
fn outputs_match_stamp(stored: &str, out: &Path, name: &str, compress_wasm: bool) -> bool {
    let recorded = |token: &str, file: PathBuf| -> bool {
        stamp_token(stored, token)
            .map(|want| hash_file(&file).map(|h| h == want).unwrap_or(false))
            .unwrap_or(false)
    };
    if !recorded("out", out.join(format!("{name}_bg.wasm"))) {
        return false;
    }
    if !recorded("js", out.join(format!("{name}.js"))) {
        return false;
    }
    if compress_wasm {
        return recorded("gz", out.join(format!("{name}_bg.wasm.gz")))
            && recorded("br", out.join(format!("{name}_bg.wasm.br")));
    }
    true
}

/// Refresh output mtimes after a verified skip, so a merely-touched
/// source does not retrigger the launcher's mtime staleness check on
/// every run. Best-effort.
fn touch_outputs(out: &Path, name: &str) {
    let now = std::time::SystemTime::now();
    for file in [
        format!("{name}.js"),
        format!("{name}_bg.wasm"),
        format!("{name}_bg.wasm.gz"),
        format!("{name}_bg.wasm.br"),
    ] {
        if let Ok(f) = std::fs::File::options().write(true).open(out.join(file)) {
            let _ = f.set_modified(now);
        }
    }
}

fn read_stamp(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
}

/// Atomic stamp write (tmp + rename): an interrupted build must never
/// leave a stamp that matches the next run.
fn write_stamp(path: &Path, stamp: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("stamp.tmp");
    std::fs::write(&tmp, format!("{stamp}\n"))
        .map_err(|e| format!("could not write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("could not write {}: {e}", path.display()))
}

fn stamp_token<'a>(stamp: &'a str, key: &str) -> Option<&'a str> {
    let prefix = format!("{key}=");
    stamp
        .split_whitespace()
        .find_map(|tok| tok.strip_prefix(&prefix))
}

/// True when every output the current settings require is present.
fn outputs_ready(out: &Path, name: &str, compress_wasm: bool) -> bool {
    let non_empty = |p: PathBuf| std::fs::metadata(&p).map(|m| m.len() > 0).unwrap_or(false);
    if !non_empty(out.join(format!("{name}.js"))) || !non_empty(out.join(format!("{name}_bg.wasm")))
    {
        return false;
    }
    if compress_wasm {
        return non_empty(out.join(format!("{name}_bg.wasm.gz")))
            && non_empty(out.join(format!("{name}_bg.wasm.br")));
    }
    true
}

fn require_non_empty(path: &Path) -> Result<(), String> {
    let ok = std::fs::metadata(path)
        .map(|m| m.len() > 0)
        .unwrap_or(false);
    if ok {
        Ok(())
    } else {
        Err(format!(
            "expected build output is missing or empty: {}",
            path.display()
        ))
    }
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
/// Malformed input is left untouched; I/O errors are propagated.
fn strip_name_section(path: &Path) -> Result<(), String> {
    let data =
        std::fs::read(path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    if data.len() < 8 || &data[..4] != b"\0asm" {
        return Ok(());
    }
    let mut out = data[..8].to_vec();
    let mut pos = 8;
    let mut removed = 0usize;
    while pos < data.len() {
        let start = pos;
        let section = data[pos];
        pos += 1;
        let Some((size, after)) = read_leb(&data, pos) else {
            return Ok(());
        };
        pos = after;
        let payload = pos;
        let end = payload + size;
        if end > data.len() {
            return Ok(());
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
        std::fs::write(path, out)
            .map_err(|e| format!("could not write {}: {e}", path.display()))?;
        println!("  stripped {} bytes of wasm names", commas(removed as u64));
    }
    Ok(())
}

/// Store an optimized bundle in the content-addressed cache via
/// tmp+rename (a truncated cache entry must never be copied into a
/// bundle), then prune to the newest few entries per crate so the
/// cache cannot grow without bound. Best-effort throughout: a cache
/// failure must not fail the build.
fn store_opt_cache(cache: &Path, built: &Path, name: &str) {
    let Some(parent) = cache.parent() else {
        return;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let tmp = cache.with_extension(format!("{}.tmp", std::process::id()));
    // Keep the fingerprint and payload in one atomic entry.
    let write_cache = || -> std::io::Result<()> {
        let wasm = std::fs::read(built)?;
        let fingerprint = fnv1a64(FNV_OFFSET, &wasm).to_le_bytes();
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(&fingerprint)?;
        file.write_all(&wasm)?;
        drop(file);
        std::fs::rename(&tmp, cache)
    };
    if write_cache().is_err() {
        let _ = std::fs::remove_file(&tmp);
        println!(
            "  warning: could not write wasm-opt cache {}",
            cache.display()
        );
        return;
    }
    let prefix = format!("{name}-");
    let mut entries: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(parent)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
                .filter(|e| e.path().extension().is_some_and(|ext| ext != "tmp"))
                .filter_map(|e| {
                    let modified = e.metadata().ok()?.modified().ok()?;
                    Some((modified, e.path()))
                })
                .collect()
        })
        .unwrap_or_default();
    entries.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, stale) in entries.into_iter().skip(4) {
        let _ = std::fs::remove_file(stale);
    }
}

/// Return the payload only when it matches the fingerprint written by the optimizer.
fn cached_wasm(entry: &[u8]) -> Option<&[u8]> {
    let (fingerprint, wasm) = entry.split_at_checked(size_of::<u64>())?;
    (wasm.starts_with(WASM_HEADER) && fingerprint == fnv1a64(FNV_OFFSET, wasm).to_le_bytes())
        .then_some(wasm)
}

/// Returns the outcome recorded in the build stamp: `"applied"` when
/// wasm-opt (or the cache) produced the bundle, `"fallback"` for the
/// explicit strip-only fallback, `"off"` when optimization was not
/// requested. Keeping fallback distinct prevents a later run with a
/// working wasm-opt from treating strip-only output as optimized.
fn optimize(
    root: &Path,
    crate_dir: &Path,
    name: &str,
    path: &Path,
    enabled: bool,
) -> Result<&'static str, String> {
    if !enabled {
        return Ok("off");
    }
    let Some(mut command) = wasm_opt_command(root) else {
        println!("  wasm-opt not found; stripping names only");
        strip_name_section(path)?;
        return Ok("fallback");
    };
    // Content-addressed cache: identical bindgen output + identical
    // wasm-opt binary/level reuses the previously optimized (and
    // name-stripped) bundle instead of paying the opt pass again.
    let mut identity = command
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ");
    if let Ok(meta) = std::fs::metadata(&command[0]) {
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        identity.push_str(&format!(" len={} mtime={mtime}", meta.len()));
    }
    let input_hash = hash_file(path)?;
    let cache_key = hash_key(&[
        &identity,
        OPT_LEVEL,
        "--enable-simd",
        &STAMP_VERSION.to_string(),
        &input_hash,
    ]);
    let cache = opt_cache_path(crate_dir, name, &cache_key);
    if let Ok(entry) = std::fs::read(&cache) {
        if let Some(wasm) = cached_wasm(&entry) {
            std::fs::write(path, wasm).map_err(|e| {
                format!(
                    "could not restore optimized wasm from cache {}: {e}",
                    cache.display()
                )
            })?;
            println!(
                "  wasm-opt cache hit ({})",
                cache.file_name().unwrap_or_default().to_string_lossy()
            );
            return Ok("applied");
        }
        println!("  ignoring corrupt wasm-opt cache {}", cache.display());
    }
    let temporary = path.with_extension("wasm.opt");
    command.push(OPT_LEVEL.into());
    command.push("--enable-simd".into());
    command.push(path.as_os_str().to_os_string());
    command.push("-o".into());
    command.push(temporary.as_os_str().to_os_string());
    let mut cmd = Command::new(&command[0]);
    cmd.args(&command[1..]).current_dir(root);
    match run(&mut cmd) {
        Ok(()) => {
            std::fs::rename(&temporary, path).map_err(|e| {
                format!(
                    "could not replace {} with optimized wasm: {e}",
                    path.display()
                )
            })?;
            strip_name_section(path)?;
            store_opt_cache(&cache, path, name);
            Ok("applied")
        }
        Err(error) => {
            // Fallback is explicit and printed, never silent. Fallback
            // results are deliberately not cached.
            println!("  wasm-opt failed ({error}); stripping names only");
            let _ = std::fs::remove_file(&temporary);
            strip_name_section(path)?;
            Ok("fallback")
        }
    }
}

fn gzip_write(data: &[u8], gz: &Path) -> Result<(), String> {
    // gzip at GZIP_LEVEL with mtime 0 (deterministic output).
    let mut encoder = flate2::GzBuilder::new()
        .mtime(0)
        .write(Vec::new(), flate2::Compression::new(GZIP_LEVEL));
    encoder
        .write_all(data)
        .map_err(|e| format!("gzip compression failed: {e}"))?;
    let finished = encoder
        .finish()
        .map_err(|e| format!("gzip compression failed: {e}"))?;
    std::fs::write(gz, &finished).map_err(|e| format!("could not write {}: {e}", gz.display()))?;
    let size = std::fs::metadata(gz).map(|m| m.len()).unwrap_or(0);
    println!(
        "  gzip {}: {} bytes",
        gz.file_name().unwrap_or_default().to_string_lossy(),
        commas(size)
    );
    Ok(())
}

fn brotli_write(data: &[u8], br: &Path) -> Result<(), String> {
    let mut writer = brotli::CompressorWriter::new(Vec::new(), 4096, BROTLI_QUALITY, BROTLI_LGWIN);
    writer
        .write_all(data)
        .map_err(|e| format!("brotli compression failed: {e}"))?;
    let mut finished = writer.into_inner();
    finished
        .flush()
        .map_err(|e| format!("brotli compression failed: {e}"))?;
    std::fs::write(br, &finished).map_err(|e| format!("could not write {}: {e}", br.display()))?;
    let size = std::fs::metadata(br).map(|m| m.len()).unwrap_or(0);
    println!(
        "  brotli {}: {} bytes",
        br.file_name().unwrap_or_default().to_string_lossy(),
        commas(size)
    );
    Ok(())
}

fn compress(path: &Path, enabled: bool) -> Result<(), String> {
    let gz = path.with_extension("wasm.gz");
    let br = path.with_extension("wasm.br");
    if !enabled {
        let _ = std::fs::remove_file(&gz);
        let _ = std::fs::remove_file(&br);
        return Ok(());
    }
    if !path.is_file() {
        return Err(format!("cannot compress missing wasm: {}", path.display()));
    }
    let data =
        std::fs::read(path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    // gzip and brotli are independent encodes of the same bytes; run
    // them concurrently. Both are attempted even if one fails, and
    // the first error (gzip preferred) is reported.
    let (gz_result, br_result) = std::thread::scope(|scope| {
        let gz_handle = scope.spawn(|| gzip_write(&data, &gz));
        let br_result = brotli_write(&data, &br);
        let gz_result = gz_handle
            .join()
            .unwrap_or_else(|_| Err("gzip compression thread panicked".to_string()));
        (gz_result, br_result)
    });
    match (gz_result, br_result) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(e), _) | (_, Err(e)) => {
            // Remove both sidecars so a stale `.br`/`.gz` from a
            // previous bundle can never be served against new Wasm.
            let _ = std::fs::remove_file(&gz);
            let _ = std::fs::remove_file(&br);
            Err(e)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn build_crate(
    root: &Path,
    crate_dir: &Path,
    out: &Path,
    name: &str,
    profile: &str,
    optimize_wasm: bool,
    compress_wasm: bool,
    bindgen_version: &str,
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
        // Pin the target dir so CARGO_TARGET_DIR/build.target-dir in
        // the environment cannot redirect artifacts away from the
        // path target_wasm() (and the stamps/cache) assume.
        "--target-dir",
    ])
    .arg(crate_dir.join("target"))
    .args(["--manifest-path"])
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
    // Skip-if-unchanged: cargo already decided whether recompilation
    // was needed; if the resulting Wasm fingerprint and every setting
    // match the stored stamp and the outputs are all present, the
    // expensive bindgen/wasm-opt/compress steps would only reproduce
    // byte-identical files.
    let stamp_pre = build_stamp(profile, compress_wasm, bindgen_version, &hash_file(&wasm)?);
    let stamp_file = stamp_path(crate_dir, name);
    if outputs_ready(out, name, compress_wasm)
        && read_stamp(&stamp_file)
            .map(|stored| {
                stamp_matches(&stored, &stamp_pre, optimize_wasm, compress_wasm, out, name)
            })
            .unwrap_or(false)
    {
        touch_outputs(out, name);
        println!("{name}: unchanged, skipping bindgen/wasm-opt/compress");
        return Ok(());
    }
    std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
    run(Command::new("wasm-bindgen")
        .args(["--target", "web", "--out-dir"])
        .arg(out)
        .args(["--out-name", name])
        .arg(&wasm)
        .current_dir(root))?;
    let built = out.join(format!("{name}_bg.wasm"));
    require_non_empty(&built)?;
    let opt_outcome = optimize(root, crate_dir, name, &built, optimize_wasm)?;
    require_non_empty(&built)?;
    compress(&built, compress_wasm)?;
    if compress_wasm {
        require_non_empty(&built.with_extension("wasm.gz"))?;
        require_non_empty(&built.with_extension("wasm.br"))?;
    }
    // Stamp is written last, only after every step succeeded, and
    // records the wasm-opt outcome plus every output fingerprint.
    let mut stamp = format!(
        "{stamp_pre} opt={opt_outcome} out={} js={}",
        hash_file(&built)?,
        hash_file(&out.join(format!("{name}.js")))?
    );
    if compress_wasm {
        stamp.push_str(&format!(
            " gz={} br={}",
            hash_file(&built.with_extension("wasm.gz"))?,
            hash_file(&built.with_extension("wasm.br"))?
        ));
    }
    write_stamp(&stamp_file, &stamp)?;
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
    if profile == "fast" {
        println!(
            "warning: building with --profile fast (local iteration only; \
             these bundles must never be deployed or released)"
        );
    }
    // The two crates are independent (separate target dirs and output
    // dirs), so build them concurrently. Both are attempted even if
    // one fails; the engine's error is reported first.
    let version = version.trim().to_string();
    std::thread::scope(|scope| {
        let engine_root = root.to_path_buf();
        let engine_dir = engine_crate(root);
        let engine_out = root.join("web/rust-engine");
        let engine_version = version.clone();
        let engine_handle = scope.spawn(move || {
            build_crate(
                &engine_root,
                &engine_dir,
                &engine_out,
                "mesh_mix_engine",
                profile,
                optimize_wasm,
                compress_wasm,
                &engine_version,
            )
        });
        let gpu_root = root.to_path_buf();
        let gpu_dir = gpu_crate(root);
        let gpu_out = root.join("web/gpu-engine");
        let gpu_handle = scope.spawn(move || {
            build_crate(
                &gpu_root,
                &gpu_dir,
                &gpu_out,
                "mesh_mix_gpu",
                profile,
                optimize_wasm,
                compress_wasm,
                &version,
            )
        });
        let engine_result = engine_handle
            .join()
            .unwrap_or_else(|_| Err("engine build thread panicked".to_string()));
        let gpu_result = gpu_handle
            .join()
            .unwrap_or_else(|_| Err("gpu build thread panicked".to_string()));
        match (engine_result, gpu_result) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(e), Ok(())) => Err(e),
            (Ok(()), Err(e)) => Err(e),
            (Err(a), Err(b)) => Err(format!("{a}\n{b}")),
        }
    })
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

/// Profile recorded in a crate's build stamp, if any.
fn stamped_profile(crate_dir: &Path, name: &str) -> Option<String> {
    let stamp = read_stamp(&stamp_path(crate_dir, name))?;
    stamp_token(&stamp, "profile").map(str::to_string)
}

fn needs_build(root: &Path, profile: &str) -> bool {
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
    // The engine patches ogeom-mesh with a local crate; a change there must
    // make the launcher rebuild even though cargo's own fingerprint lives
    // outside the scanned crate sources.
    let vendor = root.join("rust/vendor");
    inputs.push(vendor.join("ogeom-mesh/Cargo.toml"));
    collect_rs(&vendor, &mut inputs);
    if inputs.iter().any(|p| {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .map(|t| t > oldest)
            .unwrap_or(false)
    }) {
        return true;
    }
    // Stamp check: mtimes alone cannot tell a `fast` bundle from a
    // `release` one (both are freshly written), so also require each
    // crate's stamp to name the wanted profile and the current cargo
    // Wasm fingerprint. A missing stamp (e.g. `target/` cleaned while
    // bundles remained) rebuilds conservatively.
    for (crate_dir, name, engine) in [
        (engine_crate(root), "mesh_mix_engine", true),
        (gpu_crate(root), "mesh_mix_gpu", false),
    ] {
        let Some(stamp) = read_stamp(&stamp_path(&crate_dir, name)) else {
            return true;
        };
        if stamp_token(&stamp, "profile") != Some(profile)
            || stamp_token(&stamp, "cv").and_then(|v| v.parse().ok()) != Some(STAMP_VERSION)
        {
            return true;
        }
        // Compression must match the wanted profile too: a release
        // bundle built `--no-compress` (no sidecars) must not satisfy
        // a release launcher run, and vice versa. The wasm-opt
        // outcome is deliberately not required here: the launcher's
        // no-optimizer fallback is an explicit, printed degradation,
        // and requiring `applied` would rebuild on every launch on
        // machines without binaryen.
        let compress = profile == "release";
        let want_compress = if compress { "true" } else { "false" };
        if stamp_token(&stamp, "compress") != Some(want_compress) {
            return true;
        }
        let out = if engine {
            root.join("web/rust-engine")
        } else {
            root.join("web/gpu-engine")
        };
        if !outputs_match_stamp(&stamp, &out, name, compress) {
            return true;
        }
        let wasm = target_wasm(&crate_dir, profile, engine);
        let Ok(current) = hash_file(&wasm) else {
            return true;
        };
        if stamp_token(&stamp, "wasm") != Some(current.as_str()) {
            return true;
        }
    }
    false
}

fn launcher_build(root: &Path, fast: bool) -> Result<(), String> {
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
    if fast {
        // Local-iteration build: existing `fast` cargo profile, no
        // wasm-opt, no compression sidecars. The stamp records
        // profile=fast, so a later release launcher run rebuilds
        // instead of silently serving these bundles.
        println!(
            "warning: --fast builds unoptimized bundles for local iteration only; \
             never deploy or release them"
        );
        return build_bundles(root, "fast", false, false);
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
            .args(["build", "--release", "--bin", "serve", "--target-dir"])
            .arg(engine_crate(root).join("target"))
            .args(["--manifest-path"])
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

fn launcher(port: u16, no_setup: bool, rebuild: bool, fast: bool) -> Result<(), String> {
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
        if stamped_profile(&engine_crate(&root), "mesh_mix_engine").as_deref() == Some("fast") {
            eprintln!(
                "warning: serving --fast bundles built for local iteration; \
                 they are unoptimized and must not be deployed"
            );
        }
    } else if rebuild || needs_build(&root, if fast { "fast" } else { "release" }) {
        launcher_build(&root, fast)?;
    }
    run_server(&root, port)
}

// ---------------------------------------------------------------------------

fn usage() {
    eprintln!(
        "Usage:\n  \
         xtask [--port N] [--no-setup | --rebuild] [--fast]   build if stale, then serve (--fast: unoptimized local-iteration bundles, never deploy)\n  \
         xtask build [--profile release|fast] [--no-opt] [--no-compress]   (fast profile: local iteration only, never deploy)\n  \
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
            let mut fast = false;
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
                    "--fast" => {
                        fast = true;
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
            if no_setup && fast {
                eprintln!("Use either --no-setup or --fast.");
                return ExitCode::from(2);
            }
            launcher(port, no_setup, rebuild, fast)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv1a64_known_vectors() {
        // Published FNV-1a 64-bit test vectors.
        assert_eq!(fnv1a64(FNV_OFFSET, b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64(FNV_OFFSET, b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a64(FNV_OFFSET, b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn hash_key_separates_parts() {
        assert_ne!(hash_key(&["ab", "c"]), hash_key(&["a", "bc"]));
        assert_ne!(hash_key(&["x"]), hash_key(&["x", "y"]));
        assert_eq!(hash_key(&["x", "y"]), hash_key(&["x", "y"]));
    }

    #[test]
    fn cache_rejects_truncated_and_same_size_corrupt_payloads() {
        let wasm = b"\0asm\x01\0\0\0\0\x01\0";
        let mut entry = fnv1a64(FNV_OFFSET, wasm).to_le_bytes().to_vec();
        entry.extend_from_slice(wasm);
        assert_eq!(cached_wasm(&entry), Some(wasm.as_slice()));
        assert_eq!(cached_wasm(&entry[..entry.len() - 1]), None);
        *entry.last_mut().unwrap() ^= 1;
        assert_eq!(cached_wasm(&entry), None);
        assert_eq!(cached_wasm(wasm), None);
    }

    #[test]
    fn stamp_round_trips_profile_and_wasm() {
        let stamp = build_stamp("release", true, "0.2.130", "0123abcd:12345");
        assert_eq!(stamp_token(&stamp, "profile"), Some("release"));
        assert_eq!(stamp_token(&stamp, "wasm"), Some("0123abcd:12345"));
        assert_eq!(stamp_token(&stamp, "bindgen"), Some("0.2.130"));
        assert_eq!(stamp_token(&stamp, "missing"), None);
        // Level tokens must not collide with the output-fingerprint
        // tokens (`gz=`, `br=`) appended at stamp-write time:
        // stamp_token returns the first match.
        assert_eq!(stamp_token(&stamp, "gzlevel"), Some("9"));
        assert_eq!(stamp_token(&stamp, "gz"), None);
        assert_eq!(stamp_token(&stamp, "br"), None);
        let fast = build_stamp("fast", false, "0.2.130", "0123abcd:12345");
        assert_eq!(stamp_token(&fast, "profile"), Some("fast"));
        assert_ne!(stamp, fast);
        // Verbose `wasm-bindgen --version` output tokenizes to the
        // version word only.
        let verbose = build_stamp("release", true, "wasm-bindgen 0.2.130 (abc123)", "f:1");
        assert_eq!(stamp_token(&verbose, "bindgen"), Some("0.2.130"));
    }
}
