//! Mesh repair for the browser engine.
//!
//! `ogeom` has the primitives: `Editable` welds and splits non-manifold
//! fans, `rims()` names open boundaries, `fill()` closes them, and
//! `self_intersections()`/`resolve_self_intersections()` handle crossings.
//! This module orders them conservatively: remove degenerate/duplicate
//! triangles, repair winding, weld, stitch cracks and T-junctions, fill
//! holes, then resolve crossings. It reports every opening it could not
//! close; a large opening is filled as a flat patch only as a last resort
//! and counted separately, because that patch is an estimate.

use std::collections::{HashMap, HashSet, VecDeque};

use ogeom::core::Tolerances;
use ogeom::mesh::{Editable, Fairing, Fill, resolve_self_intersections, self_intersections};
use ogeom::topo::Triangulation;
use serde::Serialize;

#[derive(Debug, Clone, Default, Serialize)]
pub struct RepairReport {
    pub attempted: bool,
    pub welded: bool,
    pub vertices_welded: usize,
    pub degenerate_removed: usize,
    pub duplicate_removed: usize,
    pub flaps_removed: usize,
    pub windings_flipped: usize,
    pub border_stitched: bool,
    pub stitch_width: f64,
    pub cracks_sealed: usize,
    pub holes_filled: usize,
    pub large_holes_filled: usize,
    pub holes_unfilled: usize,
    pub self_intersections_found: usize,
    pub self_intersections_resolved: bool,
    pub open_edges: usize,
    pub non_manifold_edges: usize,
    pub closed: bool,
}

fn area(mesh: &Triangulation, triangle: [u32; 3]) -> f64 {
    let [a, b, c] = triangle.map(|index| mesh.positions[index as usize]);
    let cross = (b - a).cross(c - a);
    cross.magnitude() * 0.5
}

fn sorted(triangle: [u32; 3]) -> [u32; 3] {
    let mut out = triangle;
    out.sort_unstable();
    out
}

fn used_vertices(mesh: &Triangulation) -> usize {
    let mut used = HashSet::new();
    for triangle in &mesh.triangles {
        used.extend(triangle.iter().copied());
    }
    used.len()
}

/// Uses of every undirected edge: how many triangles run it, and the signed
/// balance of their directions (zero when neighbours run it opposite ways).
fn edge_uses(mesh: &Triangulation) -> HashMap<(u32, u32), (usize, i64)> {
    let mut uses: HashMap<(u32, u32), (usize, i64)> = HashMap::new();
    for triangle in &mesh.triangles {
        for k in 0..3 {
            let (a, b) = (triangle[k], triangle[(k + 1) % 3]);
            let (key, step) = if a <= b { ((a, b), 1) } else { ((b, a), -1) };
            let entry = uses.entry(key).or_insert((0, 0));
            entry.0 += 1;
            entry.1 += step;
        }
    }
    uses
}

fn open_edges(mesh: &Triangulation) -> usize {
    edge_uses(mesh)
        .values()
        .filter(|&&(count, _)| count % 2 == 1)
        .count()
}

fn non_manifold_edges(mesh: &Triangulation) -> usize {
    edge_uses(mesh)
        .values()
        .filter(|&&(count, _)| count > 2)
        .count()
}

fn same_direction_edges(mesh: &Triangulation) -> usize {
    edge_uses(mesh)
        .values()
        .filter(|&&(count, balance)| count == 2 && balance != 0)
        .count()
}

fn defect_score(mesh: &Triangulation) -> usize {
    open_edges(mesh) + non_manifold_edges(mesh) + same_direction_edges(mesh)
}

/// True when every edge is used exactly twice, in opposite directions.
fn watertight(mesh: &Triangulation) -> bool {
    !mesh.triangles.is_empty()
        && edge_uses(mesh)
            .values()
            .all(|&(count, balance)| count == 2 && balance == 0)
}

