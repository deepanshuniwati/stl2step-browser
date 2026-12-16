// Run with Playwright CLI against the local app after prepare_fixtures.py.
// Experimental integer edge grouping. The converter never uses this output.
async (page) => {
  const origin = new URL(page.url()).origin;
  await page.goto(origin + "/web/");
  return await page.evaluate(async () => {
    const adapter = await navigator.gpu?.requestAdapter({powerPreference: "high-performance"})
      ?? await navigator.gpu?.requestAdapter();
    if (!adapter) throw new Error("WebGPU adapter unavailable");
    const device = await adapter.requestDevice();
    try {
      const shader = device.createShaderModule({code: `
        @group(0) @binding(0) var<storage, read> corners: array<u32>;
        @group(0) @binding(1) var<storage, read_write> heads: array<atomic<u32>>;
        @group(0) @binding(2) var<storage, read_write> next: array<u32>;
        @group(0) @binding(3) var<storage, read_write> result: array<vec2<i32>>;

        fn edge(i: u32) -> vec2<u32> {
          let other = i - i % 3u + (i + 1u) % 3u;
          return vec2(corners[i], corners[other]);
        }
        fn key(pair: vec2<u32>) -> vec2<u32> {
          return vec2(min(pair.x, pair.y), max(pair.x, pair.y));
        }
        fn bucket(k: vec2<u32>) -> u32 {
          let hash = (k.x * 0x9e3779b1u) ^ (k.y * 0x85ebca77u);
          return (hash ^ (hash >> 16u)) & (arrayLength(&heads) - 1u);
        }
        @compute @workgroup_size(128)
        fn insert(@builtin(global_invocation_id) id: vec3<u32>) {
          if (id.x < arrayLength(&corners)) {
            next[id.x] = atomicExchange(&heads[bucket(key(edge(id.x)))], id.x + 1u);
          }
        }
        @compute @workgroup_size(128)
        fn group(@builtin(global_invocation_id) id: vec3<u32>) {
          if (id.x >= arrayLength(&corners)) { return; }
          let k = key(edge(id.x));
          var cursor = atomicLoad(&heads[bucket(k)]);
          var count = 0;
          var direction = 0;
          while (cursor != 0u) {
            let index = cursor - 1u;
            let pair = edge(index);
            if (all(key(pair) == k)) {
              if (index < id.x) { return; }
              count += 1;
              direction += select(-1, 1, pair.x <= pair.y);
            }
            cursor = next[index];
          }
          result[id.x] = vec2(count, direction);
        }
      `});
      const insert = await device.createComputePipelineAsync({layout: "auto", compute: {module: shader, entryPoint: "insert"}});
      const group = await device.createComputePipelineAsync({layout: "auto", compute: {module: shader, entryPoint: "group"}});
      const results = [];
      for (const name of ["lumpy-torus", "dense-block"]) {
        const response = await fetch(`/output/playwright/${name}.stl`);
        if (!response.ok) throw new Error(`${name}: HTTP ${response.status}`);
        const input = new DataView(await response.arrayBuffer());
        const triangles = input.getUint32(80, true);
        if (input.byteLength !== 84 + triangles * 50) throw new Error("Expected a binary STL fixture");
        // Exact indexing for this experiment. Production tolerance welding is a separate stage.
        const startIndex = performance.now();
        const vertices = new Map();
        const corners = new Uint32Array(triangles * 3);
        for (let i = 0; i < corners.length; i++) {
          const offset = 96 + Math.floor(i / 3) * 50 + (i % 3) * 12;
          const key = `${input.getFloat32(offset, true)},${input.getFloat32(offset + 4, true)},${input.getFloat32(offset + 8, true)}`;
          let index = vertices.get(key);
          if (index === undefined) {
            index = vertices.size;
            vertices.set(key, index);
          }
          corners[i] = index;
        }
        const vertexCount = vertices.size;
        vertices.clear();
        const indexingMs = performance.now() - startIndex;
        const startCpu = performance.now();
        const expected = new Int32Array(corners.length * 2);
        const first = new Map();
        for (let i = 0; i < corners.length; i++) {
          const a = corners[i];
          const b = corners[i - (i % 3) + ((i + 1) % 3)];
          const key = Math.min(a, b) * vertexCount + Math.max(a, b);
          let leader = first.get(key);
          if (leader === undefined) {
            leader = i;
            first.set(key, leader);
          }
          expected[leader * 2]++;
          expected[leader * 2 + 1] += a <= b ? 1 : -1;
        }
        const uniqueEdges = first.size;
        first.clear();
        const cpuMs = performance.now() - startCpu;
        const bucketBytes = 4 * (2 ** Math.ceil(Math.log2(corners.length)));
        const resultBytes = expected.byteLength;
        const workgroups = Math.ceil(corners.length / 128);
        if (Math.max(bucketBytes, resultBytes) > device.limits.maxStorageBufferBindingSize ||
            Math.max(bucketBytes, resultBytes) > device.limits.maxBufferSize ||
            workgroups > device.limits.maxComputeWorkgroupsPerDimension) {
          throw new Error(`${name}: GPU limits too low for the benchmark`);
        }
        const startGpu = performance.now();
        const buffers = [];
        const allocate = (size, usage) => {
          const buffer = device.createBuffer({size, usage});
          buffers.push(buffer);
          return buffer;
        };
        try {
          const inputBuffer = allocate(corners.byteLength, GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST);
          const heads = allocate(bucketBytes, GPUBufferUsage.STORAGE);
          const next = allocate(corners.byteLength, GPUBufferUsage.STORAGE);
          const output = allocate(resultBytes, GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC);
          const readback = allocate(resultBytes, GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ);
          device.queue.writeBuffer(inputBuffer, 0, corners);
          const encoder = device.createCommandEncoder();
          for (const [pipeline, bindings] of [[insert, [inputBuffer, heads, next]], [group, [inputBuffer, heads, next, output]]]) {
            const pass = encoder.beginComputePass();
            pass.setPipeline(pipeline);
            pass.setBindGroup(0, device.createBindGroup({layout: pipeline.getBindGroupLayout(0),
              entries: bindings.map((buffer, binding) => ({binding, resource: {buffer}}))}));
            pass.dispatchWorkgroups(workgroups);
            pass.end();
          }
          encoder.copyBufferToBuffer(output, 0, readback, 0, resultBytes);
          device.queue.submit([encoder.finish()]);
          await readback.mapAsync(GPUMapMode.READ);
          const gpuMs = performance.now() - startGpu;
          const actual = new Int32Array(readback.getMappedRange());
          for (let i = 0; i < actual.length; i++) {
            if (actual[i] !== expected[i]) throw new Error(`${name}: edge result differs at word ${i}`);
          }
          readback.unmap();
          results.push({name, triangles, uniqueEdges, indexingMs, cpuMs, gpuMs,
            gpuBufferBytes: 2 * corners.byteLength + bucketBytes + 2 * resultBytes});
        } finally {
          for (const buffer of buffers) buffer.destroy();
        }
      }
      return {fallbackAdapter: adapter.info?.isFallbackAdapter, results};
    } finally {
      device.destroy();
    }
  });
}
