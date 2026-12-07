async (page) => {
  // Use whichever loopback port the session was opened on, so the same test
  // runs against web/serve.py on 8765 or on a port beside the static server.
  const origin = new URL(page.url()).origin;
  const external = [];
  await page.context().route("**/*", (route) => {
    if (new URL(route.request().url()).origin === origin) return route.continue();
    external.push(route.request().url());
    return route.abort();
  });

  await page.goto(origin + "/web/");
  const picker = page.getByLabel("Choose an STL file");
  const engine = page.getByLabel("Conversion engine");
  const status = page.getByRole("status");
  const convert = page.getByRole("button", {name: "Convert to STEP"});
  const download = page.getByRole("link", {name: "Download STEP"});
  await engine.waitFor();
  if (await engine.inputValue() !== "desktop") throw new Error("Desktop Auto was not the default.");

  await picker.setInputFiles("output/playwright/flanged-bushing.stl");
  await page.evaluate(() => {
    const status = document.querySelector("#status");
    window.desktopStages = [];
    new MutationObserver(() => window.desktopStages.push(status.textContent))
      .observe(status, {childList: true});
  });
  await convert.click();
  await status.filter({hasText: /Desktop Auto verified the STEP\. 1 solid · 6 CAD faces/}).waitFor({timeout: 90_000});
  const stages = await page.evaluate(() => window.desktopStages);
  if (!stages.some((stage) => /finding its features|Recognising|Comparing the CAD faces/.test(stage))) {
    throw new Error("No desktop progress appeared in the UI.");
  }
  const [file] = await Promise.all([page.waitForEvent("download"), download.click()]);
  if (file.suggestedFilename() !== "flanged-bushing.step") throw new Error(file.suggestedFilename());
  await file.saveAs("output/playwright/desktop-flanged-bushing.step");
  const success = await status.innerText();

  await picker.setInputFiles({name: "invalid.stl", mimeType: "application/octet-stream", buffer: Buffer.from("broken")});
  await convert.click();
  const error = page.locator("#status.error");
  await error.filter({hasText: /STL|mesh/i}).waitFor({timeout: 20_000});
  if (await download.isVisible()) throw new Error("A stale download remained after the error.");
  if (external.length) throw new Error("External requests: " + external.join(", "));
  return {success, error: await error.innerText()};
}
