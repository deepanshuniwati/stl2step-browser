import {setupGpuPreview} from "./gpu-preview.js?v=54";
import {createMeshViewer, sampleTriangles} from "./mesh-preview.js?v=54";

const picker = document.querySelector("#stl");
const units = document.querySelector("#input-units");
const inputDimensions = document.querySelector("#input-dimensions");
const convertButton = document.querySelector("#convert");
const sampleButton = document.querySelector("#sample");
const cancelButton = document.querySelector("#cancel");
const status = document.querySelector("#status");
const download = document.querySelector("#download");
const dropzone = document.querySelector("#dropzone");
const selectedFile = document.querySelector("#selected-file");
const dropTitle = document.querySelector("#drop-title");
const browseLabel = document.querySelector("#browse-label");
const flangeSample = document.querySelector("#flange-sample");
const feedback = document.querySelector("#feedback");
const progress = document.querySelector("#conversion-progress");
const previewStageStatus = document.querySelector("#preview-stage-status");
const elapsed = document.querySelector("#elapsed");
const previewPanel = document.querySelector("#preview-panel");
const previewCaption = document.querySelector("#preview-caption");
const previewMode = document.querySelector("#preview-mode");
const previewInput = document.querySelector("#preview-input");
const previewResult = document.querySelector("#preview-result");
const shadedToggle = document.querySelector("#preview-shaded");
const gpuStats = document.querySelector("#gpu-stats");
const meshViewer = createMeshViewer(document.querySelector("#mesh-preview"));
const maxBinaryStlBytes = 84 + 60 * 1_000_000;
const format = new Intl.NumberFormat(undefined, {maximumFractionDigits: 6});

let rustEngine;
let runToken = 0;
let outputURL;
let outputName;
let gpuPreviewPromise;
let inspection;
let inputSpans;
let viewVersion = 0;
let inputMesh;
let inputCaption;
let resultMesh;
let showingResult = false;
let gpuMeshAvailable = false;
let preferShaded = false;
let startedAt;
let elapsedTimer;

function showFileName(name = "") {
  selectedFile.hidden = !name;
  selectedFile.textContent = name;
  dropTitle.hidden = Boolean(name);
  browseLabel.textContent = name ? "choose another file" : "choose a file";
}

function resetPreview(caption) {
  viewVersion += 1;
  inputMesh = undefined;
  inputCaption = caption;
  setGpuMeshAvailable(false);
  displayPreview(false, true);
  gpuStats.textContent = "";
}

function showMesh(bytes, caption) {
  inputMesh = sampleTriangles(bytes);
  inputCaption = caption;
  displayPreview(false, true);
}

function displayPreview(result, resetView = false) {
  showingResult = result;
  const visible = meshViewer.show(result ? resultMesh : inputMesh, resetView);
  previewInput.setAttribute("aria-pressed", String(!result));
  previewResult.setAttribute("aria-pressed", String(result));
  previewCaption.textContent = result ? "STEP result · Tessellated preview" : inputCaption;
  if (!result && !visible && !gpuMeshAvailable && inputMesh === null) {
    previewCaption.textContent = "Interactive preview unavailable for this mesh";
  }
  updateShadedPreview();
}

function showShadedPreview(shaded) {
  previewPanel.classList.toggle("has-gpu-mesh", shaded);
  shadedToggle.setAttribute("aria-pressed", String(shaded));
}

function setGpuMeshAvailable(available) {
  gpuMeshAvailable = available;
  if (!showingResult && available) previewCaption.textContent = inputCaption;
  updateShadedPreview();
}

function updateShadedPreview() {
  shadedToggle.hidden = showingResult || !gpuMeshAvailable || !inputMesh;
  showShadedPreview(!showingResult && gpuMeshAvailable && (!inputMesh || preferShaded));
}

async function showSamplePreview() {
  const version = viewVersion;
  try {
    const response = await fetch("./samples/flanged-bushing.stl");
    if (!response.ok) throw new Error("Sample preview is unavailable.");
    const bytes = await response.arrayBuffer();
    if (version === viewVersion) showMesh(bytes, "Sample · Flanged bushing");
  } catch {
    if (version === viewVersion) previewCaption.textContent = "Choose an STL to preview";
  }
}

