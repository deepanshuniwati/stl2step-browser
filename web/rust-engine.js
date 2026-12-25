// Page-side supervisor for the Rust/WASM engine.
//
// Geometry runs in the worker. The page owns the deadline and termination
// so it can stop a stalled conversion or a reducer download.  A healthy
// worker is kept for the next conversion; a failed or cancelled one is
// discarded.

export class RustEngineError extends Error {
  constructor(message) {
    super(message);
    this.name = "RustEngineError";
  }
}

export class RustEngineCancelled extends Error {
  constructor() {
    super("The conversion was cancelled.");
    this.name = "RustEngineCancelled";
  }
}

let idle = null;

// Wasm linear memory never shrinks. After a large conversion the idle worker
// would keep hundreds of megabytes reserved for the rest of the session, so
// a worker that grew past this capacity is discarded and the next conversion
// starts with a fresh instance (the module is already cached by the browser).
const MAX_IDLE_WASM_BYTES = 256 * 1024 * 1024;

export class RustEngine {
  constructor(options = {}) {
    this.timeoutMs = options.timeoutMs || 120_000;
    this.meshoptimizer = options.meshoptimizer !== false;
    this.worker = null;
    this.pending = null;
    this.attempt = 0;
    this.lastStage = "";
    this.onProgress = null;
  }

  ensure() {
    if (!this.worker) {
      this.worker = new Worker(new URL("./rust-worker.js?v=54", import.meta.url), {type: "module"});
    }
    return this.worker;
  }

  inspect(bytes) {
    return this.request(bytes, this.timeoutMs, null, {inspect: true});
  }

  convert(bytes, timeoutMs = this.timeoutMs, onProgress = null, hint = null, scale = 1, meshoptimizer = this.meshoptimizer) {
    return this.request(bytes, timeoutMs, onProgress, {hint, scale, meshoptimizer});
  }

  request(bytes, timeoutMs, onProgress, options) {
    const worker = this.ensure();
    const attempt = ++this.attempt;
    this.lastStage = "";
    this.onProgress = onProgress;
    return new Promise((resolve, reject) => {
      let timer = null;
      let settled = false;
      const finish = (fn, value) => {
        if (settled) return;
        settled = true;
        if (timer) clearTimeout(timer);
        this.pending = null;
        this.onProgress = null;
        fn(value);
      };
      const arm = (ms) => {
        if (timer) clearTimeout(timer);
        timer = setTimeout(() => {
          const stage = this.lastStage ? ` (last stage: ${this.lastStage})` : "";
          this.terminate();
          finish(reject, new RustEngineError(`The Rust engine did not finish within ${ms} ms${stage}.`));
        }, ms);
      };
      this.pending = {
        reject: (reason) => {
          this.terminate();
          finish(reject, reason);
        },
      };
      arm(timeoutMs);
      worker.onmessage = ({data}) => {
        if (data.attemptId !== undefined && data.attemptId !== attempt) return;
        if (data.type === "progress") {
          this.lastStage = data.stage || "";
          if (this.onProgress) this.onProgress(this.lastStage);
          return;
        }
        worker.onmessage = null;
        worker.onerror = null;
        if (data.type === "error") {
          this.terminate();
          finish(reject, new RustEngineError(data.message || "The Rust engine failed."));
          return;
        }
        if (data.type === "result") {
          finish(resolve, data);
          return;
        }
      };
      worker.onerror = (event) => {
        this.terminate();
        finish(reject, new RustEngineError(event.message || "The Rust engine stopped."));
      };
      worker.postMessage({bytes, attemptId: attempt, ...options}, [bytes.buffer]);
    });
  }

  cancel() {
    if (this.pending) this.pending.reject(new RustEngineCancelled());
    this.terminate();
  }

  terminate() {
    if (this.worker) {
      this.worker.onmessage = null;
      this.worker.onerror = null;
      this.worker.terminate();
      this.worker = null;
    }
    this.pending = null;
  }
}

export function takeIdleEngine() {
  const engine = idle;
  idle = null;
  return engine && engine.worker ? engine : new RustEngine();
}

export function keepIdleEngine(engine, wasmMemoryBytes = 0) {
  if (!engine || !engine.worker) return;
  if (wasmMemoryBytes > MAX_IDLE_WASM_BYTES) {
    engine.terminate();
    return;
  }
  if (idle) engine.terminate();
  else idle = engine;
}

export function disposeIdleEngine() {
  if (idle) {
    idle.terminate();
    idle = null;
  }
}
