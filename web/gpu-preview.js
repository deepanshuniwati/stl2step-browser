// WebGPU preview and preflight. The converter itself does not depend on this
// module: if WebGPU is missing or initialization fails, the page still
// converts STL files with the Rust/WASM engine.

let preview;
let canvas;
let panel;
let status;
let stats;
let frame = 0;

function setStatus(message, failed = false) {
  if (!status) return;
  status.textContent = message;
  status.classList.toggle("error", failed);
}

function scheduleRender() {
  if (!preview || frame) return;
  frame = requestAnimationFrame(() => {
    frame = 0;
    try {
      preview.render();
    } catch (error) {
      setStatus(`GPU preview: ${error.message || error}`, true);
    }
  });
}

function resize() {
  if (!preview || !canvas) return;
  const ratio = Math.min(2, window.devicePixelRatio || 1);
  const width = Math.max(1, Math.round(canvas.clientWidth * ratio));
  const height = Math.max(1, Math.round(canvas.clientHeight * ratio));
  try {
    preview.resize(width, height);
  } catch (error) {
    setStatus(`GPU preview: ${error.message || error}`, true);
  }
}

function bindControls() {
  let dragging = false;
  let lastX = 0;
  let lastY = 0;
  canvas.addEventListener("pointerdown", (event) => {
    dragging = true;
    lastX = event.clientX;
    lastY = event.clientY;
    canvas.setPointerCapture(event.pointerId);
  });
  canvas.addEventListener("pointermove", (event) => {
    if (!dragging || !preview) return;
    const dx = event.clientX - lastX;
    const dy = event.clientY - lastY;
    lastX = event.clientX;
    lastY = event.clientY;
    try {
      preview.orbit(dx, dy, 0);
    } catch (error) {
      setStatus(`GPU preview: ${error.message || error}`, true);
    }
  });
  const stop = (event) => {
    dragging = false;
    if (event.pointerId !== undefined && canvas.hasPointerCapture(event.pointerId)) {
      canvas.releasePointerCapture(event.pointerId);
    }
  };
  canvas.addEventListener("pointerup", stop);
  canvas.addEventListener("pointercancel", stop);
  canvas.addEventListener("wheel", (event) => {
    if (!preview) return;
    event.preventDefault();
    try {
      preview.orbit(0, 0, event.deltaY);
    } catch (error) {
      setStatus(`GPU preview: ${error.message || error}`, true);
    }
  }, {passive: false});
  canvas.addEventListener("keydown", (event) => {
    if (!preview) return;
    const controls = {
      ArrowLeft: [-12, 0, 0], ArrowRight: [12, 0, 0],
      ArrowUp: [0, -12, 0], ArrowDown: [0, 12, 0],
      "+": [0, 0, -100], "=": [0, 0, -100], "-": [0, 0, 100],
    };
    if (!Object.hasOwn(controls, event.key) && event.key !== "Home") return;
    event.preventDefault();
    try {
      if (event.key === "Home") preview.reset_view();
      else preview.orbit(...controls[event.key]);
    } catch (error) {
      setStatus("GPU preview: " + (error.message || error), true);
    }
  });
  document.querySelector("#preview-reset")?.addEventListener("click", () => {
    try {
      preview?.reset_view();
    } catch (error) {
      setStatus(`GPU preview: ${error.message || error}`, true);
    }
  });
  new ResizeObserver(resize).observe(canvas);
}

export async function setupGpuPreview() {
  canvas = document.querySelector("#preview");
  panel = document.querySelector("#preview-panel");
  status = document.querySelector("#gpu-status");
  stats = document.querySelector("#gpu-stats");
  if (!canvas || !panel || !status) return null;
  if (!navigator.gpu) {
    panel.classList.add("unavailable");
    setStatus("WebGPU is not available · Interactive preview still works");
    return null;
  }
  setStatus("Starting WebGPU…");
  try {
    const {default: init, create_preview} = await import("./gpu-engine/mesh_mix_gpu.js?v=37");
    await init({module_or_path: new URL("./gpu-engine/mesh_mix_gpu_bg.wasm?v=37", import.meta.url)});
    const ratio = Math.min(2, window.devicePixelRatio || 1);
    canvas.width = Math.max(1, Math.round(canvas.clientWidth * ratio));
    canvas.height = Math.max(1, Math.round(canvas.clientHeight * ratio));
    preview = await create_preview(canvas);
    setStatus(`GPU: WebGPU · ${preview.adapter || "browser GPU"}`);
    bindControls();
    resize();
    scheduleRender();
    return {
      load(bytes, name, scale = 1, isCurrent = () => true) {
        if (!preview) return null;
        try {
          setStatus(`GPU: loading ${name || "mesh"}…`);
          const info = JSON.parse(preview.upload_stl(new Uint8Array(bytes)));
          if (stats) stats.textContent = `${info.triangles.toLocaleString()} triangles uploaded to the GPU. Running preflight…`;
          Promise.resolve().then(() => preview.analyze()).then(JSON.parse).then((analysis) => {
            if (!isCurrent()) return;
            if (stats) stats.textContent =
              `GPU preflight: ${analysis.triangles.toLocaleString()} triangles · ` +
              `${analysis.degenerate.toLocaleString()} degenerate · ` +
              `${(Math.abs(analysis.volume) * scale ** 3).toFixed(3)} mm³ mesh volume · ` +
              `${(analysis.area * scale ** 2).toFixed(1)} mm² surface` +
              `${analysis.hint ? ` · ${analysis.hint.kind} hint` : ""}.`;
            setStatus(`GPU: WebGPU · ${analysis.adapter || preview.adapter || "browser GPU"}`);
          }).catch((error) => {
            if (!isCurrent()) return;
            if (stats) stats.textContent = "";
            setStatus(`GPU: preflight failed (${error.message || error}). Preview or conversion can continue.`, true);
          });
          return info;
        } catch (error) {
          if (stats) stats.textContent = "";
          setStatus(`GPU: preflight failed (${error.message || error}). Preview or conversion can continue.`, true);
          return null;
        }
      },
      async analyze() {
        if (!preview) return null;
        return JSON.parse(await preview.analyze());
      },
      zoom(inward) {
        preview?.orbit(0, 0, inward ? -100 : 100);
      },
      resize,
    };
  } catch (error) {
    panel.classList.add("unavailable");
    setStatus(`GPU: preview unavailable (${error.message || error}). Conversion still works.`, true);
    return null;
  }
}
