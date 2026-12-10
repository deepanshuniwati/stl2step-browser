"""Generate a closed 40 x 30 x 20 mm binary STL for the browser scale test."""

from pathlib import Path
from struct import Struct, pack
import sys

SUBDIVISIONS = (250, 250, 375)
SPANS = (40, 30, 20)
NX, NY, NZ = SUBDIVISIONS
TRIANGLE_COUNT = 4 * (NX * NY + NY * NZ + NZ * NX)
FACET = Struct("<12fH")


def write_stl(path):
    axes = [[size * i / n for i in range(n + 1)] for size, n in zip(SPANS, SUBDIVISIONS)]
    with Path(path).open("wb") as stream:
        stream.write(b"STL2STEP Browser dense block".ljust(80, b"\0"))
        stream.write(pack("<I", TRIANGLE_COUNT))
        for axis, size in enumerate(SPANS):
            u, v = (axis + 1) % 3, (axis + 2) % 3
            for high in (False, True):
                normal = [0, 0, 0]
                normal[axis] = 1 if high else -1

                def vertex(x, y):
                    point = [0, 0, 0]
                    point[axis] = size if high else 0
                    point[u], point[v] = x, y
                    return point

                for x0, x1 in zip(axes[u], axes[u][1:]):
                    row = bytearray()
                    for y0, y1 in zip(axes[v], axes[v][1:]):
                        a, b = vertex(x0, y0), vertex(x1, y0)
                        c, d = vertex(x1, y1), vertex(x0, y1)
                        if not high:
                            b, d = d, b
                        row.extend(FACET.pack(*normal, *a, *b, *c, 0))
                        row.extend(FACET.pack(*normal, *a, *c, *d, 0))
                    stream.write(row)


if __name__ == "__main__":
    write_stl(sys.argv[1])
    print(f"{TRIANGLE_COUNT:,} triangles, {Path(sys.argv[1]).stat().st_size:,} bytes")
