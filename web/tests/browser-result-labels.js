async (page) => {
  const origin = new URL(page.url()).origin;
  const status = page.getByRole("status");
  const download = page.getByRole("link", {name: "Download STEP"});
  const cases = [
    {method: "faceted", fallback: "faceted", ok: true, label: "Faceted STEP", warning: false},
    {
      method: "faceted",
      fallback: "faceted",
      ok: true,
      simplified: true,
      triangles: 1046556,
      simplified_triangles: 12000,
      decimation_error: 0.0397,
      label: "Faceted STEP",
      warning: false,
      simplifiedNote: true,
    },
    {
      method: "faceted",
      ok: true,
      simplified: true,
      simplified_triangles: 16000,
      decimation_error: 0.05,
      decimation_budget: 0.03,
      label: "STEP exported with warnings",
      warning: true,
      budgetWarning: true,
    },
    {method: "cad", ok: false, label: "STEP exported with warnings", warning: true},
    {method: "faceted", fallback: "faceted", ok: false, label: "STEP exported with warnings", warning: true},
  ];

  for (const item of cases) {
    // Inject worker reports to exercise uncommon outcomes without relying on a
    // particular STL to fail a future version of the geometry engine.
    const serveReport = (route) => route.fulfill({
      contentType: "application/javascript",
      body: "self.onmessage = ({data}) => self.postMessage(" + JSON.stringify({
        type: "result",
        step: "test",
        report: JSON.stringify({
          ...item,
          faces: 12,
          planes: 12,
          closed: true,
          step_solids: 1,
          spans: [40, 30, 20],
          volume: 24000,
          judge: {ok: item.ok, within2: 1, tolerance: 0.01, summary: "Fidelity check failed."},
        }),
      }) + ");",
    });
    await page.route("**/rust-worker.js?*", serveReport);
    try {
      await page.goto(origin + "/web/");
      await page.getByRole("button", {name: "Try sample block"}).click();
      await status.filter({hasText: item.label}).waitFor();
      await download.waitFor();
      if (item.warning !== await page.locator("#status.error").isVisible()) {
        throw new Error("Incorrect warning state: " + await status.innerText());
      }
      if (item.method === "faceted" && !(await status.innerText()).includes("uses planar facets")) {
        throw new Error("Faceted result did not describe its geometry");
      }
      if (item.budgetWarning && !(await status.innerText()).includes("did not meet its error budget")) {
        throw new Error("Faceted result did not explain the error budget warning");
      }
      if (item.simplifiedNote && !(await status.innerText()).includes("simplified to 12,000 triangles")) {
        throw new Error("Simplified faceted result did not describe the decimation");
      }
    } finally {
      await page.unroute("**/rust-worker.js?*", serveReport);
    }
  }
  return "Faceted, fidelity-warning, and faceted-warning result states passed.";
}
