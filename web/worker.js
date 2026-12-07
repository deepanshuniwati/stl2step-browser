const indexURL = new URL("./runtime/", import.meta.url).href;
const ocpWheel = "cadquery_ocp_novtk_ocp_wasm-8.0.1.1.post202609241841-cp314-cp314-pyemscripten_2026_0_wasm32.whl";

// Load the actual engine sources. Keep desktop orchestration out of the worker.
const engineFiles = [
  "mmm/__init__.py", "mmm/brep.py", "mmm/faceted.py", "mmm/faults.py",
  "mmm/meshguard.py", "mmm/meshio.py", "mmm/planar.py", "mmm/remesh_guard.py",
  "mmm/report.py", "mmm/stepio.py", "mmm/topology.py", "mms2c/__init__.py",
];

let runtime;
let converter;

async function readAsset(url) {
  const response = await fetch(url);
  if (!response.ok) throw new Error(`Unable to load ${url} (HTTP ${response.status}).`);
  return response;
}

async function startRuntime() {
  const {loadPyodide} = await import("./runtime/pyodide.mjs");
  const python = await loadPyodide({indexURL});
  await python.loadPackage(indexURL + ocpWheel);
  return python;
}

async function loadConverter(python) {
  const root = "/engine";
  python.FS.mkdirTree(root + "/mmm");
  python.FS.mkdirTree(root + "/mms2c");
  await Promise.all([
    python.loadPackage(["numpy", "scipy"]),
    ...engineFiles.map(async (name) => {
      const response = await readAsset("../engine/" + name);
      python.FS.writeFile(root + "/" + name, new Uint8Array(await response.arrayBuffer()));
    }),
    (async () => {
      const source = await (await readAsset("./convert.py")).text();
      python.FS.writeFile(root + "/web_convert.py", source);
    })(),
  ]);
  return python.runPython(`
import sys
sys.path.insert(0, "/engine")
from web_convert import convert_result
convert_result
`);
}

function convert(python, bytes) {
  const directory = "/tmp/mesh-conversion";
  python.FS.mkdir(directory);
  const source = directory + "/input.stl";
  const target = directory + "/output.step";
  try {
    python.FS.writeFile(source, new Uint8Array(bytes));
    const result = JSON.parse(converter(source, target));
    if (result.error) {
      postMessage({type: "error", message: result.error});
      return;
    }
    const step = python.FS.readFile(target);
    postMessage({type: "result", step, metrics: result.metrics}, [step.buffer]);
  } finally {
    for (const name of python.FS.readdir(directory)) {
      if (name !== "." && name !== "..") python.FS.unlink(directory + "/" + name);
    }
    python.FS.rmdir(directory);
  }
}

self.onmessage = async ({data}) => {
  let stage = "load";
  try {
    if (!runtime || (data.type === "convert" && !converter)) {
      postMessage({type: "status", message: "Loading the browser CAD engine…"});
    }
    runtime ??= startRuntime();
    const python = await runtime;
    if (data.type === "smoke") {
      if (data.script) await python.loadPackage(["numpy", "scipy"]);
      const source = await (await readAsset("./" + (data.script || "smoke.py"))).text();
      const message = python.runPython(source);
      postMessage({type: "status", message});
      return;
    }
    converter ??= await loadConverter(python);
    stage = "convert";
    postMessage({type: "status", message: "Building planar faces and checking the STEP file…"});
    // Let the worker deliver the status before yielding to synchronous Wasm.
    await new Promise((resolve) => setTimeout(resolve, 0));
    convert(python, data.bytes);
  } catch (error) {
    console.error(error);
    const message = data.type === "smoke" ? error.message
      : stage === "load" ? "The CAD engine could not start. Check the local runtime setup and try again."
      : "Conversion stopped while building or reading the STEP file.";
    postMessage({type: "error", message, resetWorker: true});
  }
};
