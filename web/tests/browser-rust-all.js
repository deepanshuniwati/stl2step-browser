async (page) => {
  const origin = "http://127.0.0.1:8765";
  const fixtures = [
    ["block", "/web/samples/block.stl"],
    ["bushing", "/output/playwright/flanged-bushing.stl"],
    ["variant", "/output/playwright/revolved-variant.stl"],
    ["cone", "/output/playwright/cone.stl"],
    ["torus", "/output/playwright/torus.stl"],
    ["sphere", "/output/playwright/sphere.stl"],
    ["wavy", "/output/playwright/wavy.stl"],
  ];
  const results = [];
  for (const [name, file] of fixtures) {
    const start = Date.now();
    await page.goto(origin + "/web/tests/rust-engine.html?file=" + encodeURIComponent(file) + "&name=rust-" + name);
    const result = page.locator("#result");
    await result.filter({hasText: /"triangles"|ERROR|WORKER ERROR/}).waitFor({timeout: 180_000});
    const elapsed = (Date.now() - start) / 1000;
    const text = await result.innerText();
    const download = page.getByRole("link", {name: "Download STEP"});
    let saved = null;
    if (await download.isVisible()) {
      const [downloadFile] = await Promise.all([page.waitForEvent("download"), download.click()]);
      saved = "rust-" + name + ".step";
      await downloadFile.saveAs("output/playwright/" + saved);
    }
    results.push({name, elapsed, text, saved});
  }
  return results;
}
