//! Detect dense meshes made from a small number of supporting planes.
use ogeom::math::{Point, Vector};
use ogeom::topo::Triangulation;

/// Keep the planar reconstruction attempt bounded. Typical machined plates
/// use only a handful of support planes even when densely tessellated.
const MAX_PLANES: usize = 24;
const MIN_NORMAL_DOT: f64 = 1.0 - 5e-7;

pub(crate) fn has_few_support_planes(mesh: &Triangulation, distance: f64) -> bool {
    let mut planes: Vec<(Point, Vector)> = Vec::with_capacity(MAX_PLANES);
    for triangle in &mesh.triangles {
        let [a, b, c] = triangle.map(|index| mesh.positions[index as usize]);
        let cross = (b - a).cross(c - a);
        let magnitude = cross.magnitude();
        if magnitude == 0.0 || !magnitude.is_finite() {
            return false;
        }
        let normal = cross / magnitude;
        if planes.iter().any(|&(origin, axis)| {
            normal.dot(axis).abs() >= MIN_NORMAL_DOT
                && [a, b, c]
                    .into_iter()
                    .all(|point| (point - origin).dot(axis).abs() <= distance)
        }) {
            continue;
        }
        if planes.len() == MAX_PLANES {
            return false;
        }
        planes.push((a, normal));
    }
    !planes.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ogeom::core::Tolerances;
    use ogeom::io::stl;

    #[test]
    fn recognizes_rotated_planes_and_rejects_a_tessellated_curve() {
        let tol = Tolerances::millimetres();
        let box_mesh = stl::read(
            include_bytes!(
                "../../../../web/tests/fixtures/output/playwright/box-primitive-rotated.stl"
            ),
            tol,
        )
        .unwrap();
        let torus = stl::read(
            include_bytes!("../../../../web/tests/fixtures/output/playwright/torus-2560.stl"),
            tol,
        )
        .unwrap();
        assert!(has_few_support_planes(&box_mesh, 0.00002));
        assert!(!has_few_support_planes(&torus, 0.00002));
    }
}
