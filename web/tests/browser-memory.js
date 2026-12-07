async (page) => {
  await page.goto("http://127.0.0.1:8765/web/");
  return await page.evaluate(async () => {
    const {GuardedCurvedJob, disposeIdleWorker} = await import("/web/guard.js");
    disposeIdleWorker();
    const bytes = new Uint8Array(await (await fetch("/output/playwright/flanged-bushing.stl")).arrayBuffer());
    const heap = () => performance.memory?.usedJSHeapSize ?? null;
    const out = {coldStartHeap: heap(), deviceMemoryGb: navigator.deviceMemory ?? null, jobs: []};
    for (let k = 0; k < 2; k += 1) {
      const started = performance.now();
      const result = await new GuardedCurvedJob(bytes.slice(), {}).run();
      out.jobs.push({
        index: k,
        ms: Math.round(performance.now() - started),
        timings: result.timings,
        memory: result.memory,
        heapAfter: heap(),
        stepBytes: result.step.length,
      });
    }
    try {
      out.agentMemoryBytes = (await performance.measureUserAgentSpecificMemory()).bytes;
    } catch (error) {
      out.agentMemoryError = String(error);
    }
    disposeIdleWorker();
    out.heapAfterDispose = heap();
    return out;
  });
}
