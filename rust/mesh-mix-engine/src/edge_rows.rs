//! Undirected edge incidence in compressed rows. Group by lower endpoint
//! with a counting pass, then sort only within each vertex's row. Preserve
//! every use (including repeated faces), its original winding and face ID.
pub(crate) struct EdgeRows {
    offsets: Vec<usize>,
    entries: Vec<EdgeUse>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) struct EdgeUse {
    high: u32,
    // Low bit records traversal from the higher vertex to the lower.
    directed_face: u32,
}

impl EdgeUse {
    pub fn face(self) -> usize {
        (self.directed_face >> 1) as usize
    }
    pub fn reversed(self) -> bool {
        self.directed_face & 1 != 0
    }
}

fn sides([a, b, c]: [u32; 3]) -> [(u32, u32); 3] {
    [(a, b), (b, c), (c, a)]
}

impl EdgeRows {
    pub fn new(vertex_count: usize, triangles: &[[u32; 3]]) -> Self {
        // The browser file limit is well below this. Never truncate a face ID.
        assert!(triangles.len() <= (u32::MAX as usize >> 1));
        let mut offsets = vec![0usize; vertex_count + 1];
        for &triangle in triangles {
            for (a, b) in sides(triangle) {
                offsets[a.min(b) as usize + 1] += 1;
            }
        }
        // Turn counts into write cursors one slot to the right. After
        // filling, each cursor is the end of that row.
        let mut total = 0;
        for cursor in &mut offsets[1..] {
            let count = *cursor;
            *cursor = total;
            total += count;
        }
        let mut entries = vec![EdgeUse::default(); total];
        for (face, &triangle) in triangles.iter().enumerate() {
            for (a, b) in sides(triangle) {
                let cursor = &mut offsets[a.min(b) as usize + 1];
                entries[*cursor] = EdgeUse {
                    high: a.max(b),
                    directed_face: 2 * face as u32 + u32::from(a > b),
                };
                *cursor += 1;
            }
        }
        for row in offsets.windows(2) {
            entries[row[0]..row[1]].sort_unstable();
        }
        Self { offsets, entries }
    }

    pub fn groups(&self) -> impl Iterator<Item = (u32, u32, &[EdgeUse])> {
        self.offsets.windows(2).enumerate().flat_map(|(low, row)| {
            self.entries[row[0]..row[1]]
                .chunk_by(|x, y| x.high == y.high)
                .map(move |owners| (low as u32, owners[0].high, owners))
        })
    }
}

impl EdgeRows {
    // Binary search keeps a fan with one very high-valence vertex from
    // making a walk over its incident faces quadratic.
    pub fn pair(&self, a: u32, b: u32) -> Option<[EdgeUse; 2]> {
        let low = a.min(b) as usize;
        let high = a.max(b);
        let row = &self.entries[self.offsets[low]..self.offsets[low + 1]];
        let start = row.partition_point(|entry| entry.high < high);
        let [first, second, rest @ ..] = &row[start..] else {
            return None;
        };
        (second.high == high && rest.first().is_none_or(|entry| entry.high != high))
            .then_some([*first, *second])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incidence_matches_global_sort_including_degenerate_and_nonmanifold_edges() {
        let mut triangles = vec![[3, 1, 2], [1, 3, 4], [3, 1, 5], [5, 1, 4], [7, 7, 8]];
        triangles.extend((10..1024).map(|i| [0, i, i + 1]));
        let rows = EdgeRows::new(1026, &triangles);
        let mut expected = Vec::new();
        for (face, &[a, b, c]) in triangles.iter().enumerate() {
            for (x, y) in [(a, b), (b, c), (c, a)] {
                expected.push((x.min(y), x.max(y), face, x > y));
            }
        }
        expected.sort_unstable();
        let mut actual = Vec::new();
        for (a, b, group) in rows.groups() {
            assert_eq!(
                rows.pair(b, a).as_ref().map(|pair| pair.as_slice()),
                (group.len() == 2).then_some(group)
            );
            actual.extend(group.iter().map(|e| (a, b, e.face(), e.reversed())));
        }
        assert_eq!(expected, actual);
        assert!(rows.pair(0, 2).is_none());
        assert!(rows.pair(1, 3).is_none());
        assert!(rows.pair(6, 7).is_none());
    }
}
