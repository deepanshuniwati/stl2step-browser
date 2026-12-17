//! Loopback static server for the browser app (replaces `web/serve.py`).
//!
//! Native-only binary (the Wasm build compiles `--lib` only). Std-only:
//! serves the precompressed `.wasm.br`/`.wasm.gz` siblings when the client
//! accepts them, confines paths to an allowlist under the repo root, and
//! sends the same security headers as the Python server did.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const APP_FILES: &[&str] = &[
    "index.html",
    "app.js",
    "frame-guard.js",
    "style.css",
    "gpu-preview.js",
    "rust-engine.js",
    "rust-worker.js",
    "mesh-preview.js",
    "favicon.png",
];
const APP_DIRECTORIES: &[&str] = &["samples", "rust-engine", "gpu-engine", "tests"];
const PUBLIC_FILES: &[&str] = &[
    "LICENSE",
    "NOTICE.md",
    "THIRD_PARTY_NOTICES.md",
    ".well-known/security.txt",
];
const SECURITY_HEADERS: &[(&str, &str)] = &[
    ("X-Content-Type-Options", "nosniff"),
    ("Referrer-Policy", "no-referrer"),
    ("X-Frame-Options", "DENY"),
    (
        "Permissions-Policy",
        "camera=(), microphone=(), geolocation=(), payment=(), usb=()",
    ),
    (
        "Content-Security-Policy",
        "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; \
         style-src 'self'; img-src 'self' data:; font-src 'self'; \
         connect-src 'self'; worker-src 'self'; child-src 'self'; \
         media-src 'none'; object-src 'none'; frame-src 'none'; \
         frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
    ),
];

/// Only the browser app, its test inputs and legal files are served.
fn public_path(rel: &Path) -> bool {
    let posix = rel.to_string_lossy().replace('\\', "/");
    if posix == "web" || PUBLIC_FILES.contains(&posix.as_str()) {
        return true;
    }
    let parts: Vec<String> = posix.split('/').map(str::to_string).collect();
    if parts.len() < 2 {
        return false;
    }
    if parts[0] == "web" {
        if parts.len() == 2 {
            return APP_FILES.contains(&parts[1].as_str());
        }
        return APP_DIRECTORIES.contains(&parts[1].as_str());
    }
    parts[0] == "output" && parts[1] == "playwright" || parts[0] == "tests" && parts[1] == "models"
}

fn find_root() -> PathBuf {
    let start = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut dir = Some(start.as_path());
    while let Some(d) = dir {
        if d.join("web/index.html").is_file() {
            return d.to_path_buf();
        }
        dir = d.parent();
    }
    // Fall back to walking up from the executable (cargo target dir).
    let exe = std::env::current_exe().unwrap_or_default();
    let mut dir = exe.parent();
    while let Some(d) = dir {
        if d.join("web/index.html").is_file() {
            return d.to_path_buf();
        }
        dir = d.parent();
    }
    start
}

/// Percent-decode and normalize a URL path into components under the root.
/// Returns `None` if the path escapes the root.
fn resolve(root: &Path, raw_path: &str) -> Option<PathBuf> {
    let decoded = percent_decode(raw_path)?;
    let text = String::from_utf8(decoded).ok()?;
    let mut parts: Vec<String> = Vec::new();
    for part in text.split('/') {
        // Reject backslashes outright: on Windows they are path separators
        // and must not smuggle traversal past the component checks below.
        if part.contains('\\') {
            return None;
        }
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    // Would escape the root; keep a sentinel the allowlist
                    // rejects by falling outside every public prefix.
                    parts.push("..".to_string());
                }
            }
            other => parts.push(other.to_string()),
        }
    }
    if parts.iter().any(|p| p == "..") {
        return None;
    }
    let mut target = root.to_path_buf();
    for part in &parts {
        target.push(part);
    }
    Some(target)
}

fn percent_decode(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(out)
}

fn mime_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "html" | "htm" => "text/html",
        "js" | "mjs" => "text/javascript",
        "css" => "text/css",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "json" => "application/json",
        "md" => "text/markdown",
        "txt" => "text/plain",
        "stl" => "model/stl",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        _ => "application/octet-stream",
    }
}

