async (page) => {
  await page.goto("http://127.0.0.1:8765/web/");
  return await page.evaluate(async () => {
    const {GuardedCurvedJob, disposeIdleWorker} = await import("/web/guard.js");
    disposeIdleWorker();
    const bytes = new Uint8Array(await (await fetch("/output/playwright/flanged-bushing.stl")).arrayBuffer());
    const out = {};
    const now = () => performance.now();

    let t = now();
    const normal = await new GuardedCurvedJob(bytes.slice(), {}).run();
    out.normal = {ms: Math.round(now() - t), ok: normal.verdict.ok, faces: normal.metrics.faces,
                  statuses: normal.mesh.map((face) => face.status), timings: normal.timings};

    // A controlled per-face fallback: one face skips the requested setting and
    // one is left out, so the report and the fidelity verdict must say so.
    t = now();
    const forced = await new GuardedCurvedJob(bytes.slice(), {
      faceFallback: true, forceCoarseFaces: [2], forceUnmeshedFaces: [3],
    }).run();
    out.forced = {
      ms: Math.round(now() - t),
      statuses: forced.mesh.map((face) => ({index: face.index, status: face.status,
                                            deflection: face.deflection})),
      verdict: forced.verdict,
      notes: forced.notes,
    };

    // A stuck whole-shape mesh call reaches the page's deadline; the worker is
    // replaced and the job resumes face by face.
    t = now();
    const stuck = await new GuardedCurvedJob(bytes.slice(), {
      stuckMesh: true, meshTimeoutMs: 1500, faceTimeoutMs: 20_000,
    }).run();
    out.stuckMesh = {ms: Math.round(now() - t), ok: stuck.verdict.ok, faces: stuck.metrics.faces,
                     notes: stuck.notes.slice(0, 3)};

    // A worker failure, then a normal job in the same page.
    t = now();
    try {
      await new GuardedCurvedJob(bytes.slice(), {fail: true, buildTimeoutMs: 5000}).run();
      out.fail = "unexpected success";
    } catch (error) {
      out.fail = {name: error.name, message: error.message, ms: Math.round(now() - t)};
    }
    t = now();
    const afterFail = await new GuardedCurvedJob(bytes.slice(), {}).run();
    out.afterFail = {ms: Math.round(now() - t), ok: afterFail.verdict.ok, faces: afterFail.metrics.faces};

    // User cancellation ends the job without a retry.
    t = now();
    const cancelled = new GuardedCurvedJob(bytes.slice(), {delayMs: 15000});
    const pending = cancelled.run();
    setTimeout(() => cancelled.cancel(), 100);
    try {
      await pending;
      out.cancel = "unexpected success";
    } catch (error) {
      out.cancel = {name: error.name, message: error.message, ms: Math.round(now() - t)};
    }
    t = now();
    const afterCancel = await new GuardedCurvedJob(bytes.slice(), {}).run();
    out.afterCancel = {ms: Math.round(now() - t), ok: afterCancel.verdict.ok, faces: afterCancel.metrics.faces};

    // Two jobs at once keep their own identities and answers.
    const slow = new GuardedCurvedJob(bytes.slice(), {delayMs: 4000});
    const slowPromise = slow.run();
    const fast = new GuardedCurvedJob(bytes.slice(), {});
    const fastResult = await fast.run();
    const slowResult = await slowPromise;
    out.concurrent = {
      fast: {jobId: fastResult.jobId, ok: fastResult.verdict.ok},
      slow: {jobId: slowResult.jobId, ok: slowResult.verdict.ok},
      distinct: fastResult.jobId !== slowResult.jobId,
    };

    disposeIdleWorker();
    return out;
  });
}
