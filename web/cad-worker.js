// Disposable worker for guarded curved CAD jobs.  The page supervisor owns
// deadlines and termination; this worker only runs synchronous Wasm and
// answers one attempt at a time.  A killed worker takes its Wasm heap with it.

const indexURL = new URL("./runtime/", import.meta.url).href;
const ocpWheel = "cadquery_ocp_novtk_ocp_wasm-8.0.1.1.post202609241841-cp314-cp314-pyemscripten_2026_0_wasm32.whl";
const engineFiles = [
  "mmm/__init__.py", "mmm/brep.py", "mmm/faceted.py", "mmm/faults.py",
  "mmm/fitting.py", "mmm/meshguard.py", "mmm/meshio.py", "mmm/planar.py",
  "mmm/remesh_guard.py", "mmm/report.py", "mmm/stepio.py", "mmm/topology.py",
  "mms2c/__init__.py",
];

let runtime;

async function readAsset(url) {
  const response = await fetch(url);
  if (!response.ok) throw new Error(`Unable to load ${url} (HTTP ${response.status}).`);
  return response;
}

async function startRuntime() {
  const {loadPyodide} = await import("./runtime/pyodide.mjs");
  const python = await loadPyodide({indexURL});
  await python.loadPackage(indexURL + ocpWheel);
  await python.loadPackage(["numpy", "scipy"]);
  const root = "/engine";
  python.FS.mkdirTree(root + "/mmm");
  python.FS.mkdirTree(root + "/mms2c");
  await Promise.all([
    ...engineFiles.map(async (name) => {
      const response = await readAsset("../engine/" + name);
      python.FS.writeFile(root + "/" + name, new Uint8Array(await response.arrayBuffer()));
    }),
    (async () => {
      python.FS.writeFile(root + "/web_convert.py", await (await readAsset("./convert.py")).text());
      python.FS.writeFile(root + "/web_curved.py", await (await readAsset("./curved.py")).text());
    })(),
  ]);
  python.runPython('import sys; sys.path.insert(0, "/engine")');
  return python;
}

function wasmBytes(python) {
  try {
    return python._module.HEAPU8.buffer.byteLength;
  } catch (error) {
    return null;
  }
}

function cleanup(python) {
  for (const name of ["/tmp/in.stl", "/tmp/in.bin", "/tmp/out.step", "/tmp/out.bin", "/tmp/mesh.bin"]) {
    try {
      python.FS.unlink(name);
    } catch (error) {
      // already gone
    }
  }
  try {
    python.runPython("import gc; gc.collect()");
  } catch (error) {
    // the next attempt replaces the worker anyway
  }
}

function build(python, data) {
  python.FS.writeFile("/tmp/in.stl", new Uint8Array(data.stl));
  python.globals.set("_opts_json", JSON.stringify(data.options || {}));
  const info = JSON.parse(python.runPython(`
import json
import web_curved
from mmm import meshio
try:
    _r = web_curved.build("/tmp/in.stl", "/tmp/out.step", "/tmp/out.bin", json.loads(_opts_json))
except (web_curved.CurvedError, meshio.MeshError) as _e:
    _out = {"rejected": True, "error": str(_e)}
else:
    _out = {"metrics": _r["metrics"], "reconstruction": _r["reconstruction"], "timing": _r["timing"]}
json.dumps(_out)
`));
  if (info.rejected) return {rejected: true, error: info.error};
  const step = python.FS.readFile("/tmp/out.step");
  const brep = python.FS.readFile("/tmp/out.bin");
  return {step, brep, ...info, wasmBytes: wasmBytes(python)};
}

function containerHeader(bytes) {
  const size = new DataView(bytes.buffer, bytes.byteOffset, 4).getUint32(0, true);
  return JSON.parse(new TextDecoder().decode(bytes.subarray(4, 4 + size)));
}

function mesh(python, data) {
  python.FS.writeFile("/tmp/in.bin", new Uint8Array(data.brep));
  python.globals.set("_indices_json", JSON.stringify(data.indices));
  python.globals.set("_statuses_json", JSON.stringify(data.statuses || {}));
  const job = JSON.stringify({
    deflection: Number(data.deflection),
    angle: Number(data.angle ?? 0.3),
    control: data.control !== false,
    skip: data.skip === true,
  });
  python.globals.set("_mesh_json", job);
  python.runPython(`
import json
import web_curved
from OCP.BinTools import BinTools
from OCP.TopoDS import TopoDS_Shape
_job = json.loads(_mesh_json)
_shape = TopoDS_Shape()
BinTools.Read_s(_shape, "/tmp/in.bin")
_indices = json.loads(_indices_json)
_statuses = json.loads(_statuses_json)
if _job["skip"]:
    _blob = web_curved.mesh_skipped(_shape, _indices, _statuses)
else:
    _blob = web_curved.mesh_container(_shape, _indices, _job["deflection"], _job["angle"],
                                      _job["control"], _statuses)
open("/tmp/mesh.bin", "wb").write(_blob)
del _shape
`);
  const container = python.FS.readFile("/tmp/mesh.bin");
  return {container, faces: containerHeader(container).faces, wasmBytes: wasmBytes(python)};
}

function judge(python, data) {
  python.FS.writeFile("/tmp/in.stl", new Uint8Array(data.stl));
  python.FS.writeFile("/tmp/mesh.bin", new Uint8Array(data.mesh));
  python.globals.set("_opts_json", JSON.stringify(data.options || {}));
  return JSON.parse(python.runPython(`
import json
import web_curved
with open("/tmp/mesh.bin", "rb") as _f:
    _mesh = _f.read()
json.dumps(web_curved.judge("/tmp/in.stl", _mesh, json.loads(_opts_json)))
`));
}

self.onmessage = async ({data}) => {
  const {attemptId, jobId, type} = data;
  const reply = (message, transfer) => self.postMessage({...message, attemptId, jobId}, transfer || []);
  try {
    if (type === "stuck") {
      runtime ??= startRuntime();
      await runtime;
      reply({type: "ready"});
      // A synchronous loop in this disposable worker: only termination stops it.
      while (true) {
        // eslint-disable-next-line no-empty
      }
    }
    if (type === "fail") {
      runtime ??= startRuntime();
      await runtime;
      reply({type: "ready"});
      throw new Error("Injected worker failure");
    }
    runtime ??= startRuntime();
    const python = await runtime;
    if (type === "build" && data.delayMs) {
      await new Promise((resolve) => setTimeout(resolve, data.delayMs));
    }
    reply({type: "ready"});
    cleanup(python);
    let result;
    if (type === "build") {
      result = build(python, data);
      if (result.rejected) {
        reply({type: "rejected", message: result.error});
        cleanup(python);
        return;
      }
    } else if (type === "mesh") {
      result = mesh(python, data);
    } else if (type === "judge") {
      result = judge(python, data);
    } else {
      throw new Error(`Unknown job ${type}`);
    }
    if (result.step && result.brep) {
      reply({type: "result", step: result.step, brep: result.brep, metrics: result.metrics,
             reconstruction: result.reconstruction, timing: result.timing,
             memory: {wasmBytes: result.wasmBytes}},
            [result.step.buffer, result.brep.buffer]);
    } else if (result.container) {
      reply({type: "result", container: result.container, faces: result.faces,
             memory: {wasmBytes: result.wasmBytes}}, [result.container.buffer]);
    } else {
      reply({type: "result", verdict: result, memory: {wasmBytes: wasmBytes(python)}});
    }
    cleanup(python);
  } catch (error) {
    console.error(error);
    reply({type: "error", message: error.message || String(error), stack: error.stack || ""});
  }
};
