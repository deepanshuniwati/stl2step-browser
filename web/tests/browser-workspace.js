async (page) => {
  const origin = new URL(page.url()).origin;
  const canvasOnly = await page.addInitScript(() => {
    Object.defineProperty(Navigator.prototype, "gpu", {configurable: true, get: () => undefined});
    const fillText = CanvasRenderingContext2D.prototype.fillText;
    CanvasRenderingContext2D.prototype.fillText = function (text, x, y, ...rest) {
      if (this.canvas.id === "mesh-preview" && text === "Z") window.previewAxisY = y - this.canvas.clientHeight;
      return fillText.call(this, text, x, y, ...rest);
    };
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

    await canvas.scrollIntoViewIfNeeded();
    const {x, y, width, height} = await canvas.boundingBox();
    const axisBeforeDrag = await page.evaluate(() => window.previewAxisY);
    await page.mouse.move(x + width / 2, y + height / 2);
    await page.mouse.down();
    await page.mouse.move(x + width / 2, y + height / 2 + 24);
    await page.mouse.up();
    await page.waitForFunction((before) => window.previewAxisY !== before, axisBeforeDrag);
    const axisAfterDrag = await page.evaluate(() => window.previewAxisY);
    if (axisAfterDrag <= axisBeforeDrag) throw new Error("Dragging down moved the front-facing Z axis upward");
    await canvas.focus();
    await page.keyboard.press("ArrowUp");
    await page.waitForFunction((before) => window.previewAxisY < before, axisAfterDrag);

    const before = await canvas.evaluate((element) => element.toDataURL());
    await canvas.focus();
    await page.keyboard.press("ArrowRight");
    await page.waitForFunction((source) => document.querySelector("#mesh-preview").toDataURL() !== source, before);

    const rotated = await canvas.evaluate((element) => element.toDataURL());
    await page.getByRole("button", {name: "Zoom in"}).click();
    await page.waitForFunction((source) => document.querySelector("#mesh-preview").toDataURL() !== source, rotated);

    const picture = () => canvas.evaluate(async (element) => {
      await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      return element.toDataURL();
    });
    await page.getByRole("button", {name: "Reset view"}).click();
    await page.getByRole("button", {name: "Top", exact: true}).click();
    const top = await picture();
    await page.getByRole("button", {name: "Front", exact: true}).click();
    const front = await picture();
    if (top === front) throw new Error("Camera preset did not change the view");
    await page.getByRole("button", {name: "Edges", exact: true}).click();
    const smooth = await picture();
    if (front === smooth) throw new Error("Edge toggle did not change the view");
    await canvas.press("Shift+ArrowRight");
    const panned = await picture();
    if (smooth === panned) throw new Error("Shift + arrow did not pan the view");
    await page.getByRole("button", {name: "Expand preview"}).click();
    await page.getByRole("dialog").waitFor();
    if ((await canvas.boundingBox()).height <= height) throw new Error("Preview did not expand");
    await page.keyboard.press("Escape");
    await page.getByRole("dialog").waitFor({state: "hidden"});
    if (panned !== await picture()) throw new Error("Camera changed when leaving the expanded preview");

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
    await page.getByRole("button", {name: "Result", exact: true}).click();
    await caption.filter({hasText: "STEP result"}).waitFor();
    if (await page.evaluate(() => document.documentElement.scrollWidth) > 390) {
      throw new Error("Result controls overflow at 390 px");
    }
    await page.getByLabel("STL units").selectOption("10");
    await page.locator("#input-dimensions").filter({hasText: /339[.,]92392 × 339[.,]96197 × 120 mm/}).waitFor();
    if (await download.isVisible()) throw new Error("Sample download was retained after changing units");
    if (!await page.getByRole("button", {name: "Convert to STEP"}).isEnabled()) {
      throw new Error("The selected sample cannot be converted again");
    }
    await page.getByRole("button", {name: "Remove file"}).click();
    await page.locator("#drop-title").waitFor();
    if (await page.locator("#convert").isEnabled() || await download.isVisible()) {
      throw new Error("Removing the mesh retained a conversion action");
    }
    return "Mobile layout, input and result previews, keyboard orbit, drag and drop, flange sample, and STEP download passed.";
  } finally {
    await canvasOnly.dispose();
    if (initialSize) await page.setViewportSize(initialSize);
  }
}
