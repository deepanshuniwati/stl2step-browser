async (page) => {
  await page.goto("http://127.0.0.1:8765/web/");
  await page.getByRole("button", {name: "Try sample block"}).click();
  await page.locator("#status").filter({hasText: /six planar faces/}).waitFor({timeout: 120_000});
  await page.waitForFunction(
    () => /GPU preflight/.test(document.querySelector("#gpu-stats")?.textContent || ""),
    null,
    {timeout: 120_000},
  );
  const gpu = await page.locator("#gpu-status").innerText();
  const stats = await page.locator("#gpu-stats").innerText();
  if (!/WebGPU/.test(gpu)) throw new Error(gpu);
  if (!/12 triangles/.test(stats)) throw new Error(stats);
  if (!/0 degenerate/.test(stats)) throw new Error(stats);
  if (!/24,?000\.000 mm³ mesh volume/.test(stats)) throw new Error(stats);
  const shaded = page.getByRole("button", {name: "Shaded view"});
  await shaded.click();
  if (await shaded.getAttribute("aria-pressed") !== "true") throw new Error("Shaded view did not turn on");
  await page.locator("#preview").screenshot({path: "output/playwright/gpu-preview.png"});
  await page.locator("#preview").hover({position: {x: 200, y: 160}});
  await page.mouse.down();
  await page.mouse.move(260, 180);
  await page.mouse.up();
  if (await page.locator("#gpu-status.error").count()) {
    throw new Error(await page.locator("#gpu-status").innerText());
  }

  await shaded.click();
  if (await shaded.getAttribute("aria-pressed") !== "false") throw new Error("Shaded view did not turn off");
  await page.getByLabel("Choose an STL file").setInputFiles("output/playwright/flanged-bushing.stl");
  await page.getByRole("button", {name: "Convert to STEP"}).click();
  await page.locator("#status").filter({hasText: /6 CAD faces/}).waitFor({timeout: 120_000});
  await page.waitForFunction(
    () => /1,?260 triangles/.test(document.querySelector("#gpu-stats")?.textContent || ""),
    null,
    {timeout: 120_000},
  );
  const bushingStats = await page.locator("#gpu-stats").innerText();
  if (!/6,?304\.5/.test(bushingStats)) throw new Error(bushingStats);
  return {gpu, stats, bushingStats};
}
