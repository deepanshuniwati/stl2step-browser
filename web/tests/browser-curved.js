async (page) => {
  const origin = "http://127.0.0.1:8765";
  const unexpected = [];
  const seen = new Set();
  await page.context().route("**/*", (route) => {
    const request = route.request();
    const url = new URL(request.url());
    if (url.origin === origin && request.method() === "GET" && url.pathname !== "/api/convert") {
      seen.add(url.pathname);
      return route.continue();
    }
    unexpected.push(request.method() + " " + request.url());
    return route.abort();
  });

  await page.goto(origin + "/web/");
  const engine = page.getByLabel("Conversion engine");
  if (await engine.isVisible()) await engine.selectOption("browser");
  const picker = page.getByLabel("Choose an STL file");
  const convert = page.getByRole("button", {name: "Convert to STEP"});
  const status = page.getByRole("status");
  const download = page.getByRole("link", {name: "Download STEP"});
  const results = [];

  async function convertOne(input, expected) {
    await picker.setInputFiles(input);
    const start = Date.now();
    await convert.click();
    await status.filter({hasText: expected}).waitFor({timeout: 300_000});
    const elapsed = (Date.now() - start) / 1000;
    const text = await status.innerText();
    const [file] = await Promise.all([page.waitForEvent("download"), download.click()]);
    const saved = "browser-" + file.suggestedFilename();
    await file.saveAs("output/playwright/" + saved);
    const info = await page.evaluate(() => ({
      mode: window.meshMixLastResult?.mode,
      verdict: window.meshMixLastResult?.verdict,
      timings: window.meshMixLastResult?.timings,
      reconstruction: window.meshMixLastResult?.reconstruction,
      metrics: window.meshMixLastResult?.metrics,
    }));
    results.push({input, elapsed, text, saved, info});
  }

  // Cold: the bushing passes the planar path first, then the guarded curved path.
  await convertOne("output/playwright/flanged-bushing.stl",
    /6 CAD faces \(3 planes, 3 cylinders\)\. 34/);
  // Warm: the supervisor's idle worker is reused, and the axis is now X,
  // rotated and translated far from the origin.
  await convertOne("output/playwright/revolved-variant.stl",
    /6 CAD faces \(3 planes, 3 cylinders\)\. 10 × 26/);

  // The planar path still works in the same tab after curved jobs.
  await page.getByRole("button", {name: "Try sample block"}).click();
  await status.filter({hasText: /six planar faces\. 40 × 30 × 20 mm overall/}).waitFor({timeout: 300_000});
  results.push({sampleAfterCurved: await status.innerText()});
  if (await download.isVisible()) {
    const [file] = await Promise.all([page.waitForEvent("download"), download.click()]);
    await file.saveAs("output/playwright/browser-sample-after-curved.step");
  }

  if (unexpected.length) throw new Error("Unexpected browser requests: " + unexpected.join(", "));
  results.push("Only loopback GET requests observed: " +
    [...seen].sort().slice(0, 12).join(", ") + (seen.size > 12 ? ", …" : ""));
  return results;
}
