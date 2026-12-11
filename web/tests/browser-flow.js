async (page) => {
  const origin = new URL(page.url()).origin;
  const unexpected = [];
  const results = [];
  await page.context().route("**/*", (route) => {
    const request = route.request();
    const url = new URL(request.url());
    if (url.origin === origin && request.method() === "GET") {
      return route.continue();
    }
    unexpected.push(request.method() + " " + request.url());
    return route.abort();
  });

  const status = page.getByRole("status");
  const download = page.getByRole("link", {name: "Download STEP"});
  const picker = page.getByLabel("Choose an STL file");
  const units = page.getByLabel("STL units");
  const dimensions = page.locator("#input-dimensions");
  const convert = page.getByRole("button", {name: "Convert to STEP"});
  const waitFor = (pattern) => status.filter({hasText: pattern}).waitFor({timeout: 90_000});

  async function saveStep(name, savedAs = name) {
    const [saved] = await Promise.all([page.waitForEvent("download"), download.click()]);
    if (saved.suggestedFilename() !== name) throw new Error("Unexpected filename: " + saved.suggestedFilename());
    await saved.saveAs("output/playwright/" + savedAs);
  }

  await page.goto(origin + "/web/");
  await page.getByRole("button", {name: "Try sample block"}).click();
  await waitFor(/Reconstructed CAD solid · six planar faces\. 40 × 30 × 20 mm overall/);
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

  await units.selectOption("25.4");
  await dimensions.filter({hasText: /508 × 381 × 1[,.]?016 mm/}).waitFor();
  if (await download.isVisible()) throw new Error("Stale STEP after changing units");
  await convert.click();
  await waitFor(/508 × 381 × 1[,.]?016 mm overall/);
  await saveStep("translated.step", "translated-inches.step");
  results.push("Inch input → " + await status.innerText());
  await units.selectOption("1");

  async function rejects(name, buffer, pattern) {
    const before = await status.innerText();
    await picker.setInputFiles({name, mimeType: "application/octet-stream", buffer});
    await convert.click();
    await page.waitForFunction(
      (previous) => document.querySelector("#status").textContent !== previous,
      before,
      {timeout: 90_000},
    );
    await waitFor(pattern);
    if (await download.isVisible()) throw new Error("Stale download after " + name);
    results.push(name + " → " + await status.innerText());
  }

  await rejects("truncated.stl", binary.subarray(0, -1), /construction failed|not STL/i);
  await rejects("malformed.stl", Buffer.from(ascii.replace("vertex 0 0 0", "vertex bad 0 0")),
    /construction failed|needs three/i);
  await rejects("block.obj", Buffer.from("v 0 0 0"), /Choose an STL file/);
  await rejects("large-ascii.stl", Buffer.alloc(2 * 1024 * 1024 + 1, " "), /construction failed|no facets/i);

  await picker.setInputFiles("web/samples/block.stl");
  await convert.click();
  await waitFor(/six planar faces\. 40 × 30 × 20 mm overall/);
  results.push("ASCII picker after errors → " + await status.innerText());

  await units.selectOption("10");
  await dimensions.filter({hasText: /400 × 300 × 200 mm/}).waitFor();
  await convert.click();
  await waitFor(/400 × 300 × 200 mm overall/);
  results.push("Centimeter input → " + await status.innerText());
  await page.getByRole("button", {name: "Try sample block"}).click();
  await waitFor(/six planar faces\. 40 × 30 × 20 mm overall/);
  if (unexpected.length) throw new Error("Unexpected browser requests: " + unexpected.join(", "));
  results.push("Only loopback GET requests observed.");
  return results;
}
