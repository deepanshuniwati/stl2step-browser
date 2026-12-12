"""Generate dense known-answer meshes for the browser scale tests.

Writes three binary STL files (pure Python, like make_dense_block.py):

- ``lumpy-torus.stl``: 524,800 triangles, genus 1, with a tube radius that
  varies along the ring, so no exact torus detector can match it. The
  engine must take the dense decimation route and return a judged faceted
  STEP instead of running the expensive detectors to a timeout.
- ``dense-cylinder.stl``: 546,000 triangles, genus 0, an exact cylinder.
  The engine must keep its exact cylinder fast path at this size.

- ``dense-thin-holes.stl``: a thin plate with two square through-holes.

The meshes are closed and edge-manifold by construction (shared grid
vertices); winding is flipped here if the signed volume comes out negative.
"""

from array import array
from math import cos, pi, sin
from pathlib import Path
from struct import Struct, pack
import sys

FACET = Struct("<12fH")


def write_stl(path, tris):
    """tris is a flat array('d') of nine coordinates per facet."""
    count = len(tris) // 9
    volume = 0.0
    for facet in range(count):
        base = facet * 9
        ax, ay, az = tris[base:base + 3]
        bx, by, bz = tris[base + 3:base + 6]
        cx, cy, cz = tris[base + 6:base + 9]
        volume += (ax * (by * cz - bz * cy)
                   - ay * (bx * cz - bz * cx)
                   + az * (bx * cy - by * cx))
    if volume < 0:
        for facet in range(count):
            base = facet * 9
            tris[base + 3:base + 6], tris[base + 6:base + 9] = (
                tris[base + 6:base + 9], tris[base + 3:base + 6])
    with Path(path).open("wb") as stream:
        stream.write(b"STL2STEP Browser dense mesh".ljust(80, b"\0"))
        stream.write(pack("<I", count))
        row = bytearray()
        for facet in range(count):
            base = facet * 9
            ax, ay, az = tris[base:base + 3]
            bx, by, bz = tris[base + 3:base + 6]
            cx, cy, cz = tris[base + 6:base + 9]
            ux, uy, uz = bx - ax, by - ay, bz - az
            vx, vy, vz = cx - ax, cy - ay, cz - az
            nx, ny, nz = uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx
            length = (nx * nx + ny * ny + nz * nz) ** 0.5
            if length > 0:
                nx, ny, nz = nx / length, ny / length, nz / length
            else:
                nx = ny = nz = 0.0
            row.extend(FACET.pack(nx, ny, nz, ax, ay, az, bx, by, bz, cx, cy, cz, 0))
            if len(row) >= 1 << 20:
                stream.write(row)
                row.clear()
        stream.write(row)
    print(f"{Path(path).name}: {count:,} triangles, {Path(path).stat().st_size:,} bytes")


def torus_triangles():
    nu, nv, ring_radius = 820, 320, 30.0
    grid = []
    for i in range(nu):
        theta = 2 * pi * i / nu
        cos_t, sin_t = cos(theta), sin(theta)
        tube = 8.0 * (1.0 + 0.16 * sin(5 * theta) + 0.06 * sin(11 * theta + 1.0))
        row = []
        for j in range(nv):
            psi = 2 * pi * j / nv
            radial = ring_radius + tube * cos(psi)
            row.append((radial * cos_t, radial * sin_t, tube * sin(psi)))
        grid.append(row)
    tris = array("d")
    for i in range(nu):
        here, nxt = grid[i], grid[(i + 1) % nu]
        for j in range(nv):
            nj = (j + 1) % nv
            a, b, c, d = here[j], nxt[j], nxt[nj], here[nj]
            tris.extend(a)
            tris.extend(b)
            tris.extend(c)
            tris.extend(a)
            tris.extend(c)
            tris.extend(d)
    return tris


def cylinder_triangles():
    nu, nz, radius, height = 3000, 90, 15.0, 40.0
    ring = [(radius * cos(2 * pi * i / nu), radius * sin(2 * pi * i / nu))
            for i in range(nu)]
    tris = array("d")
    for layer in range(nz):
        z0 = height * layer / nz
        z1 = height * (layer + 1) / nz
        for i in range(nu):
            j = (i + 1) % nu
            a = (ring[i][0], ring[i][1], z0)
            b = (ring[j][0], ring[j][1], z0)
            c = (ring[j][0], ring[j][1], z1)
            d = (ring[i][0], ring[i][1], z1)
            tris.extend(a)
            tris.extend(b)
            tris.extend(c)
            tris.extend(a)
            tris.extend(c)
            tris.extend(d)
    top_centre = (0.0, 0.0, height)
    bottom_centre = (0.0, 0.0, 0.0)
    for i in range(nu):
        j = (i + 1) % nu
        top_i = (ring[i][0], ring[i][1], height)
        top_j = (ring[j][0], ring[j][1], height)
        bot_i = (ring[i][0], ring[i][1], 0.0)
        bot_j = (ring[j][0], ring[j][1], 0.0)
        tris.extend(top_centre)
        tris.extend(top_i)
        tris.extend(top_j)
        tris.extend(bottom_centre)
        tris.extend(bot_j)
        tris.extend(bot_i)
    return tris


def thin_holes_triangles():
    # A 40 x 24 x 2 mm plate with 0.8 mm holes centred at (10.4, 12.4)
    # and (30.4, 12.4). Use the same vertices on each side of every seam.
    nx, ny, height = 500, 300, 2.0
    tris = array("d")

    def material(i, j):
        hole = (125 <= i < 135 or 375 <= i < 385) and 150 <= j < 160
        return 0 <= i < nx and 0 <= j < ny and not hole

    def quad(a, b, c, d):
        for point in (a, b, c, a, c, d):
            tris.extend(point)

    for i in range(nx):
        for j in range(ny):
            if not material(i, j):
                continue
            x0, x1 = i * 0.08, (i + 1) * 0.08
            y0, y1 = j * 0.08, (j + 1) * 0.08
            corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
            top = [(*xy, height) for xy in corners]
            bottom = [(*xy, 0.0) for xy in corners]
            quad(*top)
            quad(*reversed(bottom))
            for edge, (di, dj) in enumerate(((0, -1), (1, 0), (0, 1), (-1, 0))):
                if not material(i + di, j + dj):
                    end = (edge + 1) % 4
                    quad(bottom[edge], bottom[end], top[end], top[edge])
    return tris


def main():
    out_dir = Path(sys.argv[1]) if len(sys.argv) > 1 else Path("output/playwright")
    out_dir.mkdir(parents=True, exist_ok=True)
    write_stl(out_dir / "lumpy-torus.stl", torus_triangles())
    write_stl(out_dir / "dense-cylinder.stl", cylinder_triangles())
    write_stl(out_dir / "dense-thin-holes.stl", thin_holes_triangles())


if __name__ == "__main__":
    main()
