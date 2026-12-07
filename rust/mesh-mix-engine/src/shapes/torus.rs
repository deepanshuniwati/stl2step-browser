//! A whole closed torus.
//!
//! A full torus's vertices cover every angle round its axis and every angle
//! round its tube, so the direction they spread least along is the axis. With
//! the axis known, the distance from it (`rho`) and the height along it (`z`)
//! put every vertex on one circle in the (rho, z) plane: that circle's centre
//! and radius are the torus's two radii. The fit is refined by Gauss-Newton on
//! the same residuals and then checked against every vertex, because a fit
//! that is merely close is not a primitive.

use ogeom::algo::{MeshSolid, make_torus};
use ogeom::core::Tolerances;
use ogeom::doc::Document;
use ogeom::math::{Direction, Frame, Point, Vector};
use ogeom::topo::Triangulation;

use super::ShapeKind;

/// Vertices used to fit. A full torus is covered by a strided sample just as
/// well as by every vertex it has, and the final check still visits all of them.
const FIT_POINTS: usize = 4096;
/// Two axis tilts, two centre moves across the axis, one along it, and the two
/// radii: the seven numbers that place a torus.
const PARAMETERS: usize = 7;
const MAX_STEPS: usize = 40;

struct Fit {
    axis: Vector,
    centre: Point,
    major: f64,
    minor: f64,
}

impl Fit {
    /// Distance from `point` to the fitted surface, zero on it.
    fn residual(&self, point: Point) -> f64 {
        let from_centre = point - self.centre;
        let z = from_centre.dot(self.axis);
        let rho = (from_centre - self.axis * z).magnitude();
        (rho - self.major).hypot(z) - self.minor
    }

    /// The outward unit normal of the fitted ring torus at `point`.
    fn normal(&self, point: Point) -> Vector {
        let from_centre = point - self.centre;
        let z = from_centre.dot(self.axis);
        let radial = from_centre - self.axis * z;
        let rho = radial.magnitude();
        let radial = if rho > 0.0 {
            radial / rho
        } else {
            Vector::ZERO
        };
        radial * ((rho - self.major) / self.minor) + self.axis * (z / self.minor)
    }
}

pub(crate) fn detect(
    mesh: &Triangulation,
    tol: Tolerances,
) -> Option<(ShapeKind, Document, MeshSolid)> {
    if !mesh.is_closed() || mesh.positions.len() < PARAMETERS + 1 || mesh.triangles.len() < 4 {
        return None;
    }
    if mesh.positions.iter().any(|point| !finite(*point))
        || mesh
            .triangles
            .iter()
            .flatten()
            .any(|&index| index as usize >= mesh.positions.len())
    {
        return None;
    }
    let volume = mesh.volume();
    if !volume.is_finite() || volume <= 0.0 {
        return None;
    }

    let fit = fit_torus(&mesh.positions, tol)?;
    // A ring torus has a hole; the horn and spindle cases are different
    // surfaces, and a spindle one is not something this detector may claim.
    if !(fit.major > fit.minor + tol.approximation()) {
        return None;
    }
    let tolerance = vertex_tolerance(&mesh.positions, tol);
    if mesh
        .positions
        .iter()
        .any(|&point| fit.residual(point).abs() > tolerance)
    {
        return None;
    }
    if !winding_matches(mesh, &fit) {
        return None;
    }

    let direction = Direction::new(fit.axis, tol).ok()?;
    let frame = Frame::about(fit.centre, direction);
    let mut document = Document::new();
    let built = make_torus(document.model_mut(), frame, fit.major, fit.minor, tol).ok()?;
    let (document, solid) = super::wrap(document, built.shape, mesh.triangles.len(), 1, 1);
    Some(("torus", document, solid))
}

/// The fitted surface's tolerance: the kernel's fitting accuracy, plus the
/// grid a binary STL's 32-bit coordinates can put a vertex on. Exact geometry
/// pays only the first; a file whose coordinates are all `f32`-exact is taken
/// at the file's own precision, which is still a fraction of a micron for a
/// part of ordinary size.
fn vertex_tolerance(points: &[Point], tol: Tolerances) -> f64 {
    let mut largest = 0.0_f64;
    let mut f32_exact = true;
    for point in points {
        for value in [point.x, point.y, point.z] {
            largest = largest.max(value.abs());
            if f64::from(value as f32) != value {
                f32_exact = false;
            }
        }
    }
    let encoding = if f32_exact { largest * 2.0e-7 } else { 0.0 };
    tol.approximation().max(encoding).max(1.0e-9)
}

