async (page) => {
  const origin = "http://127.0.0.1:8765";
  const [capability] = await Promise.all([
    page.waitForResponse((response) => response.url() === origin + "/api/engine"),
    page.goto(origin + "/web/"),
  ]);
  if (capability.ok() && (await capability.json()).desktop === true) {
    await page.getByLabel("Conversion engine").selectOption("browser");
  }
  const status = page.getByRole("status");
  const ready = status.filter({hasText: /six planar faces\. 40 × 30 × 20 mm overall/});
  await page.getByRole("button", {name: "Try sample block"}).click();
  await ready.waitFor({timeout: 90_000});
  const start = Date.now();
  await page.getByLabel("Choose an STL file").setInputFiles("output/playwright/dense-block.stl");
  await page.getByRole("button", {name: "Convert to STEP"}).click();
  const done = page.locator("#status.error").or(ready);
  await done.waitFor({timeout: 180_000});
  const message = await status.innerText();
  if (!message.includes("six planar faces. 40 × 30 × 20 mm overall")) throw new Error(message);
  const elapsed = (Date.now() - start) / 1000;
  const [file] = await Promise.all([
    page.waitForEvent("download"), page.getByRole("link", {name: "Download STEP"}).click(),
  ]);
  if (file.suggestedFilename() !== "dense-block.step") throw new Error(file.suggestedFilename());
  await file.saveAs("output/playwright/dense-block.step");
  return {message, elapsed};
}
