async (page) => {
  await page.goto("http://127.0.0.1:8765/web/");
  await page.getByRole("button", {name: "Try sample block"}).click();
  await page.locator("#status").filter({hasText: /six planar faces/}).waitFor({timeout: 120_000});
  await page.waitForFunction(
    () => /GPU preflight/.test(document.querySelector("#gpu-stats")?.textContent || ""),
    null,
    {timeout: 120_000},
  );
  await page.getByText("Renderer details", {exact: true}).click();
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
  const partialWorkgroup = await page.evaluate(async () => {
    const url = "/web/gpu-engine/mesh_mix_gpu";
    const {default: init, create_preview} = await import(`${url}.js?v=37`);
    await init({module_or_path: new URL(`${url}_bg.wasm?v=37`, location.origin)});
    const preview = await create_preview(document.createElement("canvas"));
    try {
      const bytes = new Uint8Array(84 + 65 * 50);
      const stl = new DataView(bytes.buffer);
      stl.setUint32(80, 65, true);
      for (let i = 0; i < 64; i++) {
        stl.setFloat32(84 + 50 * i + 24, 1, true);
        stl.setFloat32(84 + 50 * i + 40, 1, true);
      }
      preview.upload_stl(bytes);
      return JSON.parse(await preview.analyze());
    } finally {
      preview.destroy();
      preview.free();
    }
  });
  if (partialWorkgroup.triangles !== 65 || partialWorkgroup.degenerate !== 1 ||
      partialWorkgroup.area !== 32 || partialWorkgroup.readback_bytes !== 32) {
    throw new Error(`Unexpected workgroup reduction: ${JSON.stringify(partialWorkgroup)}`);
  }
  return {gpu, stats, bushingStats, partialWorkgroup};
}
