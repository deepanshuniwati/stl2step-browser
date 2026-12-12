/// Bounds pass shared by ASCII and binary previews. Conversion still uses
/// the kernel reader for mesh construction, vertex welding and repair.
pub fn spans(bytes: &[u8]) -> Result<[f64; 3], &'static str> {
    let mut lower = [f64::INFINITY; 3];
    let mut upper = [f64::NEG_INFINITY; 3];
    let mut include = |point: [f64; 3]| {
        if !point.iter().all(|value| value.is_finite()) {
            return Err("The STL has a non-finite coordinate.");
        }
        for axis in 0..3 {
            lower[axis] = lower[axis].min(point[axis]);
            upper[axis] = upper[axis].max(point[axis]);
        }
        Ok(())
    };

    // Use the same length check as the kernel, including binary STLs whose
    // header starts with "solid".
    let binary = bytes.get(80..84).is_some_and(|count| {
        (u32::from_le_bytes(count.try_into().unwrap()) as usize)
            .checked_mul(50)
            .and_then(|length| length.checked_add(84))
            == Some(bytes.len())
    });
    if binary {
        for facet in bytes[84..].chunks_exact(50) {
            for corner in facet[12..48].chunks_exact(12) {
                include(std::array::from_fn(|axis| {
                    let at = axis * 4;
                    f64::from(f32::from_le_bytes(corner[at..at + 4].try_into().unwrap()))
                }))?;
            }
        }
    } else {
        let text = std::str::from_utf8(bytes).map_err(|_| "The input is not a valid STL.")?;
        let mut corners = [[0.0; 3]; 3];
        let mut count = 0;
        let mut in_facet = false;
        for line in text.lines() {
            let mut words = line.split_whitespace();
            match words.next() {
                Some("facet") => {
                    in_facet = true;
                    count = 0;
                }
                Some("vertex") if in_facet => {
                    let corner = corners
                        .get_mut(count)
                        .ok_or("An STL facet must have three vertices.")?;
                    let mut coords = words.filter_map(|word| word.parse::<f64>().ok());
                    for value in corner {
                        *value = coords
                            .next()
                            .ok_or("An STL vertex must have three coordinates.")?;
                    }
                    if coords.next().is_some() {
                        return Err("An STL vertex must have three coordinates.");
                    }
                    count += 1;
                }
                Some("endfacet") => {
                    if !in_facet || count != 3 {
                        return Err("An STL facet must have three vertices.");
                    }
                    for corner in corners {
                        include(corner)?;
                    }
                    in_facet = false;
                }
                _ => {}
            }
        }
        if in_facet {
            return Err("The STL ends part-way through a facet.");
        }
    }
    let spans = std::array::from_fn(|axis| upper[axis] - lower[axis]);
    if !spans.iter().all(|span| span.is_finite()) {
        return Err("The STL has no measurable dimensions.");
    }
    Ok(spans)
}

#[cfg(test)]
mod tests {
    use super::spans;

    #[test]
    fn ascii_bounds_ignore_normals_and_accept_scientific_notation() {
        let input = b"solid test\nfacet normal 1e99 0 0\nouter loop\nvertex -2 0 1e1\nvertex 3 .25 0\nvertex 1 0 0\nendloop\nendfacet\nendsolid test";
        assert_eq!(spans(input), Ok([5.0, 0.25, 10.0]));
        assert!(spans(b"facet normal 0 0 1\nvertex 0 0 0").is_err());
    }

    #[test]
    fn binary_bounds_ignore_normals_and_accept_solid_headers() {
        let mut stl = [0; 134];
        stl[..5].copy_from_slice(b"solid");
        stl[80] = 1;
        for (slot, value) in stl[96..132]
            .chunks_exact_mut(4)
            .zip([-2.0_f32, 0.0, 10.0, 3.0, 0.25, 0.0, 1.0, 0.0, 0.0])
        {
            slot.copy_from_slice(&value.to_le_bytes());
        }
        assert_eq!(spans(&stl), Ok([5.0, 0.25, 10.0]));
        assert!(spans(&stl[..133]).is_err());
    }
}
