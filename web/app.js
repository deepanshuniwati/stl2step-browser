import {setupGpuPreview} from "./gpu-preview.js?v=23";

const picker = document.querySelector("#stl");
const convertButton = document.querySelector("#convert");
const sampleButton = document.querySelector("#sample");
const cancelButton = document.querySelector("#cancel");
const status = document.querySelector("#status");
const download = document.querySelector("#download");
const engineOptions = document.querySelector("#engine-options");
const engineMode = document.querySelector("#engine-mode");
const details = document.querySelector("#details");
const maxBinaryStlBytes = 84 + 50 * 1_000_000;
const format = new Intl.NumberFormat(undefined, {maximumFractionDigits: 6});

let rustEngine;
let runToken = 0;
let outputURL;
let outputName;
let gpuPreviewPromise;

function ensureGpuPreview() {
  gpuPreviewPromise ??= setupGpuPreview();
  return gpuPreviewPromise;
}

const browserDetails = details.textContent;
const desktopAvailable = fetch("../api/engine", {cache: "no-store"})
  .then(async (response) => response.ok && (await response.json()).desktop === true)
  .catch(() => false)
  .then((available) => {
    engineOptions.hidden = !available;
    if (available) updateEngineDetails();
    return available;
  });

function updateEngineDetails() {
  details.textContent = engineMode.value === "desktop"
    ? "Desktop Auto reconstruction · STL up to 50 MB · Files stay on this device"
    : browserDetails;
}

function setBusy(busy) {
  picker.disabled = busy;
  engineMode.disabled = busy;
  sampleButton.disabled = busy;
  convertButton.disabled = busy || !picker.files.length;
  cancelButton.hidden = !busy || (engineMode.value === "desktop" && !engineOptions.hidden);
}

function clearDownload() {
  if (outputURL) URL.revokeObjectURL(outputURL);
  outputURL = undefined;
  download.removeAttribute("href");
  download.hidden = true;
}

function setStatus(message, failed = false) {
  status.textContent = message;
  status.classList.toggle("error", failed);
}

function offerDownload(chunks) {
  outputURL = URL.createObjectURL(new Blob(chunks, {type: "model/step"}));
  download.href = outputURL;
  download.download = outputName;
  download.hidden = false;
}

function dimensions(spans) {
  return spans.map((value) => format.format(value)).join(" × ");
}

function faceSummary(report) {
  const faces = report.faces ?? 0;
  if (faces === 6 && report.planes === 6 && !report.curved_faces) return "six planar faces";
  const parts = [];
  const add = (count, singular, plural) => {
    if (count) parts.push(`${count} ${count === 1 ? singular : plural}`);
  };
  add(report.planes, "plane", "planes");
  add(report.cylinders, "cylinder", "cylinders");
  add(report.cones, "cone", "cones");
  add(report.spheres, "sphere", "spheres");
  add(report.tori, "torus", "tori");
  add(report.freeform_faces, "freeform face", "freeform faces");
  const suffix = parts.length ? ` (${parts.join(", ")})` : "";
  return `${faces} CAD ${faces === 1 ? "face" : "faces"}${suffix}`;
}

function repairSummary(report) {
  const repair = report.repair;
  if (!repair?.attempted) return "";
  const parts = [];
  const add = (count, singular, plural) => {
    if (count) parts.push(`${count} ${count === 1 ? singular : plural}`);
  };
  add(repair.vertices_welded, "vertex welded", "vertices welded");
  add(repair.windings_flipped, "triangle re-wound", "triangles re-wound");
  add(repair.holes_filled, "hole filled", "holes filled");
  add(repair.large_holes_filled, "large opening filled flat", "large openings filled flat");
  if (repair.border_stitched) parts.push("border cracks stitched");
  add(repair.cracks_sealed, "crack sealed", "cracks sealed");
  add(repair.degenerate_removed, "degenerate triangle removed", "degenerate triangles removed");
  add(repair.duplicate_removed, "duplicate triangle removed", "duplicate triangles removed");
  add(repair.flaps_removed, "dangling triangle removed", "dangling triangles removed");
  if (repair.self_intersections_resolved) {
    parts.push(`${repair.self_intersections_found} crossing(s) resolved`);
  }
  add(repair.holes_unfilled, "hole left open", "holes left open");
  add(repair.open_edges, "open edge", "open edges");
  add(repair.non_manifold_edges, "non-manifold edge", "non-manifold edges");
  return parts.length ? ` Repaired: ${parts.join(", ")}.` : "";
}

