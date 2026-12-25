// Rust/WASM engine worker. The Rust crate owns mesh recognition, B-rep
// construction and STEP I/O, including the optional in-engine dense
// reducer (pure-Rust meshoptimizer); the worker only loads the engine.

import init, {convert_with_meshoptimizer, convert_with_units, stl_dimensions} from "./rust-engine/mesh_mix_engine.js?v=54";

let ready;

self.onmessage = async ({data}) => {
  try {
    ready ??= init({module_or_path: new URL("./rust-engine/mesh_mix_engine_bg.wasm?v=54", import.meta.url)});
    const wasm = await ready;
    // The page transfers the ArrayBuffer, so this view already owns the
    // bytes; wrapping a typed array in another Uint8Array would copy the
    // whole file a second time.
    const bytes = data.bytes instanceof Uint8Array ? data.bytes : new Uint8Array(data.bytes);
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
    const result = data.meshoptimizer !== false
      ? convert_with_meshoptimizer(bytes, progress, hint, scale)
      : convert_with_units(bytes, progress, hint, scale);
    const step = result.take_step();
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
