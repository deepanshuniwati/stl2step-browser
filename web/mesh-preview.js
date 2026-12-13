// A bounded Canvas 2D view lets users inspect an STL before converting,
// including in browsers without a WebGPU adapter.
const MAX_TRIANGLES = 2400;
const MAX_ASCII_PREVIEW_BYTES = 6 * 1024 * 1024;

function sampleTriangles(bytes) {
  const view = new DataView(bytes);
  const count = bytes.byteLength >= 84 ? view.getUint32(80, true) : 0;
  const vertices = [];
  if (count && 84 + count * 50 === bytes.byteLength) {
    const sampleCount = Math.min(count, MAX_TRIANGLES);
    for (let index = 0; index < sampleCount; index += 1) {
      const start = 96 + 50 * Math.floor(index * count / sampleCount);
      for (let offset = 0; offset < 36; offset += 4) {
        vertices.push(view.getFloat32(start + offset, true));
      }
    }
  } else if (bytes.byteLength <= MAX_ASCII_PREVIEW_BYTES) {
    const text = new TextDecoder().decode(bytes);
    const stride = Math.max(1, Math.ceil(bytes.byteLength / 360_000));
    let index = 0;
    for (const [, x, y, z] of text.matchAll(/(?:^|\n)[ \t]*vertex[ \t]+(\S+)[ \t]+(\S+)[ \t]+(\S+)/g)) {
      if (Math.floor(index / 3) % stride === 0) {
        vertices.push(Number(x), Number(y), Number(z));
      }
      index += 1;
      if (vertices.length === MAX_TRIANGLES * 9) break;
    }
  }
  vertices.length -= vertices.length % 9;
  if (!vertices.length || !vertices.every(Number.isFinite)) return null;

  const min = [Infinity, Infinity, Infinity];
  const max = [-Infinity, -Infinity, -Infinity];
  for (let index = 0; index < vertices.length; index += 1) {
    const axis = index % 3;
    min[axis] = Math.min(min[axis], vertices[index]);
    max[axis] = Math.max(max[axis], vertices[index]);
  }
  const span = Math.max(...max.map((value, axis) => value - min[axis]));
  if (!(span > 0) || !Number.isFinite(span)) return null;
  return Float32Array.from(vertices, (value, index) => {
    const axis = index % 3;
    return (value - (min[axis] + max[axis]) / 2) / span;
  });
}

const initialView = {azimuth: -0.48, tilt: 0.84, zoom: 1};