function judgeSummary(report) {
  const judge = report.judge;
  if (!judge) return "";
  const fallback = report.fallback === "faceted" ? " Exact facets were used." : "";
  if (judge.ok) {
    const within = (100 * (judge.within2 ?? 0)).toFixed(1);
    const limit = (2 * (judge.tolerance ?? 0)).toPrecision(2);
    const again = judge.rechecked ? " A second, finer check confirmed it." : "";
    return ` File checked: ${within}% of the surface is within ${limit} mm of the mesh.${again}${fallback}`;
  }
  return ` Warning: ${judge.summary || "the result does not follow the mesh closely enough."}${fallback}`;
}

function showRustResult(data) {
  const report = JSON.parse(data.report);
  const good = report.closed === true && report.step_solids === 1;
  const checked = report.judge?.ok !== false;
  const summary = good
    ? `Verified one solid with ${faceSummary(report)}`
    : `The Rust engine exported a STEP with warnings: ${faceSummary(report)}`;
  const hintNote = report.fast_path
    ? (report.fast_path === "sphere"
      ? " · exact sphere from GPU hint"
      : ` · exact ${report.fast_path} fast path`)
    : "";
  setStatus(`${summary}. ${dimensions(report.spans)} mm overall · ${format.format(report.volume)} mm³${hintNote}.` +
    repairSummary(report) + judgeSummary(report), !good || !checked);
  offerDownload([data.step]);
  window.meshMixLastResult = {mode: "rust", report, step: data.step};
}

function estimatedTriangles(bytes) {
  const buffer = bytes instanceof ArrayBuffer ? bytes : bytes.buffer;
  const offset = bytes.byteOffset || 0;
  const length = bytes.byteLength;
  if (length >= 84) {
    const count = new DataView(buffer, offset, length).getUint32(80, true);
    if (count > 0 && count <= 2_000_000 && 84 + count * 50 <= length) return count;
  }
  // ASCII STL is usually several hundred bytes per facet; this is only a
  // deadline estimate, not a parser.
  return Math.max(1, Math.floor(length / 180));
}

function rustTimeout(bytes) {
  if (window.meshMixRustConfig?.timeoutMs) return window.meshMixRustConfig.timeoutMs;
  // Recognition on a large freeform mesh is the slow stage in Wasm. Give it
  // 2 minutes plus 0.9 s per 1,000 estimated triangles, capped at 20 min.
  const extra = estimatedTriangles(bytes) * 0.9;
  return Math.min(1_200_000, 120_000 + extra);
}

async function convertRust(bytes, token, hint = null) {
  if (token !== runToken) throw new Error("Cancelled.");
  const {takeIdleEngine, keepIdleEngine} = await import("./rust-engine.js?v=23");
  rustEngine ??= takeIdleEngine();
  try {
    const timeout = rustTimeout(bytes);
    if (estimatedTriangles(bytes) > 50_000) {
      setStatus(`Converting a large STL (up to ${Math.round(timeout / 60_000)} min)…`);
    }
    const data = await rustEngine.convert(
      new Uint8Array(bytes),
      timeout,
      (stage) => {
        if (token !== runToken) return;
        setStatus(`${stage.charAt(0).toUpperCase()}${stage.slice(1)}…`);
      },
      hint,
    );
    const engine = rustEngine;
    rustEngine = undefined;
    keepIdleEngine(engine);
    return data;
  } catch (error) {
    rustEngine?.terminate();
    rustEngine = undefined;
    throw error;
  }
}

