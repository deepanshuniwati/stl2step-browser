async (page) => {
  const origin = "http://127.0.0.1:8765";
  await page.goto(origin + "/web/");
  const engine = page.getByLabel("Conversion engine");
  if (await engine.isVisible()) await engine.selectOption("browser");
  const picker = page.getByLabel("Choose an STL file");
  const convert = page.getByRole("button", {name: "Convert to STEP"});
  const status = page.getByRole("status");
  const download = page.getByRole("link", {name: "Download STEP"});
  const results = [];

  async function convertOne(name, expected) {
    const before = await status.innerText();
    await picker.setInputFiles("output/playwright/" + name + ".stl");
    await convert.click();
    await page.waitForFunction(
      (previous) => document.querySelector("#status").textContent !== previous,
      before,
      {timeout: 120_000},
    );
    await status.filter({hasText: expected}).waitFor({timeout: 120_000});
    const text = await status.innerText();
    if (name === "open" && !/Repaired: 1 hole filled/.test(text)) {
      throw new Error("The open block was not reported as repaired: " + text);
    }
    if (name === "selfint" && !/crossing\(s\) resolved/.test(text)) {
      throw new Error("The crossings were not reported: " + text);
    }
    const [file] = await Promise.all([page.waitForEvent("download"), download.click()]);
    const saved = "browser-" + name + ".step";
    await file.saveAs("output/playwright/" + saved);
    results.push({name, text, saved, report: await page.evaluate(() => window.meshMixLastResult?.report)});
  }

  await convertOne("open", /six planar faces/);
  await convertOne("duplicate", /six planar faces/);
  await convertOne("degenerate", /six planar faces/);
  await convertOne("selfint", /12 CAD faces \(12 planes\)/);
  return results;
}
