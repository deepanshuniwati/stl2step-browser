async (page) => {
  await page.goto("http://127.0.0.1:8765/web/");
  const engine = page.getByLabel("Conversion engine");
  if (await engine.isVisible()) await engine.selectOption("browser");
  await page.getByLabel("Choose an STL file").setInputFiles("tests/models/cad_bracket_fillets.stl");
  const status = page.getByRole("status");
  const start = Date.now();
  await page.getByRole("button", {name: "Convert to STEP"}).click();
  await status.filter({hasText: /File checked/}).waitFor({timeout: 300_000});
  const report = await page.evaluate(() => window.meshMixLastResult?.report);
  const [file] = await Promise.all([
    page.waitForEvent("download", {timeout: 60_000}),
    page.getByRole("link", {name: "Download STEP"}).click(),
  ]);
  await file.saveAs("output/playwright/browser-cad-cad_bracket_fillets.step");
  return {elapsed: (Date.now() - start) / 1000, text: await status.innerText(), report};
}