const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn imf_fixdate(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let tod = secs % 86_400;
    // Howard Hinnant's civil-from-days algorithm.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    let weekday = WEEKDAYS[((days % 7 + 11) % 7) as usize];
    let month_name = MONTHS[(month - 1) as usize];
    format!(
        "{weekday}, {day:02} {month_name} {year:04} {:02}:{:02}:{:02} GMT",
        tod / 3600,
        tod / 60 % 60,
        tod % 60,
    )
}

fn mtime_secs(path: &Path) -> Option<u64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    modified
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

struct Request {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Request> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let complete = loop {
        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
            break true;
        }
        if buf.len() > 64 * 1024 {
            break false;
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break false,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    };
    if !complete {
        return None;
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines = text.split("\r\n");
    let first = lines.next()?;
    let mut parts = first.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    let headers = lines
        .take_while(|line| !line.is_empty())
        .filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            Some((key.trim().to_string(), value.trim().to_string()))
        })
        .collect();
    Some(Request {
        method,
        target,
        headers,
    })
}

struct Response {
    status: u16,
    reason: &'static str,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Response {
    fn error(status: u16, reason: &'static str) -> Self {
        let body = format!(
            "<!DOCTYPE HTML><html><head><title>{status} {reason}</title></head>\
             <body><h1>{status} {reason}</h1></body></html>"
        )
        .into_bytes();
        Response {
            status,
            reason,
            headers: vec![("Content-Type".into(), "text/html;charset=utf-8".into())],
            body,
        }
    }

    fn write(&self, stream: &mut TcpStream, head_only: bool) {
        let mut out = format!("HTTP/1.1 {} {}\r\n", self.status, self.reason);
        for (key, value) in SECURITY_HEADERS {
            out.push_str(&format!("{key}: {value}\r\n"));
        }
        out.push_str(&format!(
            "Date: {}\r\n",
            imf_fixdate(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0)
            )
        ));
        for (key, value) in &self.headers {
            out.push_str(&format!("{key}: {value}\r\n"));
        }
        out.push_str(&format!("Content-Length: {}\r\n", self.body.len()));
        out.push_str("Connection: close\r\n\r\n");
        let _ = stream.write_all(out.as_bytes());
        if !head_only {
            let _ = stream.write_all(&self.body);
        }
        let _ = stream.flush();
    }
}

fn serve_file(path: &Path, request: &Request, wasm: bool) -> Response {
    let (file_path, encoding): (PathBuf, Option<&str>) = if wasm {
        let accept = request
            .header("Accept-Encoding")
            .unwrap_or("")
            .to_lowercase();
        let br = path.with_extension("wasm.br");
        let gz = path.with_extension("wasm.gz");
        if accept.contains("br") && br.is_file() {
            (br, Some("br"))
        } else if accept.contains("gzip") && gz.is_file() {
            (gz, Some("gzip"))
        } else {
            (path.to_path_buf(), None)
        }
    } else {
        (path.to_path_buf(), None)
    };
    let Some(modified) = mtime_secs(&file_path) else {
        return Response::error(404, "Not Found");
    };
    let last_modified = imf_fixdate(modified);
    if request.header("If-Modified-Since") == Some(last_modified.as_str()) {
        let mut headers = vec![("Vary".into(), "Accept-Encoding".into())];
        if wasm {
            headers.push((
                "Cache-Control".into(),
                "public, max-age=0, must-revalidate".into(),
            ));
        }
        return Response {
            status: 304,
            reason: "Not Modified",
            headers,
            body: Vec::new(),
        };
    }
    let Ok(mut file) = std::fs::File::open(&file_path) else {
        return Response::error(404, "Not Found");
    };
    let mut body = Vec::new();
    if file.read_to_end(&mut body).is_err() {
        return Response::error(404, "Not Found");
    }
    let mut headers = vec![
        (
            "Content-Type".into(),
            if wasm {
                "application/wasm".into()
            } else {
                mime_type(&file_path).into()
            },
        ),
        ("Last-Modified".into(), last_modified),
    ];
    if let Some(enc) = encoding {
        headers.push(("Content-Encoding".into(), enc.to_string()));
        headers.push(("Vary".into(), "Accept-Encoding".into()));
    }
    if wasm {
        headers.push((
            "Cache-Control".into(),
            "public, max-age=0, must-revalidate".into(),
        ));
    }
    Response {
        status: 200,
        reason: "OK",
        headers,
        body,
    }
}