function ensureGpuPreview() {
  gpuPreviewPromise ??= setupGpuPreview();
  return gpuPreviewPromise;
}

function updateElapsed() {
  const seconds = Math.floor((performance.now() - startedAt) / 1000);
  elapsed.textContent = `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")} elapsed`;
}

function setBusy(busy) {
  picker.disabled = busy;
  units.disabled = busy;
  sampleButton.disabled = busy;
  flangeSample.disabled = busy;
  dropzone.classList.toggle("is-disabled", busy);
  updateConvertButton();
  cancelButton.hidden = !busy;
  progress.hidden = !busy;
  if (busy) {
    startedAt = performance.now();
    updateElapsed();
    elapsedTimer = setInterval(updateElapsed, 250);
    feedback.dataset.state = "working";
  } else {
    clearInterval(elapsedTimer);
    if (feedback.dataset.state === "working") feedback.dataset.state = "idle";
  }
}

function updateConvertButton() {
  convertButton.disabled = picker.disabled || Boolean(inspection) || !picker.files.length;
}

function clearDownload() {
  if (outputURL) URL.revokeObjectURL(outputURL);
  outputURL = undefined;
  download.removeAttribute("href");
  download.hidden = true;
  resultMesh = undefined;
  previewMode.hidden = true;
  if (showingResult) displayPreview(false);
  window.meshMixLastResult = undefined;
}

function setStatus(message, failed = false) {
  status.textContent = message;
  if (picker.disabled && !failed) previewStageStatus.textContent = message;
  status.classList.toggle("error", failed);
  feedback.dataset.state = failed ? "error" : picker.disabled ? "working" : message ? "idle" : "empty";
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
  const hasResultPreview = data.preview?.length && data.preview.every(Number.isFinite);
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
        : Number.isFinite(report.meshoptimizer_estimated_error)
          ? `; meshoptimizer estimates the decimation error at ${format.format(report.meshoptimizer_estimated_error)} mm.`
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
    hasResultPreview ? "" : "STEP preview is unavailable for this result.",
  ].filter(Boolean).join(" ");
  let hintNote = "";
  if (report.fast_path === "sphere") {
    hintNote = " · exact sphere from GPU hint";
  } else if (report.fast_path === "spline_revolution") {
    hintNote = " · fitted spline revolution";
  } else if (report.fast_path) {
    hintNote = ` · exact ${report.fast_path} fast path`;
  }
  const resultLabel = document.createElement("strong");
  resultLabel.textContent = label;
  setStatus(` · ${faceSummary(report)}. ${dimensions(report.spans)} mm overall · ${format.format(report.volume)} mm³${hintNote}.` +
    (detail ? ` ${detail}` : "") + repairSummary(report) + judgeSummary(report), warning);
  status.prepend(resultLabel);
  feedback.dataset.state = warning ? "warning" : "ready";
  offerDownload([data.step]);
  if (hasResultPreview) {
    resultMesh = data.preview;
    previewMode.hidden = false;
  }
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
  const {takeIdleEngine, keepIdleEngine} = await import("./rust-engine.js?v=54");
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
      window.meshMixRustConfig?.meshoptimizer !== false,
    );
    keepIdleEngine(engine, data.wasmMemoryBytes);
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
  setStatus("Cancelled. You can retry the same STL or choose another file.");
  setBusy(false);
  if (picker.files.length) convertButton.focus();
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
      : "Dimensions appear after you choose a file.";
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
    if (inspection !== request) return;
    showMesh(bytes, "Input mesh");
    const {takeIdleEngine, keepIdleEngine} = await import("./rust-engine.js?v=54");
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
  } catch {
    request.engine?.terminate();
    if (inspection === request) previewCaption.textContent = "Choose a valid STL to preview";
  } finally {
    if (inspection === request) {
      inspection = undefined;
      showInputDimensions();
      updateConvertButton();
    }
  }
}

