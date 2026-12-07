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
const maxCurvedFallbackBytes = 84 + 100_000 * 50;
const format = new Intl.NumberFormat(undefined, {maximumFractionDigits: 6});

let planarWorker;
let planarPending;
let curvedJob;
let runToken = 0;
let outputURL;
let outputName;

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

function startWorker() {
  const engine = new Worker("./worker.js", {type: "module"});
  engine.onerror = () => {
    engine.terminate();
    if (planarWorker === engine) planarWorker = undefined;
    if (planarPending) {
      planarPending.reject(new Error("The CAD engine stopped. Try the conversion again."));
      planarPending = undefined;
      setStatus("The CAD engine stopped. Try the conversion again.", true);
      setBusy(false);
    }
  };
  return engine;
}

// The existing six-plane path stays the fast first choice.  It owns the
// planar worker; a shape it refuses falls through to the guarded curved path.
function convertPlanar(bytes) {
  const worker = planarWorker ??= startWorker();
  return new Promise((resolve, reject) => {
    const token = runToken;
    planarPending = {reject};
    const clear = () => {
      if (planarPending && planarPending.reject === reject) planarPending = undefined;
    };
    worker.onmessage = ({data}) => {
      if (data.type === "status") {
        if (token === runToken) setStatus(data.message);
        return;
      }
      clear();
      if (data.type === "error") {
        const error = new Error(data.message);
        error.unsupported = /six planar faces|simple solids with six planar faces/i.test(data.message);
        if (data.resetWorker) {
          worker.terminate();
          if (planarWorker === worker) planarWorker = undefined;
        }
        reject(error);
        return;
      }
      resolve(data);
    };
    worker.postMessage({type: "convert", bytes}, [bytes]);
  });
}

function showPlanarResult(data) {
  const {spans, volume} = data.metrics;
  const dimensions = spans.map((value) => format.format(value)).join(" × ");
  setStatus(`Verified one solid with six planar faces. ${dimensions} mm overall · ${format.format(volume)} mm³.`);
  offerDownload([data.step]);
  window.meshMixLastResult = {mode: "planar", ...data};
}

function curveSummary(result) {
  const m = result.metrics;
  const v = result.verdict;
  const dimensions = m.spans.map((value) => format.format(value)).join(" × ");
  const faceted = m.mode === "faceted";
  const planeLabel = m.planes === 1 ? "plane" : "planes";
  const cylinderLabel = m.cylinders === 1 ? "cylinder" : "cylinders";
  const faceParts = faceted
    ? `${format.format(m.faces)} faceted planar faces`
    : `${m.faces} CAD faces (${m.planes} ${planeLabel}, ${m.cylinders} ${cylinderLabel})`;
  const coarse = v.coarse_faces?.length ?? 0;
  const unmeshed = v.unmeshed_faces?.length ?? 0;
  let guard;
  if (unmeshed) {
    guard = `Guarded meshing left ${unmeshed} face(s) unmeshed${coarse ? ` and ${coarse} coarser` : ""}.`;
  } else if (coarse) {
    guard = `Guarded meshing measured ${coarse} face(s) coarser than requested.`;
  } else {
    guard = `Guarded meshing returned all ${m.faces} faces as requested.`;
  }
  let check;
  if (v.ok) {
    const within = (v.within_3x * 100).toFixed(1);
    check = `Surface check: ${within}% within ${format.format(3 * v.effective_tolerance)} mm.`;
  } else {
    check = `Surface check did not pass (${(v.within_3x * 100).toFixed(1)}% within ` +
      `${format.format(3 * v.effective_tolerance)} mm).`;
  }
  const crossings = m.wire_crossing_count ?? 0;
  if (crossings) {
    check += ` Wire check: ${crossings} crossing wire(s), edges named in the result.`;
  }
  const fallback = faceted
    ? " Faceted fallback: the STEP follows the STL triangles; analytic cones, spheres, tori or freeform surfaces were not reconstructed for this shape."
    : "";
  return {text: `Verified one solid with ${faceParts}. ${dimensions} mm overall · ` +
    `${format.format(m.volume)} mm³. ${guard} ${check}${fallback}${v.note ? " " + v.note : ""}`,
    ok: v.ok && !crossings};
}

function showCurvedResult(result) {
  const {text, ok} = curveSummary(result);
  setStatus(text, !ok);
  offerDownload([result.step]);
  window.meshMixLastResult = {mode: "curved", ...result};
}

async function convertCurved(bytes, options = {}) {
  const {GuardedCurvedJob} = await import("./guard.js");
  const job = new GuardedCurvedJob(new Uint8Array(bytes), {...(window.meshMixGuardConfig || {}), ...options});
  curvedJob = job;
  try {
    return await job.run();
  } finally {
    if (curvedJob === job) curvedJob = undefined;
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
  if (!curvedJob && !planarPending) return;
  runToken += 1;
  if (curvedJob) {
    curvedJob.cancel();
    curvedJob = undefined;
  }
  if (planarPending) {
    const pending = planarPending;
    planarPending = undefined;
    pending.reject(new Error("Cancelled."));
  }
  if (planarWorker) {
    planarWorker.terminate();
    planarWorker = undefined;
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
    if (file.size > maxBinaryStlBytes) throw new Error("Choose an STL with at most 1 million triangles (50 MB as binary STL).");
    outputName = file.name.replace(/\.stl$/i, "") + ".step";
    if (await desktopAvailable && engineMode.value === "desktop") {
      await convertDesktop(file);
      return;
    }
    const bytes = await file.arrayBuffer();
    if (token !== runToken) return;
    // Keep a replayable copy only when a curved fallback is possible; the
    // planar worker takes ownership of the original buffer.
    const fallback = file.size <= maxCurvedFallbackBytes ? bytes.slice(0) : null;
    try {
      const planar = await convertPlanar(bytes);
      if (token !== runToken) return;
      showPlanarResult(planar);
    } catch (error) {
      if (token !== runToken) return;
      if (!error.unsupported) throw error;
      if (!fallback) {
        throw new Error("This shape has curved faces. Browser curved reconstruction accepts up to " +
          "100,000 triangles; export a smaller STL.");
      }
      // Keep the loaded planar worker: the next file's fast six-plane check
      // costs about a third of a second instead of another runtime load.
      // Only one meshing job runs at a time; this worker is idle here.
      setStatus("This shape has curved faces. Measuring planes and cylinders, then guarding the mesh…");
      const curved = await convertCurved(fallback);
      if (token !== runToken) return;
      showCurvedResult(curved);
    }
  } catch (error) {
    if (token !== runToken || error.name === "GuardCancelled") return;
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

// Test-only hooks: they expose the supervisor and a place to inject short
// deadlines or controlled failures.  They do not change a normal conversion.
window.meshMixGuardConfig = window.meshMixGuardConfig || {};
window.meshMixTest = {
  cancel: cancelCurrent,
  runCurved: (bytes, options = {}) => convertCurved(bytes, options),
  disposeIdle: async () => (await import("./guard.js")).disposeIdleWorker(),
};