fn handle(root: &Path, port: u16, request: &Request) -> Response {
    let host_ok = matches!(
        request.header("Host"),
        Some(host) if host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}")
    );
    if !host_ok {
        return Response::error(403, "Forbidden");
    }
    if request.method != "GET" && request.method != "HEAD" {
        return Response::error(501, "Unsupported method");
    }
    let route = request.target.split('?').next().unwrap_or("/");
    if route == "/" {
        return Response {
            status: 302,
            reason: "Found",
            headers: vec![("Location".into(), "/web/".into())],
            body: Vec::new(),
        };
    }
    let Some(target) = resolve(root, route) else {
        return Response::error(404, "Not Found");
    };
    if !target.starts_with(root) {
        return Response::error(404, "Not Found");
    }
    let Ok(rel) = target.strip_prefix(root) else {
        return Response::error(404, "Not Found");
    };
    // Symlink confinement: the canonical target must stay under the root
    // and must itself satisfy the allowlist (a symlink inside an allowed
    // directory must not smuggle in a disallowed path).
    if let Ok(canonical_root) = root.canonicalize()
        && let Ok(canonical) = target.canonicalize()
    {
        if !canonical.starts_with(&canonical_root) {
            return Response::error(404, "Not Found");
        }
        if let Ok(canonical_rel) = canonical.strip_prefix(&canonical_root)
            && !public_path(canonical_rel)
        {
            return Response::error(404, "Not Found");
        }
    }
    if !public_path(rel) {
        return Response::error(404, "Not Found");
    }
    if target.is_dir() {
        if !route.ends_with('/') {
            let query = request
                .target
                .split_once('?')
                .map(|(_, q)| format!("?{q}"))
                .unwrap_or_default();
            return Response {
                status: 301,
                reason: "Moved Permanently",
                headers: vec![("Location".into(), format!("{route}/{query}"))],
                body: Vec::new(),
            };
        }
        for index_name in ["index.html", "index.htm"] {
            let index = target.join(index_name);
            if index.is_file() {
                return serve_file(&index, request, false);
            }
        }
        return Response::error(404, "Not Found");
    }
    if !target.is_file() {
        return Response::error(404, "Not Found");
    }
    let wasm = target.extension().is_some_and(|e| e == "wasm");
    serve_file(&target, request, wasm)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut port: u16 = 8765;
    let mut root: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--port" if i + 1 < args.len() => {
                port = args[i + 1].parse().unwrap_or_else(|_| {
                    eprintln!("--port must be an integer");
                    std::process::exit(2);
                });
                i += 2;
            }
            "--root" if i + 1 < args.len() => {
                root = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "-h" | "--help" => {
                println!("Usage: serve [--port N] [--root DIR]  (default port 8765)");
                return;
            }
            other => {
                eprintln!("unknown argument: {other}");
                std::process::exit(2);
            }
        }
    }
    let root = root.unwrap_or_else(find_root);
    let listener = TcpListener::bind(("127.0.0.1", port)).unwrap_or_else(|error| {
        eprintln!("could not bind 127.0.0.1:{port}: {error}");
        std::process::exit(1);
    });
    let actual_port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
    println!("STL2STEP Browser at http://127.0.0.1:{actual_port}/web/");
    let _ = std::io::stdout().flush();
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let root = root.clone();
        std::thread::spawn(move || {
            let Some(request) = read_request(&mut stream) else {
                return;
            };
            // Host check needs the bound port; use the listener's port via
            // the socket's local address.
            let local_port = stream.local_addr().map(|a| a.port()).unwrap_or(8765);
            let response = handle(&root, local_port, &request);
            response.write(&mut stream, request.method == "HEAD");
        });
    }
}