/// Turn triangles to agree with their neighbours across manifold edges, and
/// orient each closed piece as the solid it belongs to: an outer shell faces
/// outward, a cavity inside it faces inward (as the native engine's
/// `organise_bodies` does). Returns how many triangles moved.
pub fn orient(mesh: &mut Triangulation) -> usize {
    let count = mesh.triangles.len();
    if count == 0 {
        return 0;
    }
    let mut uses: HashMap<(u32, u32), Vec<(usize, bool)>> = HashMap::new();
    for (index, triangle) in mesh.triangles.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (triangle[k], triangle[(k + 1) % 3]);
            let key = (a.min(b), a.max(b));
            uses.entry(key).or_default().push((index, a < b));
        }
    }
    let mut flip = vec![false; count];
    let mut seen = vec![false; count];
    let mut flipped = 0usize;
    for start in 0..count {
        if seen[start] {
            continue;
        }
        seen[start] = true;
        let mut queue = VecDeque::from([start]);
        while let Some(index) = queue.pop_front() {
            for k in 0..3 {
                let (a, b) = (mesh.triangles[index][k], mesh.triangles[index][(k + 1) % 3]);
                let key = (a.min(b), a.max(b));
                let Some(members) = uses.get(&key) else {
                    continue;
                };
                if members.len() != 2 {
                    continue;
                }
                let here = members
                    .iter()
                    .find(|(member, _)| *member == index)
                    .map(|&(_, forward)| forward)
                    .unwrap_or(false);
                let (other, forward) = members
                    .iter()
                    .find(|(member, _)| *member != index)
                    .copied()
                    .unwrap_or((index, here));
                if other == index || seen[other] {
                    continue;
                }
                seen[other] = true;
                // Across a manifold edge neighbours must run it in opposite
                // directions. If they currently agree, the neighbour turns.
                flip[other] = flip[index] ^ (here == forward);
                queue.push_back(other);
            }
        }
    }
    for (index, triangle) in mesh.triangles.iter_mut().enumerate() {
        if flip[index] {
            triangle.swap(1, 2);
            flipped += 1;
        }
    }

    // Group the pieces and measure each one. A piece that is still open has
    // no meaningful volume; its triangles are left as the neighbour walk
    // left them.
    struct Piece {
        members: Vec<usize>,
        closed: bool,
        volume: f64,
        lo: [f64; 3],
        hi: [f64; 3],
    }
    let mut component = vec![usize::MAX; count];
    let mut pieces: Vec<Piece> = Vec::new();
    for start in 0..count {
        if component[start] != usize::MAX {
            continue;
        }
        let index = pieces.len();
        let mut members = Vec::new();
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        let mut queue = VecDeque::from([start]);
        component[start] = index;
        while let Some(face) = queue.pop_front() {
            members.push(face);
            for corner in mesh.triangles[face] {
                let point = mesh.positions[corner as usize];
                for (axis, value) in [point.x, point.y, point.z].into_iter().enumerate() {
                    lo[axis] = lo[axis].min(value);
                    hi[axis] = hi[axis].max(value);
                }
            }
            for k in 0..3 {
                let (a, b) = (mesh.triangles[face][k], mesh.triangles[face][(k + 1) % 3]);
                let key = (a.min(b), a.max(b));
                let Some(edges) = uses.get(&key) else {
                    continue;
                };
                if edges.len() != 2 {
                    continue;
                }
                for &(other, _) in edges {
                    if other != face && component[other] == usize::MAX {
                        component[other] = index;
                        queue.push_back(other);
                    }
                }
            }
        }
        let closed = members.iter().all(|&face| {
            (0..3).all(|k| {
                let (a, b) = (mesh.triangles[face][k], mesh.triangles[face][(k + 1) % 3]);
                uses.get(&(a.min(b), a.max(b)))
                    .is_some_and(|edges| edges.len() == 2)
            })
        });
        let volume = if closed {
            members
                .iter()
                .map(|&face| {
                    let [a, b, c] = mesh.triangles[face].map(|v| mesh.positions[v as usize]);
                    a.to_vector().dot((b - a).cross(c - a)) / 6.0
                })
                .sum()
        } else {
            0.0
        };
        pieces.push(Piece {
            members,
            closed,
            volume,
            lo,
            hi,
        });
    }

    // The stored winding says which shells are cavities: a shell inside
    // another and wound the opposite way round is the hollow's inner wall.
    // (Two shells nested the same way round are separate parts.) Orient
    // outermost shells outward and cavities inward, keeping that relation.
    let mut order: Vec<usize> = (0..pieces.len())
        .filter(|&index| pieces[index].closed && pieces[index].volume != 0.0)
        .collect();
    order.sort_by(|&a, &b| pieces[b].volume.abs().total_cmp(&pieces[a].volume.abs()));
    let mut cavity = vec![false; pieces.len()];
    for &inside in &order {
        let mut parent: Option<usize> = None;
        for &outside in &order {
            if outside == inside
                || pieces[outside].volume.abs() <= pieces[inside].volume.abs()
                || (0..3).any(|axis| {
                    pieces[inside].lo[axis] < pieces[outside].lo[axis]
                        || pieces[inside].hi[axis] > pieces[outside].hi[axis]
                })
            {
                continue;
            }
            if parent.is_none_or(|other| pieces[outside].volume.abs() < pieces[other].volume.abs())
            {
                parent = Some(outside);
            }
        }
        cavity[inside] = parent.is_some_and(|outside| {
            !cavity[outside] && (pieces[inside].volume > 0.0) != (pieces[outside].volume > 0.0)
        });
    }
    for (index, piece) in pieces.iter().enumerate() {
        if !piece.closed || piece.volume == 0.0 {
            continue;
        }
        let want_positive = !cavity[index];
        if (piece.volume > 0.0) != want_positive {
            for &face in &piece.members {
                mesh.triangles[face].swap(1, 2);
                flipped += 1;
            }
        }
    }
    flipped
}

