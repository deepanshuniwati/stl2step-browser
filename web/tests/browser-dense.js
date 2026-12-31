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
  const cancel = page.getByRole("button", {name: "Cancel", exact: true});
  const previewMode = page.getByRole("group", {name: "Preview model"});
  const inputPreview = previewMode.getByRole("button", {name: "Input", exact: true});
  const resultPreview = previewMode.getByRole("button", {name: "Result", exact: true});
  const canvas = page.locator("#mesh-preview");
  const elapsed = page.locator("#elapsed");
  const readPreview = () => canvas.evaluate(async (element) => {
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    return element.toDataURL();
  });
  async function checkResultPreview() {
    const inputImage = await readPreview();
    await resultPreview.click();
    if (await resultPreview.getAttribute("aria-pressed") !== "true" ||
        !(await page.locator("#preview-caption").innerText()).includes("STEP result") ||
        await readPreview() === inputImage) {
      throw new Error("Result preview did not display the exported shape.");
    }
    await inputPreview.click();
    if (await inputPreview.getAttribute("aria-pressed") !== "true" ||
        await readPreview() !== inputImage) {
      throw new Error("Input preview did not return to the same view.");
    }
  }
  async function convertAndSave(input, savedAs, pattern, timeout) {
    const start = Date.now();
    if (input) await picker.setInputFiles(input);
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
    if (report.simplified) {
      const usedMeshoptimizer = report.meshoptimizer_status === "accepted";
      const error = usedMeshoptimizer ? report.meshoptimizer_estimated_error : report.decimation_error;
      const accepted = usedMeshoptimizer ? report.judge.fit_ok : report.decimation_target_met;
      // The meshoptimizer path is calibrated at up to 1.25x the decimation
      // budget (see guarded_facets::ERROR_SCALES); the judge is its gate.
      const errorLimit = report.decimation_budget * (usedMeshoptimizer ? 1.25 : 1);
      if (accepted !== true || !Number.isFinite(error) || error > errorLimit) {
        throw new Error(savedAs + ": simplification exceeded its budget");
      }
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
  const elapsedSeconds = (Date.now() - start) / 1000;
  const [file] = await Promise.all([
    page.waitForEvent("download"), download.click(),
  ]);
  if (file.suggestedFilename() !== "dense-block.step") throw new Error(file.suggestedFilename());
  await file.saveAs("output/playwright/dense-block.step");
  await checkResultPreview();

  // Cancel after the slow fixture reaches a real engine stage. Verify that
  // the clock and the interactive input preview both update mid-conversion.
  await picker.setInputFiles("output/playwright/lumpy-torus.stl");
  await convert.click();
  await status.filter({hasText: /Simplifying dense mesh/}).waitFor({timeout: 60_000});
  await page.locator("#preview-stage-status").filter({hasText: /Simplifying dense mesh/}).waitFor();
  if (await page.locator('#conversion-progress [aria-current="step"]').textContent() !== "Rebuild") {
    throw new Error("Simplification should show the rebuild phase");
  }
  await page.waitForFunction(() => {
    const clock = document.querySelector("#elapsed");
    return clock?.checkVisibility() && clock.textContent !== "0:00 elapsed";
  });
  const beforeOrbit = await readPreview();
  await canvas.press("ArrowRight");
  if (await readPreview() === beforeOrbit) throw new Error("Input preview did not orbit during conversion.");
  await cancel.click();
  await status.filter({hasText: /Cancelled/}).waitFor();
  if (await elapsed.isVisible() || await download.isVisible() || await previewMode.isVisible() ||
      !(await convert.isEnabled())) {
    throw new Error("Cancelled conversion left stale progress or output.");
  }

  // Dense genus-1 mesh no exact detector matches (modulated tube radius):
  // the default guarded meshoptimizer route decimates to faceted faces and is
  // judged against the original mesh, instead of the expensive detectors and
  // general recognition that do not finish.
  const torus = await convertAndSave(
    null, "lumpy-torus.step", /faceted faces/, 300_000);
  const torusReport = await page.evaluate(() => window.meshMixLastResult.report);
  if (!torusReport.meshoptimizer_status || torusReport.meshoptimizer_status === "module_unavailable") {
    throw new Error("The guarded reducer was not served and exercised.");
  }
  if (torusReport.meshoptimizer_status === "accepted" &&
      (!torusReport.judge.ok || torusReport.step_solids !== 1 || torusReport.decimation_error !== null ||
       !Number.isFinite(torusReport.meshoptimizer_estimated_error))) {
    throw new Error("The accepted candidate did not pass or report its STEP checks.");
  }
  if (!torus.message.includes("Collapse error budget")) throw new Error(torus.message);
  if (!torus.message.includes("decimation error")) throw new Error(torus.message);
  await checkResultPreview();

  // A dense exact cylinder keeps its analytic fast path at this size.
  const cylinder = await convertAndSave(
    "output/playwright/dense-cylinder.stl", "dense-cylinder.step",
    /3 CAD faces \(2 planes, 1 cylinder\)/, 180_000);

  const thinHoles = await convertAndSave(
    "output/playwright/dense-thin-holes.stl", "dense-thin-holes.step", /14 CAD faces \(14 planes\).*exact planar fast path/, 90_000);
  if (await page.evaluate(() => window.meshMixLastResult.report.meshoptimizer_status !== null)) {
    throw new Error("The exact planar route attempted meshoptimizer.");
  }
  await resultPreview.click();
  await page.getByLabel("STL units").selectOption("25.4");
  if (await previewMode.isVisible() || await download.isVisible() ||
      (await page.locator("#preview-caption").innerText()).includes("STEP result")) {
    throw new Error("Changing units left a stale result preview.");
  }

  return {message, elapsed: elapsedSeconds, torus, cylinder, thinHoles, livePreview: "passed"};
}
