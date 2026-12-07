// Supervisor for guarded curved CAD meshing.
//
// The page keeps the replayable inputs (the STL bytes and the BREP snapshot)
// and the job's identity.  Every attempt runs in a disposable worker; a
// deadline lives here, in the page, so it can terminate a worker stuck in a
// synchronous Wasm call.  Late answers from a superseded attempt are ignored
// by attempt id and job id.

export const DEFAULTS = {
  deflection: 0.05,
  angle: 0.3,
  tolerance: 0,
  buildTimeoutMs: 180_000,
  meshTimeoutMs: 180_000,
  faceTimeoutMs: 20_000,
  judgeTimeoutMs: 120_000,
  coarseFactor: 4,
  coarseTries: 5,
  faceFallback: false,   // test injection: skip the whole-shape attempt
  forceCoarseFaces: [],  // test injection: faces that skip the requested setting
  forceUnmeshedFaces: [],// test injection: faces left out after every retry
  stuck: false,          // test injection: a worker that never answers
  fail: false,           // test injection: a worker that dies
  stuckMesh: false,      // test injection: the whole-shape mesh never answers
  failMesh: false,       // test injection: the whole-shape mesh worker dies
  delayMs: 0,            // test injection: a late answer (stale-result test)
};

export class GuardCancelled extends Error {
  constructor() { super("The conversion was cancelled."); this.name = "GuardCancelled"; }
}
export class GuardTimeout extends Error {
  constructor(stage, ms) { super(`The ${stage} step did not finish within ${ms} ms.`); this.name = "GuardTimeout"; this.stage = stage; }
}
export class GuardFailure extends Error {
  constructor(stage, message) { super(message); this.name = "GuardFailure"; this.stage = stage; }
}
export class GuardRejected extends Error {
  constructor(stage, message) { super(message); this.name = "GuardRejected"; this.stage = stage; }
}

let idleHandle = null;

class WorkerHandle {
  constructor() {
    this.worker = null;
    this.pendingReject = null;
  }

  ensure() {
    if (!this.worker) {
      this.worker = new Worker(new URL("./cad-worker.js", import.meta.url), {type: "module"});
    }
    return this.worker;
  }

  run(job, timeoutMs) {
    const worker = this.ensure();
    const attemptId = ++WorkerHandle.counter;
    return new Promise((resolve, reject) => {
      let timer = null;
      let settled = false;
      const finish = (fn, value) => {
        if (settled) return;
        settled = true;
        if (timer) clearTimeout(timer);
        if (this.pendingReject === reject) this.pendingReject = null;
        fn(value);
      };
      const arm = (ms) => {
        if (timer) clearTimeout(timer);
        timer = setTimeout(() => {
          finish(reject, new GuardTimeout(job.type, ms));
          this.terminate();
        }, ms);
      };
      this.pendingReject = (reason) => {
        finish(reject, reason);
        this.terminate();
      };
      arm(timeoutMs);
      worker.onmessage = ({data}) => {
        if (data.attemptId !== attemptId || data.jobId !== job.jobId) return;
        if (data.type === "ready") {
          // Loading the runtime is not part of the meshing deadline: the
          // deadline starts when the worker says it is ready.
          arm(timeoutMs);
          return;
        }
        worker.onmessage = null;
        worker.onerror = null;
        if (data.type === "rejected") {
          finish(reject, new GuardRejected(job.type, data.message || "The shape is not supported."));
          this.terminate();
          return;
        }
        if (data.type === "error") {
          finish(reject, new GuardFailure(job.type, data.message || "The CAD worker failed."));
          this.terminate();
          return;
        }
        if (data.type === "result") {
          finish(resolve, data);
          return;
        }
      };
      worker.onerror = (event) => {
        finish(reject, new GuardFailure(job.type, event.message || "The CAD worker stopped."));
        this.terminate();
      };
      worker.postMessage({...job, attemptId, jobId: job.jobId}, job.transfer || []);
    });
  }

  cancel() {
    if (this.pendingReject) this.pendingReject(new GuardCancelled());
    this.terminate();
  }

  terminate() {
    if (this.worker) {
      this.worker.onmessage = null;
      this.worker.onerror = null;
      this.worker.terminate();
      this.worker = null;
    }
    this.pendingReject = null;
  }
}
WorkerHandle.counter = 0;

function takeHandle() {
  const handle = idleHandle;
  idleHandle = null;
  return handle && handle.worker ? handle : new WorkerHandle();
}