/// Weld every vertex within `tolerance` and rebuild the triangles.
fn weld_all(mesh: &Triangulation, tolerance: f64) -> Triangulation {
    let cell = tolerance.max(f64::MIN_POSITIVE);
    let key = |p: ogeom::math::Point| {
        (
            (p.x / cell).floor() as i64,
            (p.y / cell).floor() as i64,
            (p.z / cell).floor() as i64,
        )
    };
    let mut buckets: HashMap<(i64, i64, i64), Vec<u32>> = HashMap::new();
    let mut positions: Vec<ogeom::math::Point> = Vec::new();
    let mut remap = vec![0u32; mesh.positions.len()];
    for (index, &point) in mesh.positions.iter().enumerate() {
        let (kx, ky, kz) = key(point);
        let mut found = None;
        'search: for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(bucket) = buckets.get(&(kx + dx, ky + dy, kz + dz)) {
                        for &other in bucket {
                            if positions[other as usize].distance(point) <= tolerance {
                                found = Some(other);
                                break 'search;
                            }
                        }
                    }
                }
            }
        }
        let mapped = if let Some(other) = found {
            other
        } else {
            let other = positions.len() as u32;
            positions.push(point);
            buckets.entry((kx, ky, kz)).or_default().push(other);
            other
        };
        remap[index] = mapped;
    }
    let mut triangles = Vec::with_capacity(mesh.triangles.len());
    for triangle in &mesh.triangles {
        let mapped = triangle.map(|index| remap[index as usize]);
        if mapped[0] != mapped[1] && mapped[1] != mapped[2] && mapped[2] != mapped[0] {
            triangles.push(mapped);
        }
    }
    let mut out = Triangulation::new();
    out.positions = positions;
    out.triangles = triangles;
    out
}

/// A triangle soup carries its own copy of every vertex. Measure that with
/// one global weld at a few tolerances; a normal welded mesh is left alone.
fn weld_soup(mesh: &Triangulation, diagonal: f64) -> (Triangulation, bool) {
    // A welded surface has about half as many vertices as triangles; a
    // triangle soup has three per triangle. The midpoint separates them
    // without treating a small open mesh (a few more vertices than faces)
    // as a soup. Six candidate welds over a very large soup would cost more
    // than the browser deadline allows; the border pass still runs there.
    if mesh.triangles.len() > 250_000 || mesh.positions.len() * 2 <= mesh.triangles.len() * 3 {
        return (mesh.clone(), false);
    }
    let mut best = mesh.clone();
    let mut best_score = defect_score(mesh);
    let mut welded = false;
    for factor in [1e-4, 5e-4, 1e-3, 2e-3, 5e-3, 1e-2] {
        let mut candidate = weld_all(mesh, (diagonal * factor).max(1e-9));
        orient(&mut candidate);
        let score = defect_score(&candidate);
        if score < best_score {
            best = candidate;
            best_score = score;
            welded = true;
        }
        if score == 0 {
            break;
        }
    }
    (best, welded)
}

/// Remove a single triangle hanging off an overused edge by two open edges:
/// the fin a broken export sometimes adds beside a real surface. A triangle
/// at a normal hole has two open edges but its third edge is shared by two
/// faces, not three or more.
fn remove_flaps(mesh: &Triangulation) -> (Triangulation, usize) {
    let uses = edge_uses(mesh);
    let mut drop = vec![false; mesh.triangles.len()];
    let mut removed = 0usize;
    for (index, triangle) in mesh.triangles.iter().enumerate() {
        let mut open = 0usize;
        let mut over = 0usize;
        for k in 0..3 {
            let (a, b) = (triangle[k], triangle[(k + 1) % 3]);
            let count = uses
                .get(&(a.min(b), a.max(b)))
                .map_or(0, |&(count, _)| count);
            if count <= 1 {
                open += 1;
            } else if count > 2 {
                over += 1;
            }
        }
        if open == 2 && over == 1 {
            drop[index] = true;
            removed += 1;
        }
    }
    if removed == 0 {
        return (mesh.clone(), 0);
    }
    let mut out = Triangulation::new();
    out.positions = mesh.positions.clone();
    out.triangles = mesh
        .triangles
        .iter()
        .enumerate()
        .filter_map(|(index, &triangle)| (!drop[index]).then_some(triangle))
        .collect();
    orient(&mut out);
    (out, removed)
}