async function convertDesktop(file) {
  setStatus("Starting the desktop Auto engine…");
  const response = await fetch("../api/convert", {
    method: "POST",
    headers: {"Content-Type": "application/octet-stream"},
    body: file,
  });
  if (!response.ok) {
    const failure = await response.json().catch(() => ({}));
    throw new Error(failure.error || "The local desktop engine could not start.");
  }
  if (!response.headers.get("Content-Type")?.startsWith("application/x-ndjson")) {
    throw new Error("The local desktop engine returned an unexpected response.");
  }

  const chunks = [];
  let pending = "";
  let metrics;
  for await (const text of response.body.pipeThrough(new TextDecoderStream())) {
    const lines = (pending + text).split("\n");
    pending = lines.pop();
    for (const line of lines) {
      const event = JSON.parse(line);
      if (event.type === "stage") setStatus(event.message);
      if (event.type === "error") throw new Error(event.message);
      if (event.type === "step") {
        chunks.push(Uint8Array.from(atob(event.data), (byte) => byte.charCodeAt(0)));
      }
      if (event.type === "result") metrics = event.metrics;
    }
  }
  if (!metrics || !chunks.length) {
    throw new Error("The desktop engine did not finish sending the STEP file.");
  }

  const solidCount = format.format(metrics.solids ?? 0);
  const faceCount = format.format(metrics.faces ?? 0);
  const solidLabel = metrics.solids === 1 ? "solid" : "solids";
  const faceLabel = metrics.faces === 1 ? "face" : "faces";
  const clean = metrics.valid === true && metrics.checked && metrics.check_ok && metrics.solids > 0;
  const summary = clean ? "Desktop Auto verified the STEP" : "Desktop Auto exported the STEP with validation warnings";
  setStatus(`${summary}. ${solidCount} ${solidLabel} · ${faceCount} CAD ${faceLabel}.`);
  window.meshMixLastResult = {mode: "desktop", metrics};
  offerDownload(chunks);
}

function cancelCurrent() {
  runToken += 1;
  if (rustEngine) {
    rustEngine.cancel();
    rustEngine = undefined;
  }
  clearDownload();
  setStatus("Cancelled. Choose an STL to convert.");
  setBusy(false);
}

async function run(getFile) {
  const token = ++runToken;
  clearDownload();
  setBusy(true);
  setStatus("Reading STL…");
  try {
    const file = await getFile();
    if (!/\.stl$/i.test(file.name)) throw new Error("Choose an STL file (.stl).");
    if (file.size > maxBinaryStlBytes) {
      throw new Error("Choose an STL with at most 1 million triangles (50 MB as binary STL).");
    }
    outputName = file.name.replace(/\.stl$/i, "") + ".step";
    if (await desktopAvailable && engineMode.value === "desktop") {
      await convertDesktop(file);
      return;
    }
    const bytes = await file.arrayBuffer();
    if (token !== runToken) return;
    const preview = await ensureGpuPreview();
    let hint = null;
    if (preview && token === runToken) {
      try {
        const analysis = await preview.load(bytes, file.name);
        hint = analysis?.hint ? JSON.stringify(analysis.hint) : null;
      } catch (error) {
        console.warn("GPU preview failed; conversion continues.", error);
      }
    }
    if (token !== runToken) return;
    setStatus("Converting with the Rust/WASM engine…");
    const data = await convertRust(bytes, token, hint);
    if (token !== runToken) return;
    showRustResult(data);
  } catch (error) {
    if (token !== runToken || error.name === "RustEngineCancelled") return;
    setStatus(error.message, true);
  } finally {
    if (token === runToken) setBusy(false);
  }
}

engineMode.addEventListener("change", () => {
  clearDownload();
  updateEngineDetails();
  setStatus(picker.files.length ? `Selected ${picker.files[0].name}.` : "Choose an STL or try the sample block.");
});

picker.addEventListener("change", () => {
  clearDownload();
  setBusy(false);
  setStatus(picker.files.length ? `Selected ${picker.files[0].name}.` : "Choose an STL or try the sample block.");
});

convertButton.addEventListener("click", () => run(() => picker.files[0]));
cancelButton.addEventListener("click", cancelCurrent);
sampleButton.addEventListener("click", () => {
  picker.value = "";
  run(async () => {
    const response = await fetch("./samples/block.stl");
    if (!response.ok) throw new Error("The sample STL could not be loaded.");
    return new File([await response.blob()], "block.stl");
  });
});

window.meshMixRustConfig = window.meshMixRustConfig || {};
window.meshMixTest = {
  cancel: cancelCurrent,
  runRust: (bytes, options = {}) => convertRust(bytes, 0),
};

// Start the preview early so the page can say whether WebGPU is available.
ensureGpuPreview();
