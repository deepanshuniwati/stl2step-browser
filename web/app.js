import {setupGpuPreview} from "./gpu-preview.js?v=43";

const picker = document.querySelector("#stl");
const units = document.querySelector("#input-units");
const inputDimensions = document.querySelector("#input-dimensions");
const convertButton = document.querySelector("#convert");
const sampleButton = document.querySelector("#sample");
const cancelButton = document.querySelector("#cancel");
const status = document.querySelector("#status");
const download = document.querySelector("#download");
const maxBinaryStlBytes = 84 + 60 * 1_000_000;
const format = new Intl.NumberFormat(undefined, {maximumFractionDigits: 6});

let rustEngine;
let runToken = 0;
let outputURL;
let outputName;
let gpuPreviewPromise;
let inspection;
let inputSpans;

function ensureGpuPreview() {
  gpuPreviewPromise ??= setupGpuPreview();
  return gpuPreviewPromise;
}

function setBusy(busy) {
  picker.disabled = busy;
  units.disabled = busy;
  sampleButton.disabled = busy;
  updateConvertButton();
  cancelButton.hidden = !busy;
}

function updateConvertButton() {
  convertButton.disabled = picker.disabled || Boolean(inspection) || !picker.files.length;
}

function clearDownload() {
  if (outputURL) URL.revokeObjectURL(outputURL);
  outputURL = undefined;
  download.removeAttribute("href");
  download.hidden = true;
  window.meshMixLastResult = undefined;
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
  const faceted = report.method === "faceted" || report.fallback === "faceted";
  if (faceted) return `${faces} faceted ${faces === 1 ? "face" : "faces"}`;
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
  if (judge.ok) {
    const within = (100 * (judge.within2 ?? 0)).toFixed(1);
    const limit = (2 * (judge.tolerance ?? 0)).toPrecision(2);
    const again = judge.rechecked ? " A second, finer check confirmed it." : "";
    return ` File checked: ${within}% of sampled points are within ${limit} mm of the mesh.${again}`;
  }
  return ` Warning: ${judge.summary || "the result does not follow the mesh closely enough."}`;
}

