async (page) => {
  await page.goto("http://127.0.0.1:8765/web/");
  await page.getByLabel("Choose an STL file").setInputFiles("output/playwright/wavy.stl");
  const status = page.getByRole("status");
  const start = Date.now();
  await page.getByRole("button", {name: "Convert to STEP"}).click();
  await status.filter({hasText: /File checked/}).waitFor({timeout: 300_000});
  const elapsed = (Date.now() - start) / 1000;
  const report = await page.evaluate(() => window.meshMixLastResult?.report);
  if (report?.judge?.ok !== true) throw new Error(JSON.stringify(report?.judge));
  if (report.judge.within2 < 0.99) throw new Error(`within2 ${report.judge.within2}`);
  if (report.judge.mesh_kind !== "clean") throw new Error(report.judge.mesh_kind);
  if (report.fast_path !== "spline_revolution" || report.faces !== 4 || report.planes !== 2 ||
      report.cylinders !== 1 || report.freeform_faces !== 1 || report.step_solids !== 1) {
    throw new Error(`Expected the four-face spline revolution: ${JSON.stringify(report)}`);
  }
  if (!(await status.innerText()).includes("fitted spline revolution")) {
    throw new Error("The result should identify the fitted surface.");
  }
  const [file] = await Promise.all([
    page.waitForEvent("download"),
    page.getByRole("link", {name: "Download STEP"}).click(),
  ]);
  await file.saveAs("output/playwright/browser-judge-wavy.step");
  return {elapsed, text: await status.innerText(), judge: report.judge, timings: report.timings};
}
