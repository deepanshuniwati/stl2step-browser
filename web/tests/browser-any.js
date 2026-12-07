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

  async function convertOne(input, savedAs, expected, check) {
    await picker.setInputFiles(input);
    const start = Date.now();
    await convert.click();
    await status.filter({hasText: expected}).waitFor({timeout: 300_000});
    const elapsed = (Date.now() - start) / 1000;
    const text = await status.innerText();
    const [file] = await Promise.all([page.waitForEvent("download"), download.click()]);
    await file.saveAs("output/playwright/" + savedAs);
    const report = await page.evaluate(() => window.meshMixLastResult?.report);
    check(report);
    results.push({input, elapsed, text, saved: file.suggestedFilename(), report});
  }

  // A cone and a torus must become analytic surfaces, not facets.
  await convertOne("output/playwright/cone.stl", "browser-any-cone.step",
    /3 CAD faces \(2 planes, 1 cone\)/, (report) => {
      if (report?.cones !== 1 || report?.planes !== 2) throw new Error("Cone was not analytic.");
    });
  await convertOne("output/playwright/torus.stl", "browser-any-torus.step",
    /1 CAD face \(1 torus\)/, (report) => {
      if (report?.tori !== 1) throw new Error("Torus was not analytic.");
    });

  if (unexpected.length) throw new Error("Unexpected browser requests: " + unexpected.join(", "));
  results.push("Only loopback GET requests observed.");
  return results;
}
