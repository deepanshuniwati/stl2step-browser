const picker = document.querySelector("#stl");
const convertButton = document.querySelector("#convert");
const sampleButton = document.querySelector("#sample");
const status = document.querySelector("#status");
const download = document.querySelector("#download");
const maxBinaryStlBytes = 84 + 50 * 1_000_000;
const format = new Intl.NumberFormat(undefined, {maximumFractionDigits: 6});

let worker;
let outputURL;
let outputName;

function setBusy(busy) {
  picker.disabled = busy;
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
  outputURL = URL.createObjectURL(new Blob([data.step], {type: "model/step"}));
  download.href = outputURL;
  download.download = outputName;
  download.hidden = false;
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
    const bytes = await file.arrayBuffer();
    outputName = file.name.replace(/\.stl$/i, "") + ".step";
    worker ??= startWorker();
    worker.postMessage({type: "convert", bytes}, [bytes]);
  } catch (error) {
    setStatus(error.message, true);
    setBusy(false);
  }
}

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