/// Remove zero-area and repeated triangles, cancel zero-thickness pairs,
/// repair winding, then weld and split pinched fans.
pub fn clean(mesh: &Triangulation, weld: f64) -> (Triangulation, usize, usize, usize) {
    let mut degenerate = 0usize;
    let mut duplicate = 0usize;
    let scale = mesh.positions.iter().fold(0.0_f64, |acc, p| {
        acc.max(p.x.abs()).max(p.y.abs()).max(p.z.abs())
    });
    let min_area = (scale * 1e-6).max(1e-9).powi(2);
    let mut groups: HashMap<[u32; 3], Vec<(usize, bool)>> = HashMap::new();
    for (index, &triangle) in mesh.triangles.iter().enumerate() {
        if area(mesh, triangle) <= min_area {
            degenerate += 1;
            continue;
        }
        let key = sorted(triangle);
        // Parity of the triangle's winding against the sorted key. Two
        // triangles with opposite parity are two sides of a zero-thickness
        // wall, and cancel; two with the same parity are true duplicates.
        let at = triangle.iter().position(|&v| v == key[0]).unwrap_or(0);
        let rolled = [triangle[at], triangle[(at + 1) % 3], triangle[(at + 2) % 3]];
        groups
            .entry(key)
            .or_default()
            .push((index, rolled[1] < rolled[2]));
    }
    let mut keep = vec![false; mesh.triangles.len()];
    for members in groups.values() {
        let forward: Vec<usize> = members
            .iter()
            .filter_map(|&(index, parity)| parity.then_some(index))
            .collect();
        let backward: Vec<usize> = members
            .iter()
            .filter_map(|&(index, parity)| (!parity).then_some(index))
            .collect();
        let pairs = forward.len().min(backward.len());
        duplicate += 2 * pairs;
        let rest = if forward.len() > backward.len() {
            &forward[pairs..]
        } else {
            &backward[pairs..]
        };
        if let Some(&first) = rest.first() {
            keep[first] = true;
            duplicate += rest.len() - 1;
        }
    }
    let mut cleaned = Triangulation::new();
    cleaned.positions = mesh.positions.clone();
    cleaned.triangles = mesh
        .triangles
        .iter()
        .enumerate()
        .filter_map(|(index, &triangle)| keep[index].then_some(triangle))
        .collect();
    let mut flipped = orient(&mut cleaned);

    // `Editable::from` welds and splits a pinched vertex into one vertex per
    // fan, so the result is 2-manifold where the input had a bow-tie. Cancel
    // any folds the weld created, then orient the welded result again.
    let editable = Editable::from(&cleaned, weld).or_else(|_| Editable::from(&cleaned, 0.0));
    match editable {
        Ok(editable) => {
            let mut welded = editable.to_triangulation().sealed(0.0);
            flipped += orient(&mut welded);
            (welded, degenerate, duplicate, flipped)
        }
        Err(_) => (cleaned, degenerate, duplicate, flipped),
    }
}

/// Whether every vertex of a rim lies on one plane, within `tolerance`.
/// A missing face of a CAD part has such a rim; a hole worn through a curved
/// surface does not. The plane is the rim's own (Newell) normal, so it does
/// not care which way the rim runs.
fn planar_rim(editable: &Editable, rim: &ogeom::mesh::Rim, tolerance: f64) -> bool {
    let mut points = Vec::with_capacity(rim.edges.len());
    for &edge in &rim.edges {
        if let Some([from, _]) = editable.edge(edge)
            && let Some(point) = editable.position(from)
        {
            points.push(point);
        }
    }
    if points.len() < 3 {
        return false;
    }
    let count = points.len() as f64;
    let mut sum = ogeom::math::Vector::ZERO;
    for point in &points {
        sum += point.to_vector();
    }
    let centre = sum * (1.0 / count);
    let mut normal = ogeom::math::Vector::ZERO;
    for index in 0..points.len() {
        let a = points[index].to_vector() - centre;
        let b = points[(index + 1) % points.len()].to_vector() - centre;
        normal += a.cross(b);
    }
    let length = normal.magnitude();
    if !length.is_finite() || length <= 0.0 {
        return false;
    }
    let normal = normal * (1.0 / length);
    points
        .iter()
        .all(|point| (point.to_vector() - centre).dot(normal).abs() <= tolerance)
}