function giveBack(handle) {
  if (!handle || !handle.worker) return;
  if (idleHandle) {
    handle.terminate();
  } else {
    idleHandle = handle;
  }
}

export function disposeIdleWorker() {
  if (idleHandle) {
    idleHandle.terminate();
    idleHandle = null;
  }
}

function containerHeader(bytes) {
  const size = new DataView(bytes.buffer, bytes.byteOffset, 4).getUint32(0, true);
  return JSON.parse(new TextDecoder().decode(bytes.subarray(4, 4 + size)));
}

export function mergeContainers(parts) {
  const headers = [];
  for (const part of parts) {
    const size = new DataView(part.buffer, part.byteOffset, 4).getUint32(0, true);
    const header = JSON.parse(new TextDecoder().decode(part.subarray(4, 4 + size)));
    headers.push({header, blob: part.subarray(4 + size)});
  }
  const faces = [];
  const chunks = [];
  let offset = 0;
  for (const {header, blob} of headers) {
    for (const face of header.faces) {
      const nodeBytes = face.nodes * 3 * 8;
      const triBytes = face.triangles * 3 * 4;
      if (nodeBytes) chunks.push(blob.subarray(face.offset, face.offset + nodeBytes));
      if (triBytes) chunks.push(blob.subarray(face.offset + nodeBytes, face.offset + nodeBytes + triBytes));
      faces.push({...face, offset});
      offset += nodeBytes + triBytes;
    }
  }
  const head = new TextEncoder().encode(JSON.stringify({faces}));
  const total = 4 + head.length + chunks.reduce((sum, chunk) => sum + chunk.length, 0);
  const out = new Uint8Array(total);
  new DataView(out.buffer).setUint32(0, head.length, true);
  out.set(head, 4);
  let at = 4 + head.length;
  for (const chunk of chunks) {
    out.set(chunk, at);
    at += chunk.length;
  }
  return {container: out, faces};
}

export class GuardedCurvedJob {
  constructor(stlBytes, options = {}) {
    this.stl = stlBytes;
    this.options = {...DEFAULTS, ...options};
    this.jobId = `job-${Date.now()}-${Math.random().toString(16).slice(2)}`;
    this.cancelled = false;
    this.handle = null;
    this.timings = {};
    this.notes = [];
  }

  cancel() {
    this.cancelled = true;
    if (this.handle) {
      this.handle.cancel();
      this.handle = null;
    }
  }

  async run() {
    const started = performance.now();
    const heapBefore = performance.memory?.usedJSHeapSize ?? null;
    try {
      if (this.options.stuck) {
        // Controlled test: a disposable worker that never answers.
        await this.stage("stuck", {}, this.options.buildTimeoutMs);
        throw new GuardFailure("stuck", "The stuck test worker returned unexpectedly.");
      }
      if (this.options.fail) {
        // Controlled test: a worker that dies before producing anything.
        await this.stage("fail", {}, this.options.buildTimeoutMs);
        throw new GuardFailure("fail", "The failing test worker returned unexpectedly.");
      }
      let build;
      try {
        build = await this.stage("build", {
          stl: this.stl.slice(0),
          delayMs: this.options.delayMs,
        }, this.options.buildTimeoutMs);
      } catch (error) {
        if (this.cancelled) throw new GuardCancelled();
        if (error.name === "GuardRejected") throw error;
        // A kernel crash or a deadline on the reconstruction is not a reason
        // to trust the same deterministic call again; one fresh retry is the
        // documented policy, then the job fails with the retained STL intact.
        this.notes.push(`Build attempt 1 failed: ${error.message}`);
        build = await this.stage("build", {stl: this.stl.slice(0)}, this.options.buildTimeoutMs);
      }
      this.timings.build = performance.now() - started;
      const faceCount = build.metrics.faces;
      const indices = Array.from({length: faceCount}, (_, index) => index);
      let mesh = null;
      if (!this.options.faceFallback) {
        const meshStart = performance.now();
        try {
          if (this.options.stuckMesh) {
            await this.stage("stuck", {}, this.options.meshTimeoutMs);
          } else if (this.options.failMesh) {
            await this.stage("fail", {}, this.options.meshTimeoutMs);
          } else {
            mesh = await this.stage("mesh", {
              brep: build.brep.slice(0),
              indices,
              deflection: this.options.deflection,
              angle: this.options.angle,
            }, this.options.meshTimeoutMs);
          }
          this.timings.mesh = performance.now() - meshStart;
        } catch (error) {
          if (this.cancelled) throw new GuardCancelled();
          this.notes.push(`Whole-shape meshing was stopped (${error.message}); trying face by face.`);
        }
      }
      if (!mesh) {
        const fallbackStart = performance.now();
        mesh = await this.meshFaceByFace(build.brep, faceCount);
        this.timings.mesh = performance.now() - fallbackStart;
      }
      const judgeStart = performance.now();
      const judged = await this.stage("judge", {
        stl: this.stl.slice(0),
        mesh: mesh.container.slice(0),
        options: {
          tolerance: this.options.tolerance || build.metrics.tolerance,
          meshing_deflection: this.options.deflection,
        },
      }, this.options.judgeTimeoutMs);
      this.timings.judge = performance.now() - judgeStart;
      this.timings.total = performance.now() - started;
      const heapAfter = performance.memory?.usedJSHeapSize ?? null;
      return {
        jobId: this.jobId,
        memory: {
          pageHeapBefore: heapBefore,
          pageHeapAfter: heapAfter,
          buildWasmBytes: build.memory?.wasmBytes ?? null,
          meshWasmBytes: mesh.memory?.wasmBytes ?? null,
          judgeWasmBytes: judged.memory?.wasmBytes ?? null,
          deviceMemoryGb: navigator.deviceMemory ?? null,
        },
        step: build.step,
        metrics: build.metrics,
        reconstruction: build.reconstruction,
        buildTiming: build.timing,
        mesh: mesh.faces,
        verdict: judged.verdict,
        timings: {...this.timings},
        notes: this.notes,
      };
    } finally {
      if (this.handle) {
        if (this.cancelled) this.handle.terminate();
        else giveBack(this.handle);
        this.handle = null;
      }
    }
  }