fn finite(point: Point) -> bool {
    point.x.is_finite() && point.y.is_finite() && point.z.is_finite()
}

fn fit_torus(points: &[Point], tol: Tolerances) -> Option<Fit> {
    let (centre, axis) = principal_axis(points)?;
    let (e1, e2) = perpendicular_basis(axis, tol)?;
    let (major, minor) = initial_radii(points, centre, axis)?;
    let mut params = [0.0; PARAMETERS];
    params[5] = major;
    params[6] = minor;

    let sample = sample_points(points, FIT_POINTS);
    let params = refine(&sample, centre, axis, e1, e2, params)?;

    let direction = (axis + e1 * params[0] + e2 * params[1])
        .normalized(tol)
        .ok()?;
    let centre = centre + e1 * params[2] + e2 * params[3] + direction * params[4];
    let major = params[5];
    let minor = params[6];
    if !major.is_finite() || !minor.is_finite() || major <= 0.0 || minor <= 0.0 {
        return None;
    }
    Some(Fit {
        axis: direction,
        centre,
        major,
        minor,
    })
}

/// The centre of the vertices and the direction they spread least along.
fn principal_axis(points: &[Point]) -> Option<(Point, Vector)> {
    let count = points.len() as f64;
    let mut sum = Vector::ZERO;
    for point in points {
        sum += point.to_vector();
    }
    let centre = Point::ORIGIN + sum * (1.0 / count);

    let mut covariance = [[0.0; 3]; 3];
    for point in points {
        let offset = *point - centre;
        let value = [offset.x, offset.y, offset.z];
        for row in 0..3 {
            for column in 0..3 {
                covariance[row][column] += value[row] * value[column];
            }
        }
    }
    for row in &mut covariance {
        for value in row {
            *value /= count;
        }
    }
    let axis = smallest_eigenvector(covariance)?;
    Some((centre, axis))
}

fn perpendicular_basis(axis: Vector, tol: Tolerances) -> Option<(Vector, Vector)> {
    // Cross with whichever world axis the torus axis leans on least, so the
    // cross product cannot vanish.
    let helper = if axis.x.abs() <= axis.y.abs() && axis.x.abs() <= axis.z.abs() {
        Vector::new(1.0, 0.0, 0.0)
    } else if axis.y.abs() <= axis.z.abs() {
        Vector::new(0.0, 1.0, 0.0)
    } else {
        Vector::new(0.0, 0.0, 1.0)
    };
    let e1 = axis.cross(helper).normalized(tol).ok()?;
    let e2 = axis.cross(e1).normalized(tol).ok()?;
    Some((e1, e2))
}

fn initial_radii(points: &[Point], centre: Point, axis: Vector) -> Option<(f64, f64)> {
    let major = points
        .iter()
        .map(|point| {
            let offset = *point - centre;
            let z = offset.dot(axis);
            (offset - axis * z).magnitude()
        })
        .sum::<f64>()
        / points.len() as f64;
    let minor = (points
        .iter()
        .map(|point| {
            let offset = *point - centre;
            let z = offset.dot(axis);
            let rho = (offset - axis * z).magnitude();
            (rho - major).powi(2) + z * z
        })
        .sum::<f64>()
        / points.len() as f64)
        .sqrt();
    if !major.is_finite() || !minor.is_finite() || major <= 0.0 || minor <= 0.0 {
        return None;
    }
    Some((major, minor))
}

fn sample_points(points: &[Point], limit: usize) -> Vec<Point> {
    if points.len() <= limit {
        return points.to_vec();
    }
    let stride = points.len().div_ceil(limit);
    points.iter().step_by(stride).copied().collect()
}

