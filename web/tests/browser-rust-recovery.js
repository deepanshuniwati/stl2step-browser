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
  const out = {};

  // A too-short deadline must end the job and leave no download.
  await page.evaluate(() => { window.meshMixRustConfig = {timeoutMs: 1}; });
  await picker.setInputFiles("output/playwright/flanged-bushing.stl");
  await convert.click();
  await status.filter({hasText: /did not finish|Rust engine/i}).waitFor({timeout: 30_000});
  out.timeout = await status.innerText();
  if (await download.isVisible()) throw new Error("A download appeared after a timeout.");

  // The same tab then converts normally.
  await page.evaluate(() => { window.meshMixRustConfig = {}; });
  await picker.setInputFiles("output/playwright/flanged-bushing.stl");
  await convert.click();
  await status.filter({hasText: /6 CAD faces/}).waitFor({timeout: 120_000});
  out.recovered = await status.innerText();
  const [file] = await Promise.all([page.waitForEvent("download"), download.click()]);
  await file.saveAs("output/playwright/rust-after-timeout.step");

  // Cancel a real 1M-triangle job, then convert normally.
  await picker.setInputFiles("output/playwright/dense-block.stl");
  await convert.click();
  await status.filter({hasText: /Converting|Reading STL|Recognising surfaces|Repairing mesh|large STL/})
    .waitFor({timeout: 60_000});
  await page.waitForTimeout(100);
  await cancel.click();
  await status.filter({hasText: /Cancelled/}).waitFor({timeout: 30_000});
  out.cancelled = await status.innerText();
  if (await download.isVisible()) throw new Error("A download appeared after cancellation.");

  await picker.setInputFiles("output/playwright/flanged-bushing.stl");
  await convert.click();
  await status.filter({hasText: /6 CAD faces/}).waitFor({timeout: 120_000});
  out.afterCancel = await status.innerText();
  const [second] = await Promise.all([page.waitForEvent("download"), download.click()]);
  await second.saveAs("output/playwright/rust-after-cancel.step");
  return out;
}
