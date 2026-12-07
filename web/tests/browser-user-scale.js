async (page) => {
  await page.goto("http://127.0.0.1:8765/web/");
  const engine = page.getByLabel("Conversion engine");
  if (await engine.isVisible()) await engine.selectOption("browser");
  await page.getByLabel("Choose an STL file").setInputFiles("output/playwright/torus-2560.stl");
  const status = page.getByRole("status");
  await page.getByRole("button", {name: "Convert to STEP"}).click();
  await status.filter({hasText: /1 CAD face \(1 torus\)/}).waitFor({timeout: 120_000});
  const text = await status.innerText();
  if (/solids of revolution|planes and cylinders/i.test(text)) {
    throw new Error("The old Python planar/curved message is still running: " + text);
  }
  const [file] = await Promise.all([
    page.waitForEvent("download"),
    page.getByRole("link", {name: "Download STEP"}).click(),
  ]);
  await file.saveAs("output/playwright/browser-torus-2560.step");
  return {text, report: await page.evaluate(() => window.meshMixLastResult?.report)};
}