/// Gauss-Newton on the seven torus parameters, with a backtracking line search
/// so a poor start cannot make the fit worse. The residuals are the signed
/// distances to the profile circle in the (rho, z) half-plane.
fn refine(
    points: &[Point],
    centre: Point,
    axis: Vector,
    e1: Vector,
    e2: Vector,
    mut params: [f64; PARAMETERS],
) -> Option<[f64; PARAMETERS]> {
    let mut residuals = evaluate(points, &params, centre, axis, e1, e2);
    let mut cost = residuals.iter().map(|value| value * value).sum::<f64>();
    if !cost.is_finite() {
        return None;
    }

    for _ in 0..MAX_STEPS {
        if cost == 0.0 {
            break;
        }
        let mut jacobian = vec![[0.0; PARAMETERS]; points.len()];
        for parameter in 0..PARAMETERS {
            let step = 1.0e-7 * params[parameter].abs().max(1.0);
            let mut nudged = params;
            nudged[parameter] += step;
            let shifted = evaluate(points, &nudged, centre, axis, e1, e2);
            for (row, value) in shifted.iter().enumerate() {
                jacobian[row][parameter] = (value - residuals[row]) / step;
            }
        }

        let mut normal = [[0.0; PARAMETERS]; PARAMETERS];
        let mut gradient = [0.0; PARAMETERS];
        for row in 0..points.len() {
            for column in 0..PARAMETERS {
                gradient[column] += jacobian[row][column] * residuals[row];
                for other in 0..PARAMETERS {
                    normal[column][other] += jacobian[row][column] * jacobian[row][other];
                }
            }
        }
        let step = solve(normal, gradient.map(|value| -value))?;

        let mut scale = 1.0;
        let mut accepted = None;
        for _ in 0..30 {
            let mut candidate = params;
            for parameter in 0..PARAMETERS {
                candidate[parameter] += step[parameter] * scale;
            }
            let candidate_residuals = evaluate(points, &candidate, centre, axis, e1, e2);
            let candidate_cost = candidate_residuals
                .iter()
                .map(|value| value * value)
                .sum::<f64>();
            if candidate_cost.is_finite() && candidate_cost < cost {
                accepted = Some((candidate, candidate_residuals, candidate_cost));
                break;
            }
            scale *= 0.5;
        }
        let Some((candidate, candidate_residuals, candidate_cost)) = accepted else {
            break;
        };
        params = candidate;
        residuals = candidate_residuals;
        cost = candidate_cost;
        if step
            .iter()
            .map(|value| (value * scale).abs())
            .fold(0.0_f64, f64::max)
            < 1.0e-12
        {
            break;
        }
    }
    Some(params)
}

fn evaluate(
    points: &[Point],
    params: &[f64; PARAMETERS],
    centre: Point,
    axis: Vector,
    e1: Vector,
    e2: Vector,
) -> Vec<f64> {
    let raw = axis + e1 * params[0] + e2 * params[1];
    let length = raw.magnitude();
    let direction = if length > 0.0 { raw / length } else { axis };
    let centre = centre + e1 * params[2] + e2 * params[3] + direction * params[4];
    let major = params[5];
    let minor = params[6];
    points
        .iter()
        .map(|point| {
            let offset = *point - centre;
            let z = offset.dot(direction);
            let rho = (offset - direction * z).magnitude();
            (rho - major).hypot(z) - minor
        })
        .collect()
}

fn solve(
    mut matrix: [[f64; PARAMETERS]; PARAMETERS],
    mut rhs: [f64; PARAMETERS],
) -> Option<[f64; PARAMETERS]> {
    let scale = matrix
        .iter()
        .flatten()
        .fold(0.0_f64, |largest, value| largest.max(value.abs()));
    if !scale.is_finite() || scale == 0.0 {
        return None;
    }
    for column in 0..PARAMETERS {
        let mut pivot = column;
        for row in column + 1..PARAMETERS {
            if matrix[row][column].abs() > matrix[pivot][column].abs() {
                pivot = row;
            }
        }
        if matrix[pivot][column].abs() <= scale * 1.0e-18 {
            return None;
        }
        if pivot != column {
            matrix.swap(column, pivot);
            rhs.swap(column, pivot);
        }
        for row in column + 1..PARAMETERS {
            let factor = matrix[row][column] / matrix[column][column];
            if factor == 0.0 {
                continue;
            }
            for other in column..PARAMETERS {
                matrix[row][other] -= factor * matrix[column][other];
            }
            rhs[row] -= factor * rhs[column];
        }
    }
    let mut answer = [0.0; PARAMETERS];
    for row in (0..PARAMETERS).rev() {
        let mut value = rhs[row];
        for column in row + 1..PARAMETERS {
            value -= matrix[row][column] * answer[column];
        }
        answer[row] = value / matrix[row][row];
    }
    if answer.iter().any(|value| !value.is_finite()) {
        return None;
    }
    Some(answer)
}

