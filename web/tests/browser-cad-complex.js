async (page) => {
  // Phase 4 browser acceptance: a few fast complex CAD parts. Each required
  // case must convert through the CAD path (not the exact-facet fallback),
  // pass the Rust judge, download its STEP for OCP, and stay at or below the
  // native face count. The tapered boss uses the exact loft fast path.
  // Use the page the CLI already opened, so a worktree can serve on another
  // port when 8765 is occupied; fall back to the documented port.
  const current = page.url();
  const origin = /^https?:/.test(current)
    ? new URL(current).origin
    : "http://127.0.0.1:8765";
  const unexpected = [];
  const seen = new Set();
  await page.context().route("**/*", (route) => {
    const request = route.request();
    const url = new URL(request.url());
    if (url.origin === origin && request.method() === "GET" && url.pathname !== "/api/convert") {
      seen.add(url.pathname);
      return route.continue();
    }
    unexpected.push(request.method() + " " + request.url());
    return route.abort();
  });

  await page.goto(origin + "/web/");
  const engine = page.getByLabel("Conversion engine");
  if (await engine.isVisible()) await engine.selectOption("browser");
  const picker = page.getByLabel("Choose an STL file");
  const convert = page.getByRole("button", {name: "Convert to STEP"});
  const status = page.getByRole("status");
  const download = page.getByRole("link", {name: "Download STEP"});
  const results = [];

  // Native face counts, except the bevel gear where native times out and the
  // cam where the exact four-face construction is the verified target.
  const required = [
    {name: "cad_gear", faces: 75},
    {name: "cad_plate_holes", faces: 13},
    {name: "cad_mixed_boolean", faces: 10},
    {name: "cad_cross_holes_chamfer", faces: 29},
    {name: "cad_tapered_boss", faces: 11},
    {name: "cad_bracket_fillets", faces: 44},
    {name: "cad_bevel_gear", faces: 12},
    {name: "cad_tube_fillet", faces: 13},
    {name: "cad_cam_fillet", faces: 4},
  ];

  async function convertOne(item, optional = false) {
    await page.evaluate(() => { window.meshMixLastResult = null; });
    await picker.setInputFiles(`tests/models/${item.name}.stl`);
    const start = Date.now();
    await convert.click();
    await page.waitForFunction(
      () => window.meshMixLastResult?.report,
      null,
      {timeout: 300_000},
    );
    const elapsed = (Date.now() - start) / 1000;
    const info = await page.evaluate(() => ({
      mode: window.meshMixLastResult?.mode,
      report: window.meshMixLastResult?.report,
    }));
    const report = info.report;
    const text = await status.innerText();
    if (!report) throw new Error(`${item.name}: no conversion report`);
    if (info.mode !== "rust") throw new Error(`${item.name}: mode ${info.mode}, expected rust`);

    const stepName = `browser-cad-${item.name}.step`;
    const [file] = await Promise.all([
      page.waitForEvent("download", {timeout: 300_000}),
      download.click(),
    ]);
    await file.saveAs(`output/playwright/${stepName}`);

    const result = {
      name: item.name,
      elapsed,
      step: stepName,
      status: text,
      mode: info.mode,
      fast_path: report.fast_path ?? null,
      method: report.method ?? null,
      fallback: report.fallback ?? null,
      faces: report.faces,
      planes: report.planes,
      cylinders: report.cylinders,
      cones: report.cones,
      spheres: report.spheres,
      tori: report.tori,
      freeform_faces: report.freeform_faces,
      volume: report.volume,
      closed: report.closed,
      step_solids: report.step_solids,
      judge: report.judge,
    };

    if (optional && report.faces > item.optionalMaxFaces) {
      result.skipped = `no loft fast path yet: ${report.faces} faces > ${item.optionalMaxFaces}`;
      results.push(result);
      return result;
    }
    if (!["cad", "blend"].includes(report.method)) {
      throw new Error(`${item.name}: method ${report.method} (fallback ${report.fallback})`);
    }
    if (report.judge?.fit_ok !== true) {
      throw new Error(`${item.name}: judge fit_ok is not true: ${JSON.stringify(report.judge)}`);
    }
    if (report.judge?.ok !== true) {
      throw new Error(`${item.name}: judge ok is not true: ${JSON.stringify(report.judge)}`);
    }
    if (report.closed !== true || report.step_solids !== 1) {
      throw new Error(`${item.name}: not one closed solid`);
    }
    if (typeof report.faces !== "number") {
      throw new Error(`${item.name}: no face count`);
    }
    if (report.faces > item.faces) {
      throw new Error(`${item.name}: ${report.faces} faces, native ${item.faces}`);
    }
    results.push(result);
    return result;
  }

  for (const item of required) await convertOne(item);

  if (unexpected.length) {
    throw new Error("Unexpected browser requests: " + unexpected.join(", "));
  }

  const summary = {
    origin,
    models: results,
    required: required.map((item) => item.name),
    requests: [...seen].sort(),
  };
  // Save the machine-readable browser summary next to the STEP files.
  const [jsonFile] = await Promise.all([
    page.waitForEvent("download", {timeout: 300_000}),
    page.evaluate((text) => {
      const anchor = document.createElement("a");
      anchor.href = URL.createObjectURL(new Blob([text], {type: "application/json"}));
      anchor.download = "phase4-browser-cases.json";
      document.body.appendChild(anchor);
      anchor.click();
      anchor.remove();
    }, JSON.stringify(summary, null, 2)),
  ]);
  await jsonFile.saveAs("output/playwright/phase4-browser-cases.json");
  return summary;
}