  async stage(type, payload, timeoutMs) {
    if (this.cancelled) throw new GuardCancelled();
    this.handle ??= takeHandle();
    const job = {type, jobId: this.jobId, ...payload};
    try {
      return await this.handle.run(job, timeoutMs);
    } catch (error) {
      this.handle.terminate();
      this.handle = null;
      throw error;
    }
  }

  async meshFaceByFace(brep, faceCount) {
    const requested = this.options.deflection;
    const forcedCoarse = new Set(this.options.forceCoarseFaces || []);
    const forcedUnmeshed = new Set(this.options.forceUnmeshedFaces || []);
    const parts = [];
    for (let index = 0; index < faceCount; index += 1) {
      if (this.cancelled) throw new GuardCancelled();
      const attempts = [
        {deflection: requested, control: true, status: "ok"},
        {deflection: requested, control: false, status: "coarse"},
      ];
      if (forcedCoarse.has(index)) {
        attempts.splice(0, 2, {deflection: requested * this.options.coarseFactor,
                              control: true, status: "coarse"});
      }
      let deflection = requested;
      for (let k = 0; k < this.options.coarseTries; k += 1) {
        deflection *= this.options.coarseFactor;
        attempts.push({deflection, control: true, status: "coarse"});
      }
      if (forcedUnmeshed.has(index)) attempts.length = 0;
      let done = false;
      for (const attempt of attempts) {
        let result;
        try {
          result = await this.stage("mesh", {
            brep: brep.slice(0),
            indices: [index],
            deflection: attempt.deflection,
            angle: this.options.angle,
            control: attempt.control,
            statuses: {[index]: attempt.status},
          }, this.options.faceTimeoutMs);
        } catch (error) {
          if (this.cancelled) throw new GuardCancelled();
          this.notes.push(`Face ${index}: ${attempt.deflection.toFixed(4)} mm` +
            `${attempt.control ? "" : " without surface control"} was stopped (${error.message}).`);
          continue;
        }
        const face = result.faces[0];
        if (face && face.triangles > 0) {
          parts.push(result.container);
          if (attempt.status === "coarse") {
            this.notes.push(`Face ${index} meshed at ${attempt.deflection.toFixed(4)} mm` +
              `${attempt.control ? "" : " without surface control"} instead of ${requested.toFixed(4)} mm.`);
          }
          done = true;
          break;
        }
        this.notes.push(`Face ${index} meshed no triangles at ${attempt.deflection.toFixed(4)} mm.`);
      }
      if (!done) {
        const skipped = await this.stage("mesh", {
          brep: brep.slice(0),
          indices: [index],
          deflection: requested,
          skip: true,
          statuses: {[index]: "unmeshed"},
        }, this.options.faceTimeoutMs);
        parts.push(skipped.container);
        this.notes.push(`Face ${index} could not be meshed; it is left out and the report says so.`);
      }
    }
    const merged = mergeContainers(parts);
    return merged;
  }
}
