async (page) => {
  const origin = new URL(page.url()).origin;
  await page.addInitScript(() => {
    Object.defineProperty(Navigator.prototype, "gpu", {configurable: true, get: () => undefined});
  });
  const initialSize = page.viewportSize();
  const canvas = page.locator("#mesh-preview");
  const caption = page.locator("#preview-caption");
  const status = page.getByRole("status");
  const download = page.getByRole("link", {name: "Download STEP"});

  try {
    await page.setViewportSize({width: 390, height: 844});
    await page.goto(origin + "/web/");
    await caption.filter({hasText: "Flanged bushing"}).waitFor();
    await page.waitForFunction(() => {
      const canvas = document.querySelector("#mesh-preview");
      const pixels = canvas.getContext("2d").getImageData(0, 0, canvas.width, canvas.height).data;
      return pixels.some((byte, index) => index % 4 === 3 && byte > 0);
    });

    const before = await canvas.evaluate((element) => element.toDataURL());
    await canvas.focus();
    await page.keyboard.press("ArrowRight");
    await page.waitForFunction((source) => document.querySelector("#mesh-preview").toDataURL() !== source, before);

    const rotated = await canvas.evaluate((element) => element.toDataURL());
    await page.getByRole("button", {name: "Zoom in"}).click();
    await page.waitForFunction((source) => document.querySelector("#mesh-preview").toDataURL() !== source, rotated);

    const dropWasAccepted = await page.evaluate(async () => {
      const file = await (await fetch("./samples/block.stl")).blob();
      const dataTransfer = new DataTransfer();
      dataTransfer.items.add(new File([file], "dragged-block.stl", {type: "model/stl"}));
      const zone = document.querySelector("#dropzone");
      const allowed = !zone.dispatchEvent(new DragEvent("dragover", {bubbles: true, cancelable: true, dataTransfer}));
      zone.dispatchEvent(new DragEvent("drop", {bubbles: true, cancelable: true, dataTransfer}));
      return allowed;
    });
    if (!dropWasAccepted) throw new Error("Drop zone did not prevent the browser opening the file");
    await page.locator("#selected-file").filter({hasText: "dragged-block.stl"}).waitFor();
    await caption.filter({hasText: "Input mesh"}).waitFor();
    await page.locator("#input-dimensions").filter({hasText: /40 × 30 × 20 mm/}).waitFor();

    const pageWidth = await page.evaluate(() => document.documentElement.scrollWidth);
    if (pageWidth > 390) throw new Error("Horizontal overflow at 390 px: " + pageWidth);
    await page.getByRole("button", {name: "Convert to STEP"}).click();
    await status.filter({hasText: "Reconstructed CAD solid"}).waitFor({timeout: 90_000});
    const [file] = await Promise.all([page.waitForEvent("download"), download.click()]);
    if (file.suggestedFilename() !== "dragged-block.step") throw new Error(file.suggestedFilename());

    await page.getByRole("button", {name: "Try sample flange"}).click();
    await status.filter({hasText: /6 CAD faces/}).waitFor({timeout: 90_000});
    await caption.filter({hasText: "Flanged bushing"}).waitFor();
    await page.getByLabel("STL units").selectOption("10");
    await page.locator("#input-dimensions").filter({hasText: /339[.,]92392 × 339[.,]96197 × 120 mm/}).waitFor();
    if (await download.isVisible()) throw new Error("Sample download was retained after changing units");
    if (!await page.getByRole("button", {name: "Convert to STEP"}).isEnabled()) {
      throw new Error("The selected sample cannot be converted again");
    }
    return "Mobile layout, pre-conversion preview, keyboard orbit, drag and drop, flange sample, and STEP download passed.";
  } finally {
    if (initialSize) await page.setViewportSize(initialSize);
  }
}