/// Fill the open rims of a mesh. A rim whose vertices lie on one plane is a
/// missing face, so it is filled flat and unrefined: fairing a big CAD face
/// would dome it into several tilted planes. Other small holes get a curved
/// patch; a large opening is filled flat without refinement only after the
/// normal attempt, and is counted separately because such a patch is an
/// estimate.
pub fn fill_holes(
    mesh: &Triangulation,
    weld: f64,
    max_span: f64,
) -> (Triangulation, usize, usize, usize) {
    let mut editable = match Editable::from(mesh, weld) {
        Ok(editable) => editable,
        Err(_) => return (mesh.clone(), 0, 0, 0),
    };
    let mut filled = 0usize;
    let mut large_filled = 0usize;
    let mut unfilled = 0usize;
    for rim in editable.rims() {
        // A few-edge rim is a missing triangle or face and is safe to fill
        // even when it spans most of the part. A long rim that also spans
        // most of the part may be a missing side: try it flat afterwards,
        // and report that the patch was estimated.
        let large = rim.span > max_span && rim.edges.len() > 8;
        // An STL's vertices are rounded to float32, so a real plane's rim is
        // not bit-exact; allow the encoding quantum and a small share of the
        // rim's own size.
        let planar = planar_rim(&editable, &rim, weld.max(rim.span * 1e-4));
        let attempts = if planar {
            // A missing face: keep it flat and unrefined, so recognition can
            // merge it with the part's planar faces (a fairing would dome it).
            [
                Some(Fill {
                    fairing: Fairing::Flat,
                    refine: false,
                }),
                None,
            ]
        } else if large {
            // A large opening is usually one flat side. Refining it would
            // add a curved membrane that the mesh never had.
            [
                Some(Fill {
                    fairing: Fairing::Flat,
                    refine: false,
                }),
                None,
            ]
        } else {
            [
                Some(Fill {
                    fairing: Fairing::Curved,
                    refine: rim.span > 2.0 * weld,
                }),
                Some(Fill {
                    fairing: Fairing::Flat,
                    refine: rim.span > 2.0 * weld,
                }),
            ]
        };
        let mut done = false;
        for fill in attempts.into_iter().flatten() {
            if editable.fill(rim.id(), &fill).is_ok() {
                filled += 1;
                if large {
                    large_filled += 1;
                }
                done = true;
                break;
            }
        }
        if !done {
            unfilled += 1;
        }
    }
    (editable.to_triangulation(), filled, large_filled, unfilled)
}

/// Walk the mesh's open boundary into loops and fan each loop shut from one
/// of its own vertices. This is the last resort after `ogeom`'s patch
/// triangulation refuses a loop (usually because a rim touches an existing
/// edge); it adds no vertices and keeps a planar opening in its plane.
fn close_boundary_loops(mesh: &Triangulation, min_area: f64) -> (Triangulation, usize) {
    let uses = edge_uses(mesh);
    let mut outgoing: HashMap<u32, Vec<u32>> = HashMap::new();
    for triangle in &mesh.triangles {
        for k in 0..3 {
            let (a, b) = (triangle[k], triangle[(k + 1) % 3]);
            if uses
                .get(&(a.min(b), a.max(b)))
                .is_some_and(|&(count, _)| count == 1)
            {
                outgoing.entry(a).or_default().push(b);
            }
        }
    }
    if outgoing.is_empty() {
        return (mesh.clone(), 0);
    }
    let mut used: HashSet<(u32, u32)> = HashSet::new();
    let mut loops: Vec<Vec<u32>> = Vec::new();
    let mut starts: Vec<u32> = outgoing.keys().copied().collect();
    starts.sort_unstable();
    let limit = uses.values().filter(|&&(count, _)| count == 1).count() + 1;
    for start in starts {
        for &first in &outgoing[&start] {
            if used.contains(&(start, first)) {
                continue;
            }
            let mut ring = vec![start];
            let mut a = start;
            let mut b = first;
            let mut closed = false;
            for _ in 0..limit {
                if !used.insert((a, b)) {
                    break;
                }
                if b == start {
                    closed = true;
                    break;
                }
                ring.push(b);
                let Some(nexts) = outgoing.get(&b) else {
                    break;
                };
                let Some(&next) = nexts.iter().find(|&&next| !used.contains(&(b, next))) else {
                    break;
                };
                a = b;
                b = next;
            }
            if closed && ring.len() >= 3 {
                loops.push(ring);
            }
        }
    }

    let mut out = mesh.clone();
    let mut filled = 0usize;
    for ring in loops {
        // A fan must run the rim's boundary edges opposite to the triangles
        // already on them, so walk the rim backwards.
        let ring: Vec<u32> = ring.into_iter().rev().collect();
        let mut patch = None;
        for apex in 0..ring.len() {
            let mut triangles = Vec::new();
            let mut made: HashSet<(u32, u32)> = HashSet::new();
            let mut valid = true;
            for step in 0..ring.len() - 2 {
                let i = (apex + 1 + step) % ring.len();
                let j = (apex + 2 + step) % ring.len();
                let (a, b, c) = (ring[apex], ring[i], ring[j]);
                if area(mesh, [a, b, c]) <= min_area {
                    valid = false;
                    break;
                }
                for (p, q) in [(a, b), (b, c), (c, a)] {
                    let key = (p.min(q), p.max(q));
                    // A rim edge is already used once and the patch makes it
                    // two. An edge two faces already use would become three,
                    // so that apex is not usable. A new chord is allowed once.
                    match uses.get(&key) {
                        Some(&(count, _)) if count > 1 => {
                            valid = false;
                            break;
                        }
                        Some(_) => {}
                        None if !made.insert(key) => {
                            valid = false;
                            break;
                        }
                        None => {}
                    }
                }
                if !valid {
                    break;
                }
                triangles.push([a, b, c]);
            }
            if valid {
                patch = Some(triangles);
                break;
            }
        }
        if let Some(triangles) = patch {
            out.triangles.extend(triangles);
            filled += 1;
        }
    }
    (out, filled)
}

