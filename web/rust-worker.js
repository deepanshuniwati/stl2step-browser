// Rust/WASM engine worker. The Rust crate owns mesh recognition, B-rep
// construction and STEP I/O. The worker loads the optional reducer on demand.

import init, {convert_with_meshoptimizer, convert_with_units, stl_dimensions} from "./rust-engine/mesh_mix_engine.js?v=50";

let ready;
let meshoptimizer;

async function simplifyDense(indices, positions, budget) {
  meshoptimizer ??= import("./vendor/meshoptimizer/meshopt_simplifier.js?v=1.3.0")
    .then(async ({MeshoptSimplifier}) => {
      await MeshoptSimplifier.ready;
      if (!MeshoptSimplifier.supported) throw new Error("meshoptimizer Wasm is unavailable.");
      return MeshoptSimplifier;
    });
  const simplifier = await meshoptimizer;
  // `budget` is the Rust-calibrated target error. Rust enforces the
  // estimated-error bound, topology and the output ceiling.
  return simplifier.simplify(indices, positions, 3, 0, budget, ["ErrorAbsolute", "RegularizeLight"]);
}

self.onmessage = async ({data}) => {
  try {
    ready ??= init({module_or_path: new URL("./rust-engine/mesh_mix_engine_bg.wasm?v=50", import.meta.url)});
    const wasm = await ready;
    const bytes = new Uint8Array(data.bytes);
    if (data.inspect) {
      const spans = stl_dimensions(bytes);
      self.postMessage({type: "result", attemptId: data.attemptId, spans});
      return;
    }
    const hint = data.hint
      ? (typeof data.hint === "string" ? data.hint : JSON.stringify(data.hint))
      : "";
    const progress = (stage) => {
      self.postMessage({type: "progress", attemptId: data.attemptId, stage});
    };
    const scale = data.scale ?? 1;
    const result = data.meshoptimizer
      ? await convert_with_meshoptimizer(bytes, progress, hint, scale, simplifyDense)
      : convert_with_units(bytes, progress, hint, scale);
    const step = result.step;
    const report = result.report;
    const preview = result.take_preview();
    result.free();
    const wasmMemoryBytes = wasm.memory.buffer.byteLength;
    self.postMessage(
      {type: "result", attemptId: data.attemptId, step, report, preview, wasmMemoryBytes},
      [step.buffer, preview.buffer],
    );
  } catch (error) {
    console.error(error);
    self.postMessage({type: "error", attemptId: data.attemptId, message: String(error.message || error)});
  }
};