export function createMeshViewer(canvas) {
  const ctx = canvas.getContext("2d");
  if (!ctx) return {load: () => false, reset() {}, clear() {}, zoom() {}};
  let vertices;
  let view = {...initialView};
  let drag;
  let frame = 0;

  function draw() {
    const width = canvas.clientWidth;
    const height = canvas.clientHeight;
    if (!width || !height) return;
    const density = Math.min(window.devicePixelRatio || 1, 2);
    const pixelWidth = Math.round(width * density);
    const pixelHeight = Math.round(height * density);
    if (canvas.width !== pixelWidth || canvas.height !== pixelHeight) {
      canvas.width = pixelWidth;
      canvas.height = pixelHeight;
    }
    ctx.setTransform(density, 0, 0, density, 0, 0);
    ctx.clearRect(0, 0, width, height);
    if (!vertices) return;

    const ca = Math.cos(view.azimuth);
    const sa = Math.sin(view.azimuth);
    const ct = Math.cos(view.tilt);
    const st = Math.sin(view.tilt);
    const scale = Math.min(width, height) * .74 * view.zoom;
    const project = (x, y, z) => {
      const u = ca * x - sa * y;
      const v = sa * x + ca * y;
      return [u, ct * v + st * z, ct * z - st * v];
    };

    const faces = [];
    for (let start = 0; start < vertices.length; start += 9) {
      const a = project(vertices[start], vertices[start + 1], vertices[start + 2]);
      const b = project(vertices[start + 3], vertices[start + 4], vertices[start + 5]);
      const c = project(vertices[start + 6], vertices[start + 7], vertices[start + 8]);
      const ux = b[0] - a[0], uy = b[1] - a[1], uz = b[2] - a[2];
      const vx = c[0] - a[0], vy = c[1] - a[1], vz = c[2] - a[2];
      const nx = uy * vz - uz * vy, ny = uz * vx - ux * vz, nz = ux * vy - uy * vx;
      const length = Math.hypot(nx, ny, nz);
      if (length < 1e-12) continue;
      const light = .25 + .75 * Math.abs((-.36 * nx + .42 * ny + .83 * nz) / length);
      faces.push({a, b, c, light, depth: a[2] + b[2] + c[2]});
    }
    faces.sort((a, b) => a.depth - b.depth);

    ctx.lineJoin = "round";
    ctx.lineWidth = .62;
    for (const {a, b, c, light} of faces) {
      ctx.beginPath();
      ctx.moveTo(width / 2 + a[0] * scale, height * .48 - a[1] * scale);
      ctx.lineTo(width / 2 + b[0] * scale, height * .48 - b[1] * scale);
      ctx.lineTo(width / 2 + c[0] * scale, height * .48 - c[1] * scale);
      ctx.closePath();
      ctx.fillStyle = "rgb(" + Math.round(29 + light * 57) + " " +
        Math.round(48 + light * 81) + " " + Math.round(34 + light * 44) + ")";
      ctx.fill();
      ctx.strokeStyle = "#d2ff9c5c";
      ctx.stroke();
    }

    const axes = [
      [[1, 0, 0], "X", "#f5a993"],
      [[0, 1, 0], "Y", "#b6ed8d"],
      [[0, 0, 1], "Z", "#9cc7ed"],
    ];
    ctx.font = "10px monospace";
    ctx.lineWidth = 1.2;
    for (const [point, label, color] of axes) {
      const [x, y] = project(...point);
      ctx.beginPath();
      ctx.moveTo(36, height - 35);
      ctx.lineTo(36 + x * 16, height - 35 - y * 16);
      ctx.strokeStyle = color;
      ctx.stroke();
      ctx.fillStyle = color;
      ctx.fillText(label, 33 + x * 25, height - 32 - y * 25);
    }
  }

  function schedule() {
    if (frame) return;
    frame = requestAnimationFrame(() => {
      frame = 0;
      draw();
    });
  }

  function orbit(dx, dy) {
    view.azimuth += dx * .009;
    view.tilt = Math.max(-Math.PI / 2, Math.min(Math.PI / 2, view.tilt - dy * .009));
    schedule();
  }

  function zoom(factor) {
    view.zoom = Math.min(3.2, Math.max(.45, view.zoom * factor));
    schedule();
  }

  function reset() {
    view = {...initialView};
    schedule();
  }

  canvas.addEventListener("pointerdown", (event) => {
    if (!vertices || event.button !== 0) return;
    drag = {id: event.pointerId, x: event.clientX, y: event.clientY};
    canvas.setPointerCapture(drag.id);
  });
  canvas.addEventListener("pointermove", (event) => {
    if (drag?.id !== event.pointerId) return;
    orbit(event.clientX - drag.x, event.clientY - drag.y);
    drag.x = event.clientX;
    drag.y = event.clientY;
  });
  canvas.addEventListener("lostpointercapture", () => { drag = undefined; });
  canvas.addEventListener("wheel", (event) => {
    if (!vertices) return;
    event.preventDefault();
    zoom(Math.exp(-event.deltaY * .0015));
  }, {passive: false});
  canvas.addEventListener("keydown", (event) => {
    const movement = {ArrowLeft: [-12, 0], ArrowRight: [12, 0], ArrowUp: [0, -12], ArrowDown: [0, 12]};
    if (!vertices) return;
    if (Object.hasOwn(movement, event.key)) orbit(...movement[event.key]);
    else if (event.key === "+" || event.key === "=") zoom(1.15);
    else if (event.key === "-") zoom(1 / 1.15);
    else if (event.key === "Home") reset();
    else return;
    event.preventDefault();
  });
  new ResizeObserver(schedule).observe(canvas);

  return {
    load(bytes) {
      vertices = sampleTriangles(bytes);
      reset();
      return Boolean(vertices);
    },
    clear() {
      vertices = undefined;
      reset();
    },
    reset,
    zoom,
  };
}
