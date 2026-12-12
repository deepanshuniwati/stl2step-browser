async (page) => {
  const current = page.url();
  const origin = /^https?:/.test(current) ? new URL(current).origin : "http://127.0.0.1:8765";
  await page.goto(origin + "/web/");
  const status = page.getByRole("status");
  const ready = status.filter({hasText: /six planar faces\. 40 × 30 × 20 mm overall/});
  await page.getByRole("button", {name: "Try sample block"}).click();
  await ready.waitFor({timeout: 90_000});
  const picker = page.getByLabel("Choose an STL file");
  const convert = page.getByRole("button", {name: "Convert to STEP"});
  const download = page.getByRole("link", {name: "Download STEP"});
  async function convertAndSave(input, savedAs, pattern, timeout) {
    const start = Date.now();
    await picker.setInputFiles(input);
    await convert.click();
    await status.filter({hasText: pattern}).or(page.locator("#status.error")).waitFor({timeout});
    const message = await status.innerText();
    if (await page.locator("#status.error").isVisible()) throw new Error(savedAs + ": " + message);
    const [file] = await Promise.all([
      page.waitForEvent("download"), download.click(),
    ]);
    if (file.suggestedFilename() !== savedAs) throw new Error(file.suggestedFilename());
    await file.saveAs("output/playwright/" + savedAs);
    const report = await page.evaluate(() => window.meshMixLastResult?.report);
    if (report?.judge?.ok !== true || report.closed !== true || report.step_solids !== 1) {
      throw new Error(savedAs + ": " + message);
    }
    if (report.simplified && (!report.decimation_target_met ||
        !Number.isFinite(report.decimation_error) || report.decimation_error > report.decimation_budget)) {
      throw new Error(savedAs + ": simplification exceeded its budget");
    }
    return {message, elapsed: (Date.now() - start) / 1000};
  }

  const start = Date.now();
  await picker.setInputFiles("output/playwright/dense-block.stl");
  await convert.click();
  const done = page.locator("#status.error").or(ready);
  await done.waitFor({timeout: 180_000});
  const message = await status.innerText();
  if (!message.includes("six planar faces. 40 × 30 × 20 mm overall")) throw new Error(message);
  const elapsed = (Date.now() - start) / 1000;
  const [file] = await Promise.all([
    page.waitForEvent("download"), download.click(),
  ]);
  if (file.suggestedFilename() !== "dense-block.step") throw new Error(file.suggestedFilename());
  await file.saveAs("output/playwright/dense-block.step");

  // Dense genus-1 mesh no exact detector matches (modulated tube radius):
  // decimated faceted route, judged against the original mesh, instead of
  // the expensive detectors and general recognition that do not finish.
  const torus = await convertAndSave(
    "output/playwright/lumpy-torus.stl", "lumpy-torus.step", /faceted faces/, 300_000);
  if (!torus.message.includes("Collapse error budget")) throw new Error(torus.message);
  if (!torus.message.includes("decimation error")) throw new Error(torus.message);

  // A dense exact cylinder keeps its analytic fast path at this size.
  const cylinder = await convertAndSave(
    "output/playwright/dense-cylinder.stl", "dense-cylinder.step",
    /3 CAD faces \(2 planes, 1 cylinder\)/, 180_000);

  const thinHoles = await convertAndSave(
    "output/playwright/dense-thin-holes.stl", "dense-thin-holes.step", /14 CAD faces \(14 planes\).*exact planar fast path/, 90_000);

  return {message, elapsed, torus, cylinder, thinHoles};
}
