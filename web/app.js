const picker = document.querySelector("#stl");
const convertButton = document.querySelector("#convert");
const sampleButton = document.querySelector("#sample");
const status = document.querySelector("#status");
const download = document.querySelector("#download");
const engineOptions = document.querySelector("#engine-options");
const engineMode = document.querySelector("#engine-mode");
const details = document.querySelector("#details");
const maxBinaryStlBytes = 84 + 50 * 1_000_000;
const format = new Intl.NumberFormat(undefined, {maximumFractionDigits: 6});

let worker;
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

function handleWorkerMessage({data}) {
  if (data.type === "status") {
    setStatus(data.message);
    return;
  }
  setBusy(false);
  if (data.type === "error") {
    setStatus(data.message, true);
    if (data.resetWorker) {
      worker.terminate();
      worker = undefined;
    }
    return;
  }
  const {spans, volume} = data.metrics;
  const dimensions = spans.map((value) => format.format(value)).join(" × ");
  setStatus(`Verified one solid with six planar faces. ${dimensions} mm overall · ${format.format(volume)} mm³.`);
  offerDownload([data.step]);
}

function offerDownload(chunks) {
  outputURL = URL.createObjectURL(new Blob(chunks, {type: "model/step"}));
  download.href = outputURL;
  download.download = outputName;
  download.hidden = false;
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
  offerDownload(chunks);
}

function startWorker() {
  const engine = new Worker("./worker.js", {type: "module"});
  engine.onmessage = handleWorkerMessage;
  engine.onerror = () => {
    engine.terminate();
    worker = undefined;
    setStatus("The CAD engine stopped. Try the conversion again.", true);
    setBusy(false);
  };
  return engine;
}

async function run(getFile) {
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
      setBusy(false);
      return;
    }
    const bytes = await file.arrayBuffer();
    worker ??= startWorker();
    worker.postMessage({type: "convert", bytes}, [bytes]);
  } catch (error) {
    setStatus(error.message, true);
    setBusy(false);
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
sampleButton.addEventListener("click", () => {
  picker.value = "";
  run(async () => {
    const response = await fetch("./samples/block.stl");
    if (!response.ok) throw new Error("The sample STL could not be loaded.");
    return new File([await response.blob()], "block.stl");
  });
});
