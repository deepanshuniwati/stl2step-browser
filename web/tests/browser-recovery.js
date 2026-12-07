async (page) => {
  const origin = "http://127.0.0.1:8765";
  await page.goto(origin + "/web/");
  const engine = page.getByLabel("Conversion engine");
  if (await engine.isVisible()) await engine.selectOption("browser");
  const picker = page.getByLabel("Choose an STL file");
  const convert = page.getByRole("button", {name: "Convert to STEP"});
  const status = page.getByRole("status");
  const download = page.getByRole("link", {name: "Download STEP"});
  const out = {};

  // A stuck job reaches the injected deadline and leaves a clear error.
  await page.evaluate(() => {
    window.meshMixGuardConfig = {stuck: true, buildTimeoutMs: 1500};
  });
  await picker.setInputFiles("output/playwright/flanged-bushing.stl");
  await convert.click();
  await page.locator("#status.error").filter({hasText: /did not finish|stuck/i})
    .waitFor({timeout: 120_000});
  out.stuck = await status.innerText();
  if (await download.isVisible()) throw new Error("A download appeared after a stuck job.");

  // The same tab then converts normally.
  await page.evaluate(() => { window.meshMixGuardConfig = {}; });
  await picker.setInputFiles("output/playwright/flanged-bushing.stl");
  await convert.click();
  await status.filter({hasText: /6 CAD faces/}).waitFor({timeout: 300_000});
  out.recovered = await status.innerText();
  const [file] = await Promise.all([page.waitForEvent("download"), download.click()]);
  await file.saveAs("output/playwright/browser-recovered.step");

  // A forced per-face fallback is visible in the status and the download is
  // still offered, with the surface check's gap named.
  await page.evaluate(() => {
    window.meshMixGuardConfig = {
      faceFallback: true, forceCoarseFaces: [2], forceUnmeshedFaces: [3],
    };
  });
  await picker.setInputFiles("output/playwright/flanged-bushing.stl");
  await convert.click();
  await status.filter({hasText: /6 CAD faces/}).waitFor({timeout: 300_000});
  out.degraded = await status.innerText();
  out.degradedClass = await status.getAttribute("class");
  if (!/coarser|unmeshed/.test(out.degraded)) throw new Error("The degraded face report was not shown.");
  if (!(out.degradedClass || "").includes("error")) throw new Error("The degraded verdict was not marked.");
  if (!(await download.isVisible())) throw new Error("No download after a degraded but valid conversion.");
  const [degraded] = await Promise.all([page.waitForEvent("download"), download.click()]);
  await degraded.saveAs("output/playwright/browser-degraded.step");
  await page.evaluate(() => { window.meshMixGuardConfig = {}; });
  return out;
}