fn fan_open_loops(mesh: &Triangulation) -> (Triangulation, usize) {
    let scale = mesh.positions.iter().fold(0.0_f64, |acc, p| {
        acc.max(p.x.abs()).max(p.y.abs()).max(p.z.abs())
    });
    let min_area = (scale * 1e-6).max(1e-9).powi(2);
    close_boundary_loops(mesh, min_area)
}

/// Repair a closed-but-crossing or open mesh. The caller should only use the
/// result if `report.closed` is true.
pub fn repair(
    mesh: &Triangulation,
    weld: f64,
    diagonal: f64,
    _tol: Tolerances,
) -> (Triangulation, RepairReport) {
    let mut report = RepairReport {
        attempted: true,
        ..RepairReport::default()
    };
    let used_before = used_vertices(mesh);
    // A triangle soup has no shared vertices, so the normal border weld has
    // nothing to join. Weld globally first, at the smallest tolerance that
    // removes most open edges.
    let (source, soup_welded) = weld_soup(mesh, diagonal);
    let (cleaned, degenerate, duplicate, flipped) = clean(&source, weld);
    let (mut cleaned, flaps) = remove_flaps(&cleaned);
    report.windings_flipped = flipped + orient(&mut cleaned);
    report.degenerate_removed = degenerate;
    report.duplicate_removed = duplicate;
    report.flaps_removed = flaps;
    report.welded = soup_welded || used_vertices(&cleaned) != used_before;

    // Border welding and T-junction stitching close the common STL/scan
    // cracks without moving interior vertices. Try progressively wider
    // reaches, keeping the candidate with the fewest defects. `sealed`
    // then fans shut loops narrower than the same reach.
    let mut stitched = cleaned.clone();
    let mut best_score = defect_score(&cleaned);
    let mut stitch_width = weld;
    for factor in [1e-4, 5e-4, 2e-3] {
        let reach = (diagonal * factor).max(weld).max(1e-9);
        let mut candidate = cleaned
            .border_welded(reach)
            .border_stitched(reach)
            .sealed(reach);
        // Welding border vertices can turn a pair that ran an edge opposite
        // ways into a pair that runs it the same way. Repair that before
        // scoring the candidate.
        orient(&mut candidate);
        let score = defect_score(&candidate);
        if score < best_score {
            stitched = candidate;
            best_score = score;
            stitch_width = reach;
        }
        if score == 0 {
            break;
        }
    }
    report.stitch_width = stitch_width;
    report.vertices_welded = used_before.saturating_sub(used_vertices(&stitched));
    report.welded |= report.vertices_welded > 0;
    report.border_stitched = !watertight(&cleaned) && watertight(&stitched);
    report.cracks_sealed = stitched
        .triangles
        .len()
        .saturating_sub(cleaned.triangles.len());

    let (mut repaired, filled, large_filled, unfilled) =
        fill_holes(&stitched, weld, diagonal * 0.75);
    report.holes_filled = filled;
    report.large_holes_filled = large_filled;
    report.holes_unfilled = unfilled;
    report.windings_flipped += orient(&mut repaired);

    // Last resort: fan any rim `ogeom` refused shut. This closes openings
    // whose rim touches an edge another face already owns, which the patch
    // triangulator must decline.
    if !watertight(&repaired) {
        let (closed, loops) = fan_open_loops(&repaired);
        if loops > 0 && defect_score(&closed) < defect_score(&repaired) {
            repaired = closed;
            report.large_holes_filled += loops;
            report.holes_unfilled = report.holes_unfilled.saturating_sub(loops);
            report.windings_flipped += orient(&mut repaired);
        }
    }
    report.closed = watertight(&repaired);

    // If a filled rim left a new boundary (a fill across a pinched loop can
    // do that), close the remaining narrow cracks once more before giving up.
    if !report.closed && !repaired.triangles.is_empty() {
        let reach = (diagonal * 2e-3).max(weld).max(1e-9);
        let mut again = repaired
            .border_welded(reach)
            .border_stitched(reach)
            .sealed(reach);
        report.windings_flipped += orient(&mut again);
        let (mut closed, more_filled, more_large, more_unfilled) =
            fill_holes(&again, weld, diagonal * 0.75);
        report.windings_flipped += orient(&mut closed);
        if defect_score(&closed) < defect_score(&repaired) {
            repaired = closed;
            report.holes_filled += more_filled;
            report.large_holes_filled += more_large;
            report.holes_unfilled = more_unfilled;
            report.closed = watertight(&repaired);
        }
    }
    if !report.closed {
        let (closed, loops) = fan_open_loops(&repaired);
        if loops > 0 && defect_score(&closed) < defect_score(&repaired) {
            repaired = closed;
            report.large_holes_filled += loops;
            report.holes_unfilled = report.holes_unfilled.saturating_sub(loops);
            report.windings_flipped += orient(&mut repaired);
            report.closed = watertight(&repaired);
        }
    }

    if report.closed && repaired.triangles.len() <= 250_000 {
        match self_intersections(&repaired) {
            Ok(crossings) if !crossings.is_empty() => {
                report.self_intersections_found = crossings.len();
                match resolve_self_intersections(&repaired) {
                    Ok(resolved) => {
                        repaired = resolved.mesh;
                        report.self_intersections_resolved = true;
                    }
                    Err(_) => {}
                }
            }
            _ => {}
        }
    }
    report.closed = watertight(&repaired);
    report.open_edges = open_edges(&repaired);
    report.non_manifold_edges = non_manifold_edges(&repaired);
    (repaired, report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ogeom::algo::make_box;
    use ogeom::io::stl;
    use ogeom::math::{Direction, Frame, Point};
    use ogeom::mesh::{Deflection, triangulate};

    fn block() -> Triangulation {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/samples/block.stl");
        let bytes = std::fs::read(path).expect("the sample block is committed");
        stl::read(&bytes, Tolerances::millimetres()).expect("the block reads")
    }

    fn box_mesh(origin: Point, size: (f64, f64, f64)) -> Triangulation {
        let mut document = ogeom::doc::Document::new();
        let frame = Frame::new(
            origin,
            Direction::Z,
            Direction::X,
            Tolerances::millimetres(),
        )
        .unwrap();
        let built = make_box(document.model_mut(), frame, size, Tolerances::millimetres()).unwrap();
        triangulate(
            document.model(),
            &built.shape,
            Deflection::default(),
            Tolerances::millimetres(),
        )
        .unwrap()
    }

    fn join(outer: Triangulation, mut inner: Triangulation, inward: bool) -> Triangulation {
        let offset = outer.positions.len() as u32;
        let mut mesh = outer;
        mesh.positions.append(&mut inner.positions);
        for triangle in &inner.triangles {
            let mut triangle = triangle.map(|index| index + offset);
            if inward {
                triangle.swap(1, 2);
            }
            mesh.triangles.push(triangle);
        }
        mesh
    }

    #[test]
    fn keeps_a_cavity_facing_into_the_cavity() {
        let outer = box_mesh(Point::new(0.0, 0.0, 0.0), (40.0, 40.0, 40.0));
        let inner = box_mesh(Point::new(10.0, 10.0, 10.0), (20.0, 20.0, 20.0));
        let mut mesh = join(outer, inner, true);
        assert!(watertight(&mesh));
        assert!(
            (mesh.volume() - (64_000.0 - 8_000.0)).abs() < 1e-6,
            "{}",
            mesh.volume()
        );
        // The hollow part's cavity already faces the right way: nothing turns.
        assert_eq!(orient(&mut mesh), 0);
        assert!(
            (mesh.volume() - (64_000.0 - 8_000.0)).abs() < 1e-6,
            "{}",
            mesh.volume()
        );
    }

    #[test]
    fn turns_an_inside_out_solid_outward() {
        let mut mesh = box_mesh(Point::new(0.0, 0.0, 0.0), (40.0, 40.0, 40.0));
        for triangle in &mut mesh.triangles {
            triangle.swap(1, 2);
        }
        assert!(watertight(&mesh));
        assert!(mesh.volume() < 0.0);
        assert_eq!(orient(&mut mesh), 12);
        assert!((mesh.volume() - 64_000.0).abs() < 1e-6, "{}", mesh.volume());
    }

    #[test]
    fn fills_a_large_planar_opening_flat() {
        // Two triangles of the block's top make a four-edge rectangular
        // opening spanning the part. Repair must close it in its plane, not
        // fair a dome across it (which recognition then splits into tilted
        // planes).
        let mut mesh = block();
        let top = mesh
            .triangles
            .iter()
            .position(|triangle| {
                triangle
                    .iter()
                    .all(|&index| (mesh.positions[index as usize].z - 20.0).abs() < 1e-9)
            })
            .expect("the block has a top facet");
        let first = mesh.triangles[top];
        let shared = mesh
            .triangles
            .iter()
            .enumerate()
            .find(|(index, triangle)| {
                *index != top
                    && triangle
                        .iter()
                        .filter(|value| first.contains(value))
                        .count()
                        == 2
                    && triangle
                        .iter()
                        .all(|&index| (mesh.positions[index as usize].z - 20.0).abs() < 1e-9)
            })
            .map(|(index, _)| index)
            .expect("the block's top has a neighbouring facet");
        let removed = [first, mesh.triangles[shared]];
        let vertices = mesh.positions.len();
        mesh.triangles
            .retain(|triangle| !removed.contains(triangle));
        assert!(!watertight(&mesh));
        let (repaired, report) = repair(&mesh, 1e-6, 53.85, Tolerances::millimetres());
        assert!(report.closed, "{report:?}");
        assert_eq!(report.holes_filled, 1);
        // A flat fill of the four-edge opening is two triangles on its own
        // corners; a fairing would add and lift vertices.
        assert_eq!(repaired.positions.len(), vertices);
        assert_eq!(repaired.triangles.len(), mesh.triangles.len() + 2);
        assert!(
            repaired
                .positions
                .iter()
                .all(|point| point.z <= 20.0 + 1e-6),
            "the patch left the opening's plane"
        );
    }

    #[test]
    fn fills_one_missing_block_facet() {
        let mut mesh = block();
        mesh.triangles.remove(0);
        assert!(!watertight(&mesh));
        let (repaired, report) = repair(&mesh, 1e-6, 53.85, Tolerances::millimetres());
        assert!(report.closed, "{report:?}");
        assert_eq!(report.holes_filled, 1);
        assert_eq!(repaired.triangles.len(), 12);
    }

    #[test]
    fn drops_duplicate_and_degenerate_triangles() {
        let mesh = block();
        let mut duplicate = mesh.clone();
        duplicate.triangles.push(duplicate.triangles[0]);
        let (cleaned, degenerate, duplicates, _) = clean(&duplicate, 1e-6);
        assert_eq!((degenerate, duplicates), (0, 1));
        assert_eq!(cleaned.triangles.len(), 12);

        let mut degenerate_mesh = mesh.clone();
        degenerate_mesh.triangles.push([0, 0, 0]);
        let (cleaned, degenerate, duplicates, _) = clean(&degenerate_mesh, 1e-6);
        assert_eq!((degenerate, duplicates), (1, 0));
        assert_eq!(cleaned.triangles.len(), 12);
    }

    #[test]
    fn cancels_zero_thickness_wall_and_repairs_winding() {
        let mesh = block();
        let mut folded = mesh.clone();
        folded.triangles.push([0, 1, 2]);
        folded.triangles.push([0, 2, 1]);
        let (cleaned, _, duplicates, _) = clean(&folded, 1e-6);
        assert_eq!(duplicates, 2);
        assert!(watertight(&cleaned));

        let mut reversed = mesh.clone();
        reversed.triangles[0].swap(1, 2);
        reversed.triangles[3].swap(1, 2);
        let (cleaned, _, _, flipped) = clean(&reversed, 1e-6);
        assert!(flipped >= 2, "{flipped}");
        assert!(watertight(&cleaned));
    }

    #[test]
    fn removes_a_dangling_fin() {
        let mut mesh = block();
        let index = mesh.positions.len() as u32;
        mesh.positions
            .push(ogeom::math::Point::new(20.0, 20.0, 25.0));
        mesh.triangles
            .push([mesh.triangles[0][0], mesh.triangles[0][1], index]);
        assert!(!watertight(&mesh));
        let (repaired, report) = repair(&mesh, 1e-6, 53.85, Tolerances::millimetres());
        assert!(report.closed, "{report:?}");
        assert_eq!(report.flaps_removed, 1);
        assert_eq!(repaired.triangles.len(), 12);
    }

    #[test]
    fn stitches_t_junction_cracks() {
        // Split one triangle's long edge at a point the neighbour already
        // has: the mesh is geometrically closed but topologically open.
        let mut mesh = block();
        let triangle = mesh.triangles[0];
        let [a, b] = [triangle[0], triangle[1]].map(|index| mesh.positions[index as usize]);
        let middle = a.lerp(b, 0.5);
        let index = mesh.positions.len() as u32;
        mesh.positions.push(middle);
        mesh.triangles[0] = [triangle[0], index, triangle[2]];
        mesh.triangles.push([index, triangle[1], triangle[2]]);
        assert!(!watertight(&mesh));
        let (repaired, report) = repair(&mesh, 1e-6, 53.85, Tolerances::millimetres());
        assert!(report.closed, "{report:?}");
        assert!(report.border_stitched);
        assert!(watertight(&repaired));
    }
}
