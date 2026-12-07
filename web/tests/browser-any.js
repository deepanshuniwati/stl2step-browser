async (page) => {
  const origin = "http://127.0.0.1:8765";
  const unexpected = [];
  await page.context().route("**/*", (route) => {
    const request = route.request();
    const url = new URL(request.url());
    if (url.origin === origin && request.method() === "GET" && url.pathname !== "/api/convert") {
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

  async function convertOne(input, savedAs) {
    await picker.setInputFiles(input);
    const start = Date.now();
    await convert.click();
    await status.filter({hasText: /faceted planar faces/}).waitFor({timeout: 300_000});
    const elapsed = (Date.now() - start) / 1000;
    const text = await status.innerText();
    const [file] = await Promise.all([page.waitForEvent("download"), download.click()]);
    await file.saveAs("output/playwright/" + savedAs);
    const info = await page.evaluate(() => ({
      mode: window.meshMixLastResult?.mode,
      metrics: window.meshMixLastResult?.metrics,
      verdict: window.meshMixLastResult?.verdict,
      timings: window.meshMixLastResult?.timings,
    }));
    if (!text.includes("Faceted fallback")) throw new Error("The faceted fallback was not named: " + text);
    if (info.metrics?.mode !== "faceted") throw new Error("Expected faceted mode.");
    results.push({input, elapsed, text, saved: file.suggestedFilename(), info});
  }

  // A cone and a torus are outside the analytic plane/cylinder revolved class.
  await convertOne("output/playwright/cone.stl", "browser-any-cone.step");
  await convertOne("output/playwright/torus.stl", "browser-any-torus.step");

  if (unexpected.length) throw new Error("Unexpected browser requests: " + unexpected.join(", "));
  results.push("Only loopback GET requests observed.");
  return results;
}