async function run(getFile, scale = Number(units.value), sampleName = "") {
  const token = ++runToken;
  clearDownload();
  setBusy(true);
  setStatus("Reading STL…");
  try {
    const file = await getFile();
    if (token !== runToken) return;
    validateFile(file);
    outputName = file.name.replace(/\.stl$/i, "") + ".step";
    const bytes = await file.arrayBuffer();
    if (token !== runToken) return;
    if (sampleName) {
      const selection = new DataTransfer();
      selection.items.add(file);
      picker.files = selection.files;
      showMesh(bytes, sampleName);
    }
    if (token !== runToken) return;
    setStatus("Preparing mesh preview…");
    const preview = await ensureGpuPreview();
    let hint = null;
    if (preview && token === runToken) {
      try {
        const selected = picker.files[0];
        const analysis = preview.load(bytes, file.name, scale,
          () => token === runToken && picker.files[0] === selected);
        if (token !== runToken) return;
        setGpuMeshAvailable(Boolean(analysis));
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
  showFileName(file?.name);
  resetPreview(file ? "Reading mesh…" : "Loading sample…");
  setStatus(file ? "Check the STL units, then convert." : "");
  if (file) {
    inspectFile(file);
  } else {
    showInputDimensions();
    updateConvertButton();
    showSamplePreview();
  }
});

function isFileDrag(event) {
  return Array.from(event.dataTransfer?.types ?? []).includes("Files");
}

dropzone.addEventListener("dragover", (event) => {
  if (!isFileDrag(event)) return;
  event.preventDefault();
  event.dataTransfer.dropEffect = picker.disabled ? "none" : "copy";
  dropzone.classList.toggle("is-dragging", !picker.disabled);
});

dropzone.addEventListener("dragleave", (event) => {
  if (!dropzone.contains(event.relatedTarget)) dropzone.classList.remove("is-dragging");
});

dropzone.addEventListener("drop", (event) => {
  if (!isFileDrag(event)) return;
  event.preventDefault();
  dropzone.classList.remove("is-dragging");
  if (picker.disabled) return;
  const files = event.dataTransfer.files;
  if (files.length !== 1) {
    setStatus("Drop one STL file at a time.", true);
    return;
  }
  picker.files = files;
  picker.dispatchEvent(new Event("change", {bubbles: true}));
});

units.addEventListener("change", () => {
  showInputDimensions();
  gpuStats.textContent = "";
  if (outputURL) {
    clearDownload();
    setStatus(picker.files.length
      ? "Units changed. Convert again to download a STEP at the new scale."
      : "");
  }
});

convertButton.addEventListener("click", () => run(() => picker.files[0]));
cancelButton.addEventListener("click", cancelCurrent);
function runSample(fileName, previewName, spans) {
  stopInspection();
  picker.value = "";
  units.value = "1";
  showFileName(fileName);
  resetPreview("Loading sample…");
  inputSpans = spans;
  showInputDimensions();
  run(async () => {
    const response = await fetch("./samples/" + fileName);
    if (!response.ok) throw new Error("The sample STL could not be loaded.");
    return new File([await response.blob()], fileName);
  }, 1, previewName);
}

sampleButton.addEventListener("click", () => runSample("block.stl", "Sample · Block", [40, 30, 20]));
// Bounds of the bundled STL in its original millimeter units.
flangeSample.addEventListener("click", () => runSample(
  "flanged-bushing.stl", "Sample · Flanged bushing", [33.992392, 33.996197, 12],
));
async function zoomPreview(inward) {
  if (!previewPanel.classList.contains("has-gpu-mesh")) {
    meshViewer.zoom(inward ? 1.15 : 1 / 1.15);
    return;
  }
  const preview = await ensureGpuPreview();
  try {
    preview?.zoom(inward);
  } catch (error) {
    console.warn("GPU zoom failed.", error);
  }
}

document.querySelector("#zoom-in").addEventListener("click", () => zoomPreview(true));
document.querySelector("#zoom-out").addEventListener("click", () => zoomPreview(false));
shadedToggle.addEventListener("click", () => {
  preferShaded = shadedToggle.getAttribute("aria-pressed") !== "true";
  updateShadedPreview();
});
previewInput.addEventListener("click", () => displayPreview(false));
previewResult.addEventListener("click", () => displayPreview(true));
document.querySelector("#preview-reset").addEventListener("click", meshViewer.reset);

window.meshMixRustConfig = window.meshMixRustConfig || {};
window.meshMixTest = {
  cancel: cancelCurrent,
  runRust: (bytes, options = {}) => convertRust(bytes, 0),
};

// Start the preview early so the page can say whether WebGPU is available.
ensureGpuPreview();
showSamplePreview();
