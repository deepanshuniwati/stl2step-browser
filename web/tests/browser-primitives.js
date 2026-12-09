async (page) => {
  await page.goto("http://127.0.0.1:8765/web/");
  const engine = page.getByLabel("Conversion engine");
  if (await engine.isVisible()) await engine.selectOption("browser");
  const picker = page.getByLabel("Choose an STL file");
  const convert = page.getByRole("button", {name: "Convert to STEP"});
  const status = page.getByRole("status");
  const download = page.getByRole("link", {name: "Download STEP"});
  const results = [];

  const bases = ["box-primitive", "cylinder-primitive", "cone-primitive", "torus-primitive"];
  for (const base of bases) {
    const kind = base.split("-")[0];
    for (const name of [base, `${base}-rotated`]) {
      await picker.setInputFiles(`output/playwright/${name}.stl`);
      await convert.click();
      await status.filter({hasText: new RegExp(`${kind} fast path`)}).waitFor({timeout: 120_000});
      const report = await page.evaluate(() => window.meshMixLastResult?.report);
      if (report?.fast_path !== kind) throw new Error(`${name}: ${JSON.stringify(report)}`);
      if (report.closed !== true || report.step_solids !== 1) throw new Error(`${name}: not a solid`);
      const [file] = await Promise.all([page.waitForEvent("download"), download.click()]);
      const saved = `browser-${name}.step`;
      await file.saveAs(`output/playwright/${saved}`);
      results.push({name, kind, text: await status.innerText(), saved, report});
    }
  }
  return results;
}