/// The fit's outward normals and the mesh's winding must agree everywhere.
fn winding_matches(mesh: &Triangulation, fit: &Fit) -> bool {
    if mesh.normals.len() == mesh.positions.len() {
        for (point, normal) in mesh.positions.iter().zip(&mesh.normals) {
            if fit.normal(*point).dot(*normal) <= 0.0 {
                return false;
            }
        }
    }
    for triangle in &mesh.triangles {
        let [a, b, c] = triangle.map(|index| mesh.positions[index as usize]);
        let cross = (b - a).cross(c - a);
        let area = cross.magnitude();
        if area == 0.0 {
            continue;
        }
        let centre = Point::new(
            (a.x + b.x + c.x) / 3.0,
            (a.y + b.y + c.y) / 3.0,
            (a.z + b.z + c.z) / 3.0,
        );
        let normal = fit.normal(centre);
        if cross.dot(normal) < -1.0e-9 * area * normal.magnitude() {
            return false;
        }
    }
    true
}

/// The eigenvector of a symmetric 3x3 matrix with the smallest eigenvalue,
/// by cyclic Jacobi rotations. The matrix is a covariance, so this is the
/// direction its points spread least along.
fn smallest_eigenvector(mut matrix: [[f64; 3]; 3]) -> Option<Vector> {
    let mut vectors = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let scale = matrix
        .iter()
        .flatten()
        .fold(0.0_f64, |largest, value| largest.max(value.abs()))
        .max(f64::MIN_POSITIVE);
    for _ in 0..64 {
        let (mut p, mut q, mut largest) = (0, 1, matrix[0][1].abs());
        for (row, column) in [(0, 2), (1, 2)] {
            if matrix[row][column].abs() > largest {
                p = row;
                q = column;
                largest = matrix[row][column].abs();
            }
        }
        if largest <= scale * 1.0e-15 {
            break;
        }
        let off = matrix[p][q];
        if off == 0.0 {
            break;
        }
        let theta = (matrix[q][q] - matrix[p][p]) / (2.0 * off);
        let t = if theta >= 0.0 {
            1.0 / (theta + (theta * theta + 1.0).sqrt())
        } else {
            -1.0 / (-theta + (theta * theta + 1.0).sqrt())
        };
        let cosine = 1.0 / (t * t + 1.0).sqrt();
        let sine = t * cosine;
        let diagonal_p = matrix[p][p];
        let diagonal_q = matrix[q][q];
        matrix[p][p] = diagonal_p - t * off;
        matrix[q][q] = diagonal_q + t * off;
        matrix[p][q] = 0.0;
        matrix[q][p] = 0.0;
        for other in 0..3 {
            if other == p || other == q {
                continue;
            }
            let value_p = matrix[other][p];
            let value_q = matrix[other][q];
            matrix[other][p] = cosine * value_p - sine * value_q;
            matrix[p][other] = matrix[other][p];
            matrix[other][q] = sine * value_p + cosine * value_q;
            matrix[q][other] = matrix[other][q];
        }
        for row in &mut vectors {
            let value_p = row[p];
            let value_q = row[q];
            row[p] = cosine * value_p - sine * value_q;
            row[q] = sine * value_p + cosine * value_q;
        }
    }

    let eigenvalues = [matrix[0][0], matrix[1][1], matrix[2][2]];
    let mut smallest = 0;
    for index in 1..3 {
        if eigenvalues[index] < eigenvalues[smallest] {
            smallest = index;
        }
    }
    let axis = Vector::new(
        vectors[0][smallest],
        vectors[1][smallest],
        vectors[2][smallest],
    );
    let magnitude = axis.magnitude();
    if !magnitude.is_finite() || magnitude <= 0.0 {
        return None;
    }
    Some(axis / magnitude)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ogeom::algo::{make_box, make_cone, make_cylinder, make_sphere};
    use ogeom::geom::SurfaceGeometry;
    use ogeom::mesh::Deflection;
    use ogeom::topo::{ShapeType, explore_unique};

    const T: Tolerances = Tolerances::millimetres();

    fn tessellate(document: &Document, shape: &ogeom::topo::Shape) -> Triangulation {
        ogeom::mesh::triangulate(document.model(), shape, Deflection::default(), T)
            .expect("the primitive triangulates")
    }

    fn torus_mesh(
        centre: Point,
        axis: Vector,
        major: f64,
        minor: f64,
    ) -> (Document, Triangulation) {
        let reference = if axis.x.abs() < 0.9 {
            Vector::new(1.0, 0.0, 0.0)
        } else {
            Vector::new(0.0, 1.0, 0.0)
        };
        let frame = Frame::new(
            centre,
            Direction::new(axis, T).expect("axis is a direction"),
            Direction::new(reference, T).expect("reference is a direction"),
            T,
        )
        .expect("frame");
        let mut document = Document::new();
        let built = make_torus(document.model_mut(), frame, major, minor, T).expect("torus builds");
        let mesh = tessellate(&document, &built.shape);
        (document, mesh)
    }

    fn detected_torus(mesh: &Triangulation) -> (Document, MeshSolid) {
        let (kind, out_document, solid) = detect(mesh, T).expect("the torus is detected");
        assert_eq!(kind, "torus");
        assert_eq!(solid.report.faces, 1);
        assert_eq!(solid.report.curved_faces, 1);
        assert_eq!(solid.report.triangles, mesh.triangles.len());
        assert!(solid.closed);
        assert_eq!(
            explore_unique(out_document.model(), &solid.shape, ShapeType::Face)
                .expect("faces explore")
                .len(),
            1
        );
        (out_document, solid)
    }

    fn built_torus(document: &Document, solid: &MeshSolid) -> (Point, Vector, f64, f64) {
        let faces =
            explore_unique(document.model(), &solid.shape, ShapeType::Face).expect("faces explore");
        let face = document
            .model()
            .node(&faces[0])
            .expect("face node")
            .data()
            .as_face()
            .expect("face data");
        let surface = document
            .model()
            .geometry()
            .surface(face.surface)
            .expect("face surface");
        let SurfaceGeometry::Torus(torus) = surface else {
            panic!("the fast path built {:?}, not a torus", surface);
        };
        let torus = torus.torus();
        (
            torus.centre(),
            torus.axis().direction.vector(),
            torus.major_radius(),
            torus.minor_radius(),
        )
    }

    #[test]
    fn detects_an_exact_torus() {
        let (_, mesh) = torus_mesh(Point::ORIGIN, Vector::Z, 12.0, 4.0);
        let (document, solid) = detected_torus(&mesh);
        let (centre, axis, major, minor) = built_torus(&document, &solid);
        assert!(centre.distance(Point::ORIGIN) < 1.0e-7, "{centre:?}");
        assert!(axis.dot(Vector::Z).abs() > 1.0 - 1.0e-9, "{axis:?}");
        assert!((major - 12.0).abs() < 1.0e-7, "{major}");
        assert!((minor - 4.0).abs() < 1.0e-7, "{minor}");
    }

    #[test]
    fn detects_a_translated_and_rotated_torus() {
        let centre = Point::new(7.0, -4.0, 3.0);
        let axis = Vector::new(1.0, 2.0, 3.0).normalized(T).expect("axis");
        let (_, mesh) = torus_mesh(centre, axis, 12.0, 4.0);
        let (document, solid) = detected_torus(&mesh);
        let (found_centre, found_axis, major, minor) = built_torus(&document, &solid);
        assert!(found_centre.distance(centre) < 1.0e-7, "{found_centre:?}");
        assert!(found_axis.dot(axis).abs() > 1.0 - 1.0e-9, "{found_axis:?}");
        assert!((major - 12.0).abs() < 1.0e-7, "{major}");
        assert!((minor - 4.0).abs() < 1.0e-7, "{minor}");
    }

    #[test]
    fn detects_a_torus_far_from_the_origin() {
        let centre = Point::new(1.0e5, -2.0e5, 3.0e5);
        let axis = Vector::new(-2.0, 1.0, 0.5).normalized(T).expect("axis");
        let (_, mesh) = torus_mesh(centre, axis, 5.0, 2.0);
        let (document, solid) = detected_torus(&mesh);
        let (found_centre, found_axis, major, minor) = built_torus(&document, &solid);
        assert!(found_centre.distance(centre) < 1.0e-5, "{found_centre:?}");
        assert!(found_axis.dot(axis).abs() > 1.0 - 1.0e-9, "{found_axis:?}");
        assert!((major - 5.0).abs() < 1.0e-6, "{major}");
        assert!((minor - 2.0).abs() < 1.0e-6, "{minor}");
    }

    #[test]
    fn detects_a_range_of_radii() {
        for (major, minor) in [(2.0, 1.0), (100.0, 1.0), (1.2, 1.0)] {
            let (_, mesh) = torus_mesh(Point::ORIGIN, Vector::Y, major, minor);
            let (document, solid) = detected_torus(&mesh);
            let (_, _, found_major, found_minor) = built_torus(&document, &solid);
            assert!(
                (found_major - major).abs() < 1.0e-5,
                "{major} -> {found_major}"
            );
            assert!(
                (found_minor - minor).abs() < 1.0e-5,
                "{minor} -> {found_minor}"
            );
        }
    }

    #[test]
    fn detects_a_coarse_torus() {
        let mut document = Document::new();
        let built =
            make_torus(document.model_mut(), Frame::WORLD, 12.0, 4.0, T).expect("torus builds");
        let coarse = Deflection {
            chord: 1.0,
            angular: 1.2,
            min_segments: 3,
            max_segments: 4096,
        };
        let mesh = ogeom::mesh::triangulate(document.model(), &built.shape, coarse, T)
            .expect("coarse torus triangulates");
        let (out_document, solid) = detected_torus(&mesh);
        let (_, _, major, minor) = built_torus(&out_document, &solid);
        assert!((major - 12.0).abs() < 1.0e-6, "{major}");
        assert!((minor - 4.0).abs() < 1.0e-6, "{minor}");
    }

    #[test]
    fn rejects_a_spindle_or_horn_torus() {
        for (major, minor) in [(2.0, 4.0), (4.0, 4.0)] {
            let (_, mesh) = torus_mesh(Point::ORIGIN, Vector::Z, major, minor);
            assert!(
                detect(&mesh, T).is_none(),
                "accepted major {major} minor {minor}"
            );
        }
    }

    #[test]
    fn rejects_a_perturbed_torus() {
        for offset in [1.0e-3, 0.5] {
            let (_, mut mesh) = torus_mesh(Point::ORIGIN, Vector::Z, 12.0, 4.0);
            mesh.positions[0] += Vector::new(offset, 0.0, 0.0);
            assert!(detect(&mesh, T).is_none(), "accepted a {offset} offset");
        }
    }

    #[test]
    fn rejects_a_sphere() {
        let mut document = Document::new();
        let built = make_sphere(document.model_mut(), Frame::WORLD, 10.0, T).expect("sphere");
        let mesh = tessellate(&document, &built.shape);
        assert!(detect(&mesh, T).is_none());
    }

    #[test]
    fn rejects_a_cylinder() {
        for (radius, height) in [(10.0, 20.0), (5.0, 200.0), (10.0, 1.0)] {
            let mut document = Document::new();
            let built = make_cylinder(document.model_mut(), Frame::WORLD, radius, height, T)
                .expect("cylinder");
            let mesh = tessellate(&document, &built.shape);
            assert!(
                detect(&mesh, T).is_none(),
                "accepted a cylinder of radius {radius} and height {height}"
            );
        }
    }

    #[test]
    fn rejects_a_cone() {
        let mut document = Document::new();
        let built =
            make_cone(document.model_mut(), Frame::WORLD, 10.0, 0.0, 20.0, T).expect("cone");
        let mesh = tessellate(&document, &built.shape);
        assert!(detect(&mesh, T).is_none());
    }

    #[test]
    fn rejects_a_box() {
        for size in [(40.0, 30.0, 20.0), (5.0, 200.0, 5.0)] {
            let mut document = Document::new();
            let built = make_box(document.model_mut(), Frame::WORLD, size, T).expect("box");
            let mesh = tessellate(&document, &built.shape);
            assert!(detect(&mesh, T).is_none(), "accepted a {size:?} box");
        }
    }

    #[test]
    fn rejects_an_open_torus() {
        let (_, mut mesh) = torus_mesh(Point::ORIGIN, Vector::Z, 12.0, 4.0);
        mesh.triangles.pop();
        assert!(detect(&mesh, T).is_none());
    }

    #[test]
    fn rejects_an_inward_wound_torus() {
        let (_, mut mesh) = torus_mesh(Point::ORIGIN, Vector::Z, 12.0, 4.0);
        for triangle in &mut mesh.triangles {
            triangle.swap(0, 2);
        }
        for normal in &mut mesh.normals {
            *normal = -*normal;
        }
        assert!(detect(&mesh, T).is_none());
    }

    #[test]
    fn rejects_a_torus_whose_normals_point_inward() {
        let (_, mut mesh) = torus_mesh(Point::ORIGIN, Vector::Z, 12.0, 4.0);
        for normal in &mut mesh.normals {
            *normal = -*normal;
        }
        assert!(detect(&mesh, T).is_none());
    }
}
