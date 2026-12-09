async (page) => {
  await page.goto("http://127.0.0.1:8765/web/");
  const engine = page.getByLabel("Conversion engine");
  if (await engine.isVisible()) await engine.selectOption("browser");
  const picker = page.getByLabel("Choose an STL file");
  const convert = page.getByRole("button", {name: "Convert to STEP"});
  const status = page.getByRole("status");
  const download = page.getByRole("link", {name: "Download STEP"});
  const results = [];

  for (const [input, name, kind] of [
    ["web/samples/block.stl", "block", "clean"],
    ["output/playwright/flanged-bushing.stl", "flanged-bushing", "clean"],
    ["tests/models/cad_plate_holes_coarse.stl", "cad_plate_holes_coarse", "coarse"],
  ]) {
    await picker.setInputFiles(input);
    await convert.click();
    await status.filter({hasText: /File checked/}).waitFor({timeout: 300_000});
    const report = await page.evaluate(() => window.meshMixLastResult?.report);
    const judge = report?.judge;
    if (!judge) throw new Error(`${name}: no judge: ${JSON.stringify(report)}`);
    if (judge.ok !== true) throw new Error(`${name}: judge failed: ${JSON.stringify(judge)}`);
    if (judge.mesh_kind !== kind) throw new Error(`${name}: ${judge.mesh_kind}, expected ${kind}`);
    if (!(judge.within2 >= 0.99)) throw new Error(`${name}: within2 ${judge.within2}`);
    const text = await status.innerText();
    if (!/File checked/.test(text)) throw new Error(`${name}: ${text}`);
    const [file] = await Promise.all([page.waitForEvent("download"), download.click()]);
    const saved = `browser-judge-${name}.step`;
    await file.saveAs(`output/playwright/${saved}`);
    results.push({name, text, saved, judge, method: report.method, fallback: report.fallback});
  }
  return results;
}
