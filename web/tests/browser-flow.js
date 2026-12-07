async (page) => {
  const origin = "http://127.0.0.1:8765";
  const unexpected = [];
  const results = [];
  await page.context().route("**/*", (route) => {
    const request = route.request();
    const url = new URL(request.url());
    if (url.origin === origin && request.method() === "GET" && url.pathname !== "/api/convert") {
      return route.continue();
    }
    unexpected.push(request.method() + " " + request.url());
    return route.abort();
  });

  const status = page.getByRole("status");
  const download = page.getByRole("link", {name: "Download STEP"});
  const picker = page.getByLabel("Choose an STL file");
  const convert = page.getByRole("button", {name: "Convert to STEP"});
  const waitFor = (pattern) => status.filter({hasText: pattern}).waitFor({timeout: 90_000});

  async function saveStep(name) {
    const [saved] = await Promise.all([page.waitForEvent("download"), download.click()]);
    if (saved.suggestedFilename() !== name) throw new Error("Unexpected filename: " + saved.suggestedFilename());
    await saved.saveAs("output/playwright/" + name);
  }

  await page.goto(origin + "/web/smoke.html");
  await waitFor(/PASS: Python 3\.14\.2, OCP 8\.0\.1\.1, STEP write\/read, one valid solid/);
  results.push(await status.innerText());

  const [capability] = await Promise.all([
    page.waitForResponse((response) => response.url() === origin + "/api/engine"),
    page.goto(origin + "/web/"),
  ]);
  if (capability.ok() && (await capability.json()).desktop === true) {
    await page.getByLabel("Conversion engine").selectOption("browser");
  }
  await page.getByRole("button", {name: "Try sample block"}).click();
  await waitFor(/six planar faces\. 40 × 30 × 20 mm overall/);
  await saveStep("block.step");
  results.push("Sample → " + await status.innerText());

  const ascii = await (await page.request.get(origin + "/web/samples/block.stl")).text();
  const vertices = [...ascii.matchAll(/vertex (\d+) (\d+) (\d+)/g)];
  if (vertices.length !== 36) throw new Error("Unexpected fixture size");
  // A translated block with different XYZ spans, encoded as binary STL.
  const binary = Buffer.alloc(84 + 12 * 50);
  binary.writeUInt32LE(12, 80);
  for (const [index, [, x, y, z]] of vertices.entries()) {
    const offset = 84 + Math.floor(index / 3) * 50 + 12 + (index % 3) * 12;
    binary.writeFloatLE(Number(x) / 2 + 3, offset);
    binary.writeFloatLE(Number(y) / 2 - 5, offset + 4);
    binary.writeFloatLE(Number(z) * 2 + 7, offset + 8);
  }
  await picker.setInputFiles({name: "translated.stl", mimeType: "model/stl", buffer: binary});
  await convert.click();
  await waitFor(/six planar faces\. 20 × 15 × 40 mm overall/);
  await saveStep("translated.step");
  results.push("Binary picker → " + await status.innerText());

  async function rejects(name, buffer, pattern) {
    await picker.setInputFiles({name, mimeType: "application/octet-stream", buffer});
    await convert.click();
    await waitFor(pattern);
    if (await download.isVisible()) throw new Error("Stale download after " + name);
    results.push(name + " → " + await status.innerText());
  }

  await rejects("truncated.stl", binary.subarray(0, -1), /Malformed STL/);
  await rejects("malformed.stl", Buffer.from(ascii.replace("vertex 0 0 0", "vertex bad 0 0")),
    /numbers in this text STL/);
  const open = ascii.replace(/ facet normal[\s\S]*? endfacet\r?\n/, "");
  await rejects("open.stl", Buffer.from(open), /closed manifold STL/);
  await rejects("block.obj", Buffer.from("v 0 0 0"), /Choose an STL file/);
  const octahedron = ["solid octahedron"];
  for (const x of [-1, 1]) {
    for (const y of [-1, 1]) {
      for (const z of [-1, 1]) {
        const points = [[x, 0, 0], [0, y, 0], [0, 0, z]].map((p) => "vertex " + p.join(" "));
        if (x * y * z < 0) points.reverse();
        octahedron.push("facet normal 0 0 0", "outer loop", ...points, "endloop", "endfacet");
      }
    }
  }
  octahedron.push("endsolid octahedron");
  await rejects("octahedron.stl", Buffer.from(octahedron.join("\n")),
    /six planar faces|solids of revolution/);
  await rejects("large-ascii.stl", Buffer.alloc(2 * 1024 * 1024 + 1, " "), /export a complete binary STL/);

  await picker.setInputFiles("web/samples/block.stl");
  await convert.click();
  await waitFor(/six planar faces\. 40 × 30 × 20 mm overall/);
  results.push("ASCII picker after errors → " + await status.innerText());
  if (unexpected.length) throw new Error("Unexpected browser requests: " + unexpected.join(", "));
  results.push("Only loopback GET requests observed.");
  return results;
}
