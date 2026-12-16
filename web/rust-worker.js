// Rust/WASM engine worker. The Rust crate owns mesh recognition, B-rep
// construction and STEP I/O; this worker only moves bytes.

import init, {convert_with_units, stl_dimensions} from "./rust-engine/mesh_mix_engine.js?v=48";

let ready;
self.onmessage = async ({data}) => {
  try {
    ready ??= init({module_or_path: new URL("./rust-engine/mesh_mix_engine_bg.wasm?v=48", import.meta.url)});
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
    const result = convert_with_units(bytes, (stage) => {
      self.postMessage({type: "progress", attemptId: data.attemptId, stage});
    }, hint, data.scale ?? 1);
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
