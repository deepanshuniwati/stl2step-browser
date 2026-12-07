async (page) => {
  const origin = "http://127.0.0.1:8765";
  await page.goto(origin + "/web/");
  const engine = page.getByLabel("Conversion engine");
  if (await engine.isVisible()) await engine.selectOption("browser");
  const picker = page.getByLabel("Choose an STL file");
  const convert = page.getByRole("button", {name: "Convert to STEP"});
  const cancel = page.getByRole("button", {name: "Cancel"});
  const status = page.getByRole("status");
  const download = page.getByRole("link", {name: "Download STEP"});

  await page.evaluate(() => { window.meshMixGuardConfig = {delayMs: 15000}; });
  await picker.setInputFiles("output/playwright/flanged-bushing.stl");
  await convert.click();
  await cancel.waitFor({timeout: 30_000});
  await cancel.click();
  await status.filter({hasText: /Cancelled/}).waitFor({timeout: 30_000});
  const cancelled = await status.innerText();
  if (await download.isVisible()) throw new Error("A download appeared after cancellation.");

  // The same tab must run a normal job after a user cancellation.
  await page.evaluate(() => { window.meshMixGuardConfig = {}; });
  await picker.setInputFiles("output/playwright/flanged-bushing.stl");
  await convert.click();
  await status.filter({hasText: /6 CAD faces/}).waitFor({timeout: 300_000});
  const recovered = await status.innerText();
  const [file] = await Promise.all([page.waitForEvent("download"), download.click()]);
  await file.saveAs("output/playwright/browser-after-cancel.step");
  return {cancelled, recovered, saved: file.suggestedFilename()};
}
