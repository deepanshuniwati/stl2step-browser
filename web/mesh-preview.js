// A bounded Canvas 2D view lets users inspect an STL before converting,
// including in browsers without a WebGPU adapter.
const MAX_TRIANGLES = 2400;
const MAX_POINTS = 24000;
const MAX_ASCII_PREVIEW_BYTES = 6 * 1024 * 1024;

export function sampleTriangles(bytes) {
  const view = new DataView(bytes);
  const count = bytes.byteLength >= 84 ? view.getUint32(80, true) : 0;
  const vertices = [];
  const points = [];
  let sampled = false;
  if (count && 84 + count * 50 === bytes.byteLength) {
    const sampleCount = Math.min(count, MAX_TRIANGLES);
    sampled = sampleCount < count;
    for (let index = 0; index < sampleCount; index += 1) {
      const start = 96 + 50 * Math.floor(index * count / sampleCount);
      for (let offset = 0; offset < 36; offset += 4) {
        vertices.push(view.getFloat32(start + offset, true));
      }
    }
    // A sparse selection of subpixel triangles virtually disappears at
    // desktop sizes. Supplement it with a bounded sample of actual corners.
    // Vary the position within each interval to avoid bands on regular grids.
    if (count > MAX_POINTS) {
      for (let i = 0; i < MAX_POINTS; i++) {
        const fraction = (i * .61803398875) % 1;
        const face = Math.floor((i + fraction) * count / MAX_POINTS);
        const start = 96 + 50 * face + 12 * (i % 3);
        for (let offset = 0; offset < 12; offset += 4) {
          points.push(view.getFloat32(start + offset, true));
        }
      }
    }
  } else if (bytes.byteLength <= MAX_ASCII_PREVIEW_BYTES) {
    const text = new TextDecoder().decode(bytes);
    const stride = Math.max(1, Math.ceil(bytes.byteLength / 360_000));
    let index = 0;
    for (const [, x, y, z] of text.matchAll(/(?:^|\n)[ \t]*vertex[ \t]+(\S+)[ \t]+(\S+)[ \t]+(\S+)/g)) {
      if (vertices.length === MAX_TRIANGLES * 9) {
        sampled = true;
        break;
      }
      if (Math.floor(index / 3) % stride === 0) {
        vertices.push(Number(x), Number(y), Number(z));
      } else {
        sampled = true;
      }
      index += 1;
    }
  }
  vertices.length -= vertices.length % 9;
  if (!vertices.length || !vertices.every(Number.isFinite) || !points.every(Number.isFinite)) return null;

  const min = [Infinity, Infinity, Infinity];
  const max = [-Infinity, -Infinity, -Infinity];
  for (const coords of [vertices, points]) {
    for (let index = 0; index < coords.length; index += 1) {
      const axis = index % 3;
      min[axis] = Math.min(min[axis], coords[index]);
      max[axis] = Math.max(max[axis], coords[index]);
    }
  }
  const span = Math.max(...max.map((value, axis) => value - min[axis]));
  if (!(span > 0) || !Number.isFinite(span)) return null;
  const normalize = (value, index) => {
    const axis = index % 3;
    return (value - (min[axis] + max[axis]) / 2) / span;
  };
  return {mesh: Float32Array.from(vertices, normalize), points: Float32Array.from(points, normalize), sampled};
}

// Orthographic camera looking down from +Z at tilt 0 and along +Y at π/2.
const angles = {
  iso: [-Math.PI / 4, Math.acos(1 / Math.sqrt(3))],
  top: [0, 0],
  front: [0, Math.PI / 2],
  right: [-Math.PI / 2, Math.PI / 2],
};

