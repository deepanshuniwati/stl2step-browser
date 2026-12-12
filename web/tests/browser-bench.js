// Phase 5 baseline benchmark. Run with the browser server on 127.0.0.1:8765:
//   playwright-cli -s=bench open http://127.0.0.1:8765/web/ --browser=chrome
//   playwright-cli -s=bench run-code --filename web/tests/browser-bench.js
//
// The probe page returns the engine report directly, including stage timings.
// Each fixture starts from a fresh page, so `elapsed` includes Wasm startup;
// `report.timings.total_ms` is conversion time only.
async (page) => {
  const app = new URL(page.url());
  const origin = app.origin;
  if (app.searchParams.has("scan")) {
    // Use the normal UI and its actual conversion deadline for owner-provided scans.
    const filename = app.searchParams.get("scan") || "scan-382k.stl";
    if (!/^[a-z0-9_. -]+\.stl$/i.test(filename)) throw new Error("Use an STL filename in output/playwright.");
    await page.goto(origin + "/web/");
    await page.getByLabel("Choose an STL file").setInputFiles("output/playwright/" + filename);
    const start = Date.now();
    await page.getByRole("button", {name: "Convert to STEP"}).click();
    const status = page.locator("#status");
    const link = page.getByRole("link", {name: "Download STEP"});
    await status.filter({has: page.locator("strong")}).or(page.locator("#status.error"))
      .waitFor({timeout: 1_260_000});
    const result = await page.evaluate(() => window.meshMixLastResult);
    return {
      name: filename,
      elapsed: (Date.now() - start) / 1000,
      exported: await link.isVisible(),
      message: await status.innerText(),
      // Wasm linear memory grows monotonically in a fresh worker. The value
      // is allocated capacity on completion, excluding non-Wasm browser memory.
      wasmMemoryBytes: result?.wasmMemoryBytes ?? null,
      report: result?.report ?? null,
    };
  }
  const fixtures = [
    ["block", "/web/samples/block.stl"],
    ["dense-block", "/output/playwright/dense-block.stl"],
    ["flanged-bushing", "/output/playwright/flanged-bushing.stl"],
    ["cone", "/output/playwright/cone.stl"],
    ["torus", "/output/playwright/torus.stl"],
    ["sphere", "/output/playwright/sphere.stl"],
    ["wavy", "/output/playwright/wavy.stl"],
    ["bracket", "/tests/models/cad_bracket_fillets.stl"],
    ["cam", "/tests/models/cad_cam_fillet.stl"],
    ["tube", "/tests/models/cad_tube_fillet.stl"],
    ["bevel", "/tests/models/cad_bevel_gear.stl"],
    ["plate-holes", "/tests/models/cad_plate_holes.stl"],
    ["mixed-boolean", "/tests/models/cad_mixed_boolean.stl"],
  ];

  const results = [];
  for (const [name, file] of fixtures) {
    const start = Date.now();
    await page.goto(
      origin + "/web/tests/rust-engine.html?file=" + encodeURIComponent(file) + "&name=bench-" + name,
    );
    await page.waitForFunction(
      () => window.rustReport || /^(ERROR|WORKER ERROR)/.test(document.querySelector("#result")?.textContent || ""),
      null,
      {timeout: 300_000},
    );
    const elapsed = (Date.now() - start) / 1000;
    const raw = await page.evaluate(() => window.rustReport || null);
    if (!raw) {
      const text = await page.locator("#result").innerText();
      throw new Error(name + ": " + text);
    }
    const report = typeof raw === "string" ? JSON.parse(raw) : raw;
    results.push({
      name,
      file,
      elapsed,
      faces: report.faces,
      volume: report.volume,
      triangles: report.triangles,
      method: report.method,
      timings: report.timings,
      judge: report.judge
        ? {
            ok: report.judge.ok,
            within2: report.judge.within2,
            certainty: report.judge.certainty,
            mesh_kind: report.judge.mesh_kind,
          }
        : null,
    });
    console.log(
      name,
      "elapsed=" + elapsed.toFixed(2),
      "total=" + String(report.timings?.total_ms?.toFixed(1)),
      "recognize=" + String(report.timings?.recognize_ms?.toFixed(1)),
      "faces=" + String(report.faces),
    );
  }
  return results;
}
