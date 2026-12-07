// Rust/WASM engine worker. The Rust crate owns mesh recognition, B-rep
// construction and STEP I/O; this worker only moves bytes.

import init, {convert_with_progress_and_hint} from "./rust-engine/mesh_mix_engine.js?v=19";

let ready;
self.onmessage = async ({data}) => {
  try {
    ready ??= init({module_or_path: new URL("./rust-engine/mesh_mix_engine_bg.wasm?v=19", import.meta.url)});
    await ready;
    const hint = data.hint
      ? (typeof data.hint === "string" ? data.hint : JSON.stringify(data.hint))
      : "";
    const result = convert_with_progress_and_hint(new Uint8Array(data.bytes), (stage) => {
      self.postMessage({type: "progress", attemptId: data.attemptId, stage});
    }, hint);
    const step = result.step;
    const report = result.report;
    result.free();
    self.postMessage({type: "result", attemptId: data.attemptId, step, report}, [step.buffer]);
  } catch (error) {
    console.error(error);
    self.postMessage({type: "error", attemptId: data.attemptId, message: String(error.message || error)});
  }
};