export function createMeshViewer(canvas, onAngle = () => {}) {
  const ctx = canvas.getContext("2d");
  if (!ctx) return {show: () => false, reset() {}, zoom() {}, preset() {}, edges() {}};
  let vertices;
  let cloud;
  let radius = .5;
  const view = {azimuth: angles.iso[0], tilt: angles.iso[1], zoom: 1, x: 0, y: 0};
  let showEdges = true;
  const pointers = new Map();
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
    // Reserve the bottom strip for touch controls on small canvases.
    const compact = width <= 480;
    const usableHeight = compact ? Math.max(1, height - 110) : height * .86;
    const scale = Math.min(width * .78, usableHeight) * view.zoom / (2 * radius);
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
      const facing = Math.abs(nz / length);
      const diffuse = Math.max(0, Math.sign(nz) * (-.54 * nx + .65 * ny + .53 * nz) / length);
      const light = .10 + .68 * diffuse + .17 * facing + .08 * diffuse ** 12;
      faces.push({a, b, c, light, depth: a[2] + b[2] + c[2]});
    }
    faces.sort((a, b) => a.depth - b.depth);

    ctx.save();
    ctx.translate(width * (.5 + view.x), height * (.5 + view.y) - (compact ? 6 : 0));
    if (cloud?.length) {
      ctx.fillStyle = "#a4f5cd80";
      for (let i = 0; i < cloud.length; i += 3) {
        const [x, y] = project(cloud[i], cloud[i + 1], cloud[i + 2]);
        ctx.fillRect(x * scale - .7, -y * scale - .7, 1.4, 1.4);
      }
    }
    ctx.lineJoin = "round";
    ctx.lineWidth = showEdges ? .65 : .9;
    for (const {a, b, c, light} of faces) {
      ctx.beginPath();
      ctx.moveTo(a[0] * scale, -a[1] * scale);
      ctx.lineTo(b[0] * scale, -b[1] * scale);
      ctx.lineTo(c[0] * scale, -c[1] * scale);
      ctx.closePath();
      ctx.fillStyle = "rgb(" + Math.round(14 + light * 127) + " " +
        Math.round(40 + light * 179) + " " + Math.round(38 + light * 149) + ")";
      ctx.fill();
      ctx.strokeStyle = showEdges ? "#c6ffe64f" : ctx.fillStyle;
      ctx.stroke();
    }
    ctx.restore();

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
    onAngle(null);
    view.azimuth += dx * .009;
    view.tilt -= dy * .009;
    schedule();
  }

  function zoom(factor) {
    view.zoom = Math.min(8, Math.max(.25, view.zoom * factor));
    schedule();
  }

  function preset(name) {
    [view.azimuth, view.tilt] = angles[name];
    view.x = view.y = 0;
    onAngle(name);
    schedule();
  }

  function reset() {
    pointers.clear();
    view.zoom = 1;
    preset("iso");
  }

  function pan(dx, dy) {
    view.x += dx / Math.max(1, canvas.clientWidth);
    view.y += dy / Math.max(1, canvas.clientHeight);
    schedule();
  }

  canvas.addEventListener("pointerdown", (event) => {
    if (!vertices || event.button !== 0 || pointers.size >= 2) return;
    pointers.set(event.pointerId, event);
    canvas.setPointerCapture(event.pointerId);
  });
  canvas.addEventListener("pointermove", (event) => {
    const previous = pointers.get(event.pointerId);
    if (!previous) return;
    const dx = event.clientX - previous.clientX;
    const dy = event.clientY - previous.clientY;
    pointers.set(event.pointerId, event);
    if (pointers.size === 2) {
      const [a, b] = pointers.values();
      const other = a === event ? b : a;
      const distance = p => Math.hypot(p.clientX - other.clientX, p.clientY - other.clientY);
      if (distance(previous) > 1) zoom(distance(event) / distance(previous));
      pan(dx / 2, dy / 2);
    } else if (event.shiftKey) pan(dx, dy);
    else if (dx || dy) orbit(dx, dy);
  });
  canvas.addEventListener("lostpointercapture", event => pointers.delete(event.pointerId));
  canvas.addEventListener("wheel", (event) => {
    if (!vertices) return;
    event.preventDefault();
    zoom(Math.exp(-event.deltaY * .0015));
  }, {passive: false});
  canvas.addEventListener("keydown", (event) => {
    const movement = {ArrowLeft: [-12, 0], ArrowRight: [12, 0], ArrowUp: [0, -12], ArrowDown: [0, 12]};
    if (!vertices) return;
    if (Object.hasOwn(movement, event.key)) {
      const move = event.shiftKey ? pan : orbit;
      move(...movement[event.key]);
    }
    else if (event.key === "+" || event.key === "=") zoom(1.15);
    else if (event.key === "-") zoom(1 / 1.15);
    else if (event.key === "Home") reset();
    else return;
    event.preventDefault();
  });
  new ResizeObserver(schedule).observe(canvas);

  return {
    show(mesh, resetView = false, points) {
      vertices = mesh;
      cloud = points;
      if (resetView) {
        // A sphere fits every orbit. Keep its scale when comparing the STEP.
        radius = .5;
        for (const coords of [mesh, cloud]) {
          if (!coords) continue;
          for (let i = 0; i < coords.length; i += 3) {
            radius = Math.max(radius, Math.hypot(coords[i], coords[i + 1], coords[i + 2]));
          }
        }
        reset();
      } else schedule();
      return Boolean(vertices?.length);
    },
    reset,
    zoom,
    preset,
    edges(visible) {
      showEdges = visible;
      schedule();
    },
  };
}
