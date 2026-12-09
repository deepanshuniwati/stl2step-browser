async (page) => {
  await page.goto("http://127.0.0.1:8765/web/");
  const engine = page.getByLabel("Conversion engine");
  if (await engine.isVisible()) await engine.selectOption("browser");
  await page.getByLabel("Choose an STL file").setInputFiles("output/playwright/sphere.stl");
  const status = page.getByRole("status");
  await page.getByRole("button", {name: "Convert to STEP"}).click();
  await status.filter({hasText: /1 CAD face \(1 sphere\)/}).waitFor({timeout: 120_000});
  await page.waitForFunction(
    () => /GPU preflight/.test(document.querySelector("#gpu-stats")?.textContent || ""),
    null,
    {timeout: 120_000},
  );
  const stats = await page.locator("#gpu-stats").innerText();
  if (!/sphere hint/.test(stats)) throw new Error(stats);
  const report = await page.evaluate(() => window.meshMixLastResult?.report);
  if (report?.shape_hint !== true) throw new Error("The sphere hint was not used: " + JSON.stringify(report));
  if (report?.spheres !== 1) throw new Error("The result is not one sphere.");
  const [file] = await Promise.all([
    page.waitForEvent("download"),
    page.getByRole("link", {name: "Download STEP"}).click(),
  ]);
  await file.saveAs("output/playwright/browser-gpu-sphere.step");
  return {stats, text: await status.innerText(), report};
}