function showRustResult(data) {
  const report = JSON.parse(data.report);
  const faceted = report.method === "faceted" || report.fallback === "faceted";
  const decimationWarning = report.decimation_target_met === false ||
    (Number.isFinite(report.decimation_budget) && report.decimation_error > report.decimation_budget);
  const warning = report.closed !== true || report.step_solids !== 1 ||
    report.judge?.ok !== true || decimationWarning;
  const label = warning
    ? "STEP exported with warnings"
    : faceted ? "Faceted STEP" : "Reconstructed CAD solid";
  const simplifyNote = report.simplified && report.simplified_triangles
    ? ` The ${format.format(report.triangles ?? 0)}-triangle mesh was simplified to ` +
      `${format.format(report.simplified_triangles)} triangles before faceting` +
      (Number.isFinite(report.decimation_error)
        ? `; the measured decimation error is ${format.format(report.decimation_error)} mm.`
        : ".")
    : "";
  const detail = [
    report.closed !== true ? "The reconstructed shell may be open." : "",
    report.step_solids !== 1 ? "The STEP does not contain exactly one solid." : "",
    !report.judge ? "The mesh fidelity check is unavailable." : "",
    faceted ? "The STEP uses planar facets." : "",
    simplifyNote,
    Number.isFinite(report.decimation_budget)
      ? "Collapse error budget: " + format.format(report.decimation_budget) + " mm."
      : "",
    decimationWarning ? "The simplification did not meet its error budget." : "",
  ].filter(Boolean).join(" ");
  const hintNote = report.fast_path
    ? (report.fast_path === "sphere"
      ? " · exact sphere from GPU hint"
      : ` · exact ${report.fast_path} fast path`)
    : "";
  const resultLabel = document.createElement("strong");
  resultLabel.textContent = label;
  setStatus(` · ${faceSummary(report)}. ${dimensions(report.spans)} mm overall · ${format.format(report.volume)} mm³${hintNote}.` +
    (detail ? ` ${detail}` : "") + repairSummary(report) + judgeSummary(report), warning);
  status.prepend(resultLabel);
  offerDownload([data.step]);
  window.meshMixLastResult = {mode: "rust", report, wasmMemoryBytes: data.wasmMemoryBytes};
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

async function convertRust(bytes, token, hint = null, scale = 1) {
  if (token !== runToken) throw new Error("Cancelled.");
  const {takeIdleEngine, keepIdleEngine} = await import("./rust-engine.js?v=43");
  if (token !== runToken) throw new Error("Cancelled.");
  const engine = takeIdleEngine();
  rustEngine = engine;
  try {
    const timeout = rustTimeout(bytes);
    if (estimatedTriangles(bytes) > 50_000) {
      setStatus(`Converting a large STL (up to ${Math.round(timeout / 60_000)} min)…`);
    }
    const data = await engine.convert(
      new Uint8Array(bytes),
      timeout,
      (stage) => {
        if (token !== runToken) return;
        setStatus(`${stage.charAt(0).toUpperCase()}${stage.slice(1)}…`);
      },
      hint,
      scale,
    );
    keepIdleEngine(engine);
    return data;
  } catch (error) {
    engine.terminate();
    throw error;
  } finally {
    if (rustEngine === engine) rustEngine = undefined;
  }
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

function validateFile(file) {
  if (!/\.stl$/i.test(file.name)) throw new Error("Choose an STL file (.stl).");
  if (file.size > maxBinaryStlBytes) {
    throw new Error("Choose an STL of at most 60 MB (about 1.2 million binary triangles).");
  }
}

function showInputDimensions() {
  if (inputSpans) {
    const spans = inputSpans.map((span) => span * Number(units.value));
    inputDimensions.textContent = `Input dimensions: ${dimensions(spans)} mm (X × Y × Z)`;
  } else if (inspection) {
    inputDimensions.textContent = "Reading STL dimensions…";
  } else {
    inputDimensions.textContent = picker.files.length
      ? "Input dimensions unavailable for this STL."
      : "Select an STL to see its dimensions in millimeters.";
  }
}

function stopInspection() {
  inspection?.engine?.cancel();
  inspection = undefined;
}

async function inspectFile(file) {
  const request = {};
  inspection = request;
  showInputDimensions();
  updateConvertButton();
  try {
    validateFile(file);
    const bytes = await file.arrayBuffer();
    const {takeIdleEngine, keepIdleEngine} = await import("./rust-engine.js?v=43");
    if (inspection !== request) return;
    const engine = takeIdleEngine();
    request.engine = engine;
    const {spans} = await engine.inspect(new Uint8Array(bytes));
    if (inspection !== request) {
      engine.terminate();
      return;
    }
    inputSpans = Array.from(spans);
    keepIdleEngine(engine);
  } catch (error) {
    request.engine?.terminate();
  } finally {
    if (inspection === request) {
      inspection = undefined;
      showInputDimensions();
      updateConvertButton();
    }
  }
}

async function run(getFile, scale = Number(units.value)) {
  const token = ++runToken;
  clearDownload();
  setBusy(true);
  setStatus("Reading STL…");
  try {
    const file = await getFile();
    validateFile(file);
    outputName = file.name.replace(/\.stl$/i, "") + ".step";
    const bytes = await file.arrayBuffer();
    if (token !== runToken) return;
    const preview = await ensureGpuPreview();
    let hint = null;
    if (preview && token === runToken) {
      try {
        const analysis = await preview.load(bytes, file.name, scale);
        hint = analysis?.hint ? JSON.stringify(analysis.hint) : null;
      } catch (error) {
        console.warn("GPU preview failed; conversion continues.", error);
      }
    }
    if (token !== runToken) return;
    setStatus("Converting with the Rust/WASM engine…");
    const data = await convertRust(bytes, token, hint, scale);
    if (token !== runToken) return;
    showRustResult(data);
  } catch (error) {
    if (token !== runToken || error.name === "RustEngineCancelled") return;
    setStatus(error.message, true);
  } finally {
    if (token === runToken) setBusy(false);
  }
}

picker.addEventListener("change", () => {
  stopInspection();
  clearDownload();
  inputSpans = undefined;
  const file = picker.files[0];
  setStatus(file ? `Selected ${file.name}.` : "Choose an STL or try the sample block.");
  if (file) {
    inspectFile(file);
  } else {
    showInputDimensions();
    updateConvertButton();
  }
});

units.addEventListener("change", () => {
  showInputDimensions();
  document.querySelector("#gpu-stats").textContent = "";
  if (outputURL) {
    clearDownload();
    setStatus(picker.files.length
      ? "Units changed. Convert again to download a STEP at the new scale."
      : "Choose an STL or try the sample block.");
  }
});

convertButton.addEventListener("click", () => run(() => picker.files[0]));
cancelButton.addEventListener("click", cancelCurrent);
sampleButton.addEventListener("click", () => {
  stopInspection();
  picker.value = "";
  units.value = "1";
  inputSpans = [40, 30, 20];
  showInputDimensions();
  run(async () => {
    const response = await fetch("./samples/block.stl");
    if (!response.ok) throw new Error("The sample STL could not be loaded.");
    return new File([await response.blob()], "block.stl");
  }, 1);
});

window.meshMixRustConfig = window.meshMixRustConfig || {};
window.meshMixTest = {
  cancel: cancelCurrent,
  runRust: (bytes, options = {}) => convertRust(bytes, 0),
};

// Start the preview early so the page can say whether WebGPU is available.
ensureGpuPreview();
