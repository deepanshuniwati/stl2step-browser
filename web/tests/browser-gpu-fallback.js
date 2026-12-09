async (page) => {
  await page.addInitScript(() => {
    Object.defineProperty(Navigator.prototype, "gpu", {
      configurable: true,
      get: () => undefined,
    });
  });
  await page.goto("http://127.0.0.1:8765/web/");
  const engine = page.getByLabel("Conversion engine");
  if (await engine.isVisible()) await engine.selectOption("browser");
  await page.getByRole("button", {name: "Try sample block"}).click();
  await page.locator("#status").filter({hasText: /six planar faces/}).waitFor({timeout: 120_000});
  const gpu = await page.locator("#gpu-status").innerText();
  if (!/not available/.test(gpu)) throw new Error(gpu);
  const display = await page.locator("#preview").evaluate((canvas) => getComputedStyle(canvas).display);
  if (display !== "none") throw new Error("The GPU canvas should be hidden without WebGPU.");
  return {conversion: await page.locator("#status").innerText(), gpu, display};
}
