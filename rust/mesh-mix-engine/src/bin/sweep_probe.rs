//! Throw-away probe for the Phase 4 swept-fillet research.
//!
//! It builds a few candidate exact shapes from the STL fixtures and prints
//! face counts, volumes and (where asked) writes a STEP for the judge. It is
//! not part of the engine: `lib.rs`, `shapes` and the detectors are untouched.
//!
//! ```text
//! sweep_probe cyl-sheet
//! sweep_probe cyl-faces
//! sweep_probe cam-sheet  tests/models/cad_cam_fillet.stl
//! sweep_probe cam-faces  tests/models/cad_cam_fillet.stl
//! sweep_probe tube-sub
//! ```

use std::collections::HashMap;
use std::env;
use std::fs;
use std::process::ExitCode;

use ogeom::algo::{
    baked_shape, face_normal, make_box, make_cylinder, make_edge, make_edge_between, make_face,
    make_face_with_pcurves, make_polygon, make_prism, make_solid, make_vertex, make_wire,
    make_wire_welded, sew, surface_properties, volume_properties,
};
use ogeom::core::Tolerances;
use ogeom::doc::Document;
use ogeom::fillet::{fillet_faces, fillet_sheet_edges};
use ogeom::geom::{
    BSplineCurve, BSplineSurface, CircleCurve, Curve, Curve3d as _, LineCurve, PlaneSurface,
    SurfaceGeometry,
};
use ogeom::math::{Circle, ControlGrid, Direction, Frame, Plane, Point, Vector};
use ogeom::mesh::Deflection;
use ogeom::topo::{Model, Shape, ShapeType, Triangulation, explore_unique};

use std::f64::consts::TAU;

type AnyError = Box<dyn std::error::Error>;

fn faces(model: &Model, shape: &Shape) -> Result<Vec<Shape>, AnyError> {
    Ok(explore_unique(model, shape, ShapeType::Face)?)
}

fn shell(model: &Model, shape: &Shape) -> Result<Shape, AnyError> {
    let shells = explore_unique(model, shape, ShapeType::Shell)?;
    match shells.as_slice() {
        [one] => Ok(one.clone()),
        _ => Err(format!("{} shells, expected one", shells.len()).into()),
    }
}

fn face_with_normal(
    model: &Model,
    shape: &Shape,
    want: Vector,
    tol: Tolerances,
) -> Result<Shape, AnyError> {
    for face in faces(model, shape)? {
        let (_, normal) = face_normal(model, &face, tol)?;
        if normal.dot(want) > 0.999 {
            return Ok(face);
        }
    }
    Err("no face with that normal".into())
}

fn cut_shape(
    model: &mut Model,
    solid: &Shape,
    tool: &Shape,
    tol: Tolerances,
) -> Result<Shape, AnyError> {
    match ogeom::boolean::cut_seated(model, solid, tool, tol) {
        Ok(built) => {
            println!("cut: seated");
            return Ok(built.shape);
        }
        Err(error) => println!("cut_seated: {error}"),
    }
    match ogeom::boolean::cut_fuzzy(model, solid, tool, 1e-4, tol) {
        Ok(built) => {
            println!("cut: fuzzy 1e-4");
            return Ok(built.shape);
        }
        Err(error) => println!("cut_fuzzy: {error}"),
    }
    match ogeom::boolean::cut(model, solid, tool, tol) {
        Ok(built) => {
            println!("cut: exact");
            Ok(built.shape)
        }
        Err(error) => Err(error.into()),
    }
}

fn volume(model: &Model, shape: &Shape, tol: Tolerances) -> Result<f64, AnyError> {
    Ok(volume_properties(model, shape, Deflection::default(), tol)?.mass)
}

fn area(model: &Model, shape: &Shape, tol: Tolerances) -> Result<f64, AnyError> {
    Ok(surface_properties(model, shape, Deflection::default(), tol)?.mass)
}

fn report(model: &Model, shape: &Shape, label: &str, tol: Tolerances) -> Result<(), AnyError> {
    let faces = faces(model, shape)?;
    let mut planes = 0;
    let mut curved = 0;
    for face in &faces {
        let Some(data) = model.node(face).and_then(|n| n.data().as_face()) else {
            continue;
        };
        match model.geometry().surface(data.surface) {
            Some(SurfaceGeometry::Plane(_)) => planes += 1,
            Some(_) => curved += 1,
            None => {}
        }
    }
    println!(
        "{label}: kind={:?} faces={} ({planes} plane, {curved} curved) volume={:.6} area={:.6}",
        model.kind_of(shape)?,
        faces.len(),
        volume(model, shape, tol)?,
        area(model, shape, tol)?,
    );
    Ok(())
}

fn write_step(
    document: &mut Document,
    shape: &Shape,
    path: &str,
    tol: Tolerances,
) -> Result<(), AnyError> {
    document.add_part("sweep probe", shape.clone());
    let text = ogeom::io::write_step(document, tol)?;
    fs::write(path, text)?;
    println!("wrote {path}");
    Ok(())
}

/// A cylinder of radius 5 and height 10 about +Z, from a circle edge.
fn cylinder(document: &mut Document, tol: Tolerances) -> Result<Shape, AnyError> {
    let frame = Frame::new(Point::ORIGIN, Direction::Z, Direction::X, tol)?;
    Ok(make_cylinder(document.model_mut(), frame, 5.0, 10.0, tol)?.shape)
}

/// A prism over a circle, so the side is an extrusion rather than a cylinder.
fn circle_prism(document: &mut Document, tol: Tolerances) -> Result<Shape, AnyError> {
    let frame = Frame::new(Point::ORIGIN, Direction::Z, Direction::X, tol)?;
    let circle = ogeom::geom::CircleCurve::new(ogeom::math::Circle::new(frame, 5.0, tol)?);
    let edge = make_edge(document.model_mut(), Curve::Circle(circle), (0.0, TAU), tol)?.shape;
    let plane = Plane::through(Point::ORIGIN, Direction::Z);
    let wire = make_wire(document.model_mut(), &[edge], tol)?.shape;
    let face = make_face(
        document.model_mut(),
        PlaneSurface::new(plane).into(),
        &[wire],
        tol,
    )?
    .shape;
    Ok(make_prism(
        document.model_mut(),
        &face,
        Vector::new(0.0, 0.0, 10.0),
        tol,
    )?
    .shape)
}

fn cyl_sheet() -> Result<(), AnyError> {
    let tol = Tolerances::millimetres();
    let mut document = Document::new();
    let solid = cylinder(&mut document, tol)?;
    let model = document.model_mut();
    report(model, &solid, "prism before", tol)?;
    let shell = shell(model, &solid)?;
    let top = face_with_normal(model, &shell, Vector::new(0.0, 0.0, 1.0), tol)?;
    let rim = explore_unique(model, &top, ShapeType::Edge)?;
    println!("top rim edges: {}", rim.len());
    let rounded = fillet_sheet_edges(model, &shell, &rim, 1.5, tol)?.shape;
    report(model, &rounded, "cylinder fillet_sheet_edges", tol)?;
    let made = make_solid(model, &[rounded])?.shape;
    report(model, &made, "cylinder solid", tol)?;
    Ok(())
}

fn cyl_faces() -> Result<(), AnyError> {
    let tol = Tolerances::millimetres();
    let mut document = Document::new();
    let solid = cylinder(&mut document, tol)?;
    let model = document.model_mut();
    let shell = shell(model, &solid)?;
    let all = faces(model, &solid)?;
    let top = face_with_normal(model, &shell, Vector::new(0.0, 0.0, 1.0), tol)?;
    let bottom = face_with_normal(model, &shell, Vector::new(0.0, 0.0, -1.0), tol)?;
    let side = all
        .iter()
        .find(|f| {
            !f.is_same(&top)
                && !f.is_same(&bottom)
                && matches!(
                    model
                        .node(f)
                        .and_then(|n| n.data().as_face())
                        .and_then(|d| model.geometry().surface(d.surface)),
                    Some(SurfaceGeometry::Cylinder(_))
                )
        })
        .cloned()
        .ok_or("no cylinder side")?;
    println!("side kind check");
    let built = fillet_faces(model, &side, &top, 1.5, true, tol)?;
    report(model, &built.shape, "cylinder fillet_faces shell", tol)?;
    let mut sewn_faces = faces(model, &built.shape)?;
    sewn_faces.push(bottom);
    let sewn = sew(model, &sewn_faces, tol)?;
    println!(
        "sew shells={} free={}",
        sewn.shells.len(),
        sewn.free_edges.len()
    );
    let made = make_solid(model, &sewn.shells)?.shape;
    report(model, &made, "cylinder fillet_faces solid", tol)?;
    Ok(())
}

fn circle_prism_sheet() -> Result<(), AnyError> {
    let tol = Tolerances::millimetres();
    let mut document = Document::new();
    let solid = circle_prism(&mut document, tol)?;
    let model = document.model_mut();
    report(model, &solid, "circle prism before", tol)?;
    let shell = shell(model, &solid)?;
    let top = face_with_normal(model, &shell, Vector::new(0.0, 0.0, 1.0), tol)?;
    let rim = explore_unique(model, &top, ShapeType::Edge)?;
    let rounded = fillet_sheet_edges(model, &shell, &rim, 1.5, tol)?.shape;
    report(model, &rounded, "circle prism fillet_sheet_edges", tol)?;
    Ok(())
}

/// The quarter-square wedge a top fillet of radius `radius` removes, in the
/// plane normal to the profile at `centre`: `out` is the outward radial
/// direction, `up` is +Z, `tangent` runs along the profile. The sharp edge
/// sits at `centre + out*radius + up*radius`.
fn wedge_profile(
    model: &mut Model,
    centre: Point,
    out: Vector,
    up: Vector,
    _tangent: Vector,
    radius: f64,
    tol: Tolerances,
) -> Result<Shape, AnyError> {
    let edge = centre + out * radius + up * radius;
    let side = centre + out * radius;
    let top = centre + up * radius;
    let mut line = |a: Point, b: Point| -> Result<Shape, AnyError> {
        let curve = Curve::Line(LineCurve::segment(a, b, tol)?);
        let domain = curve.domain();
        Ok(make_edge(model, curve, domain, tol)?.shape)
    };
    let side_line = line(edge, side)?;
    let top_line = line(top, edge)?;
    drop(line);
    // x = out, y = up: the arc runs from the side contact to the top contact.
    let frame = Frame::new(
        centre,
        Direction::new(out.cross(up), tol)?,
        Direction::new(out, tol)?,
        tol,
    )?;
    let arc = Curve::Circle(CircleCurve::new(Circle::new(frame, radius, tol)?));
    let arc = make_edge(model, arc, (0.0, std::f64::consts::FRAC_PI_2), tol)?.shape;
    let ends = |shape: &Shape| -> Result<[Point; 2], AnyError> {
        let (a, b) = ogeom::algo::edge_vertices(model, shape)?.ok_or("edge has no vertices")?;
        let point = |v: Shape| -> Result<Point, AnyError> {
            Ok(model
                .node(&v)
                .and_then(|n| n.data().as_vertex().map(|d| d.point))
                .ok_or("vertex has no point")?)
        };
        Ok([point(a)?, point(b)?])
    };
    println!("side line ends {:?}", ends(&side_line)?);
    println!("arc ends {:?}", ends(&arc)?);
    println!("top line ends {:?}", ends(&top_line)?);
    let _ = up;
    Ok(make_wire_welded(model, &[side_line, arc, top_line], 1e-6, tol)?.shape)
}

/// Offset a closed planar loop inward by `r`, with each point's outward
/// normal read from its neighbours. Back come the offset points (the first
/// repeated at the end), the outward directions and the tangents.
fn loop_is_ccw(points: &[Point]) -> bool {
    let n = points.len() - 1;
    let mut area = 0.0;
    for i in 0..n {
        let a = points[i];
        let b = points[i + 1];
        area += a.x * b.y - b.x * a.y;
    }
    area > 0.0
}

/// The same trimmed face on its B-spline surface with the `u` parameter
/// reversed: the same geometry, the opposite surface normal. The boundary
/// wires are kept; their pcurves on the new chart are fitted again.
fn reverse_patch_face(model: &mut Model, face: &Shape, tol: Tolerances) -> Result<Shape, AnyError> {
    let (surface_id, surface, _) = {
        let Some(data) = model.node(face).and_then(|n| n.data().as_face()) else {
            return Err("not a face".into());
        };
        let Some(surface) = model.geometry().surface(data.surface) else {
            return Err("face has no surface".into());
        };
        (data.surface, surface.clone(), data.tolerance)
    };
    let _ = surface_id;
    let SurfaceGeometry::BSpline(patch) = surface else {
        return Ok(face.reversed());
    };
    let grid = patch.grid();
    let (u_count, v_count) = (grid.u_count(), grid.v_count());
    let mut net = Vec::with_capacity(u_count * v_count);
    for i in 0..u_count {
        for j in (0..v_count).rev() {
            net.push(grid.get(i, j).ok_or("patch grid hole")?);
        }
    }
    let net = ControlGrid::new(net, u_count, v_count)?;
    let flipped =
        BSplineSurface::rational(patch.u_knots().clone(), patch.v_knots().reversed(), net)?;
    {
        use ogeom::geom::Surface as _;
        let ((u0, u1), (v0, v1)) = patch.domain();
        let (um, vm) = (f64::midpoint(u0, u1), f64::midpoint(v0, v1));
        println!(
            "patch normals: original {:?} flipped {:?}",
            patch.normal_at(um, vm, tol)?,
            flipped.normal_at(um, vm, tol)?
        );
    }
    let wires = model.children_of(face)?;
    let mut reversed_wires = Vec::with_capacity(wires.len());
    for wire in wires {
        let edges = model.ordered_children_of(&wire)?;
        let walked_back: Vec<Shape> = edges.iter().rev().map(Shape::reversed).collect();
        reversed_wires.push(make_wire(model, &walked_back, tol)?.shape);
    }
    let rebuilt = make_face(
        model,
        SurfaceGeometry::BSpline(flipped),
        &reversed_wires,
        tol,
    )?
    .shape;
    ogeom::heal::fix_face_pcurves(model, &rebuilt, 1e-4, tol)?;
    Ok(rebuilt)
}

/// The cam rounded by cutting its swept top-edge wedge from the prism.
fn cam_wedge(command: &str, path: &str) -> Result<(), AnyError> {
    let tol = Tolerances::millimetres();
    let bytes = fs::read(path)?;
    let read = ogeom::io::stl::read_with_quantum(&bytes, tol)?;
    let mesh = read.mesh;
    let (points, low, high) = bottom_profile(&mesh, tol)?;
    let height = high - low;
    let r = 1.5;
    let ccw = loop_is_ccw(&points);
    let profile_bspline = BSplineCurve::periodic(&points[..points.len() - 1], 3, tol)?;
    let profile_curve = Curve::BSpline(profile_bspline);
    let profile_domain = profile_curve.domain();
    println!(
        "profile periodic: controls={} knots={}",
        match &profile_curve {
            Curve::BSpline(c) => c.control_points().len(),
            _ => 0,
        },
        match &profile_curve {
            Curve::BSpline(c) => c.knots().knots().len(),
            _ => 0,
        }
    );
    // Sample the profile's exact offset by r: dense enough that the periodic
    // spine through the samples is within a micron of the true centre line.
    const OFFSET_SAMPLES: usize = 512;
    let mut offset = Vec::with_capacity(OFFSET_SAMPLES);
    for k in 0..OFFSET_SAMPLES {
        #[allow(clippy::cast_precision_loss)]
        let f = k as f64 / OFFSET_SAMPLES as f64;
        let t = profile_domain.0 + (profile_domain.1 - profile_domain.0) * f;
        let p = profile_curve.point_at(t, tol)?;
        let d = profile_curve.d1_at(t, tol)?.normalized(tol)?;
        let left = Vector::new(-d.y, d.x, 0.0);
        let inward = if ccw { left } else { -left };
        offset.push(Point::new(p.x + inward.x * r, p.y + inward.y * r, high - r));
    }
    let spine_curve = Curve::BSpline(BSplineCurve::periodic(&offset, 3, tol)?);
    let spine_domain = spine_curve.domain();
    println!(
        "profile length {:.6}, offset spine length {:.6}",
        ogeom::algo::curve_length(&profile_curve, profile_domain, tol)?,
        ogeom::algo::curve_length(&spine_curve, spine_domain, tol)?
    );
    let mut document = Document::new();
    let model = document.model_mut();
    let profile_edge = make_edge(model, profile_curve, profile_domain, tol)?.shape;
    let profile_wire = make_wire(model, &[profile_edge], tol)?.shape;
    let plane = Plane::through(Point::new(0.0, 0.0, low), Direction::Z);
    let face = make_face(model, PlaneSurface::new(plane).into(), &[profile_wire], tol)?.shape;
    let solid = make_prism(model, &face, Vector::new(0.0, 0.0, height), tol)?.shape;
    report(model, &solid, "cam prism", tol)?;

    let spine = make_edge(model, spine_curve.clone(), spine_domain, tol)?.shape;
    let start = spine_curve.point_at(spine_domain.0, tol)?;
    let start_tangent = spine_curve.d1_at(spine_domain.0, tol)?.normalized(tol)?;
    let start_out = if ccw {
        Vector::new(start_tangent.y, -start_tangent.x, 0.0)
    } else {
        Vector::new(-start_tangent.y, start_tangent.x, 0.0)
    };
    println!("spine start {start:?} tangent {start_tangent:?} out {start_out:?}");
    let wedge_profile = wedge_profile(
        model,
        start,
        start_out,
        Vector::new(0.0, 0.0, 1.0),
        start_tangent,
        r,
        tol,
    )?;
    let law = if command == "cam-wedge-binormal" {
        ogeom::offset::PipeLaw::Binormal(Direction::Z)
    } else {
        ogeom::offset::PipeLaw::RotationMinimizing
    };
    let wedge =
        ogeom::offset::make_pipe_shell_law(model, &wedge_profile, &spine, law, 1e-4, tol)?.shape;
    println!("wedge kind={:?}", model.kind_of(&wedge)?);
    report(model, &wedge, "cam wedge", tol)?;
    let made = if command == "cam-assemble" {
        // Assemble the rounded solid directly: full bottom, side to the
        // fillet's side border, inset top, and the wedge's arc face.
        let side_solid = make_prism(model, &face, Vector::new(0.0, 0.0, height - r), tol)?.shape;
        let side_baked = baked_shape(model, &side_solid, tol)?.shape;
        let bottom = face_with_normal(model, &side_baked, Vector::new(0.0, 0.0, -1.0), tol)?;
        let side_face = faces(model, &side_baked)?
            .into_iter()
            .find(|f| !f.is_same(&bottom))
            .ok_or("no side face on the short prism")?;
        let top_ring: Vec<Point> = offset
            .iter()
            .map(|p| Point::new(p.x, p.y, p.z + r))
            .collect();
        let top_curve = Curve::BSpline(BSplineCurve::periodic(&top_ring, 3, tol)?);
        let top_domain = top_curve.domain();
        let top_edge = make_edge(model, top_curve, top_domain, tol)?.shape;
        let top_wire = make_wire(model, &[top_edge], tol)?.shape;
        let top_plane = Plane::through(Point::new(0.0, 0.0, high), Direction::Z);
        let top_edges = model.children_of(&top_wire)?;
        let top_face = make_face_with_pcurves(
            model,
            PlaneSurface::new(top_plane).into(),
            &[top_edges],
            tol,
        )?
        .shape;
        // The removed wedge's own faces point out of the wedge, into the
        // material.  The arc face is its largest; rebuild it on its patch
        // with the surface turned over, so the rounded solid has it facing
        // out with the same boundary wires.
        let wedge_faces = faces(model, &wedge)?;
        let mut best: Option<(Shape, f64)> = None;
        for f in &wedge_faces {
            let a = area(model, f, tol)?;
            let (_, n) = face_normal(model, f, tol)?;
            println!("  wedge face area {a:.6} normal={n:?}");
            if best.as_ref().is_none_or(|(_, b)| a > *b) {
                best = Some((f.clone(), a));
            }
        }
        let fillet = reverse_patch_face(model, &best.ok_or("the wedge has no faces")?.0, tol)?;
        let (_, fillet_normal) = face_normal(model, &fillet, tol)?;
        println!("fillet after patch reversal normal={fillet_normal:?}");
        let mut chosen: Option<ogeom::algo::Sewn> = None;
        for gap in [0.0, 1e-4, 1e-3, 1e-2] {
            let parts = [
                bottom.clone(),
                side_face.clone(),
                top_face.clone(),
                fillet.clone(),
            ];
            match ogeom::algo::sew_within(model, &parts, gap, tol) {
                Ok(sewn) => {
                    println!(
                        "assemble gap={gap:e}: shells={} free={}",
                        sewn.shells.len(),
                        sewn.free_edges.len()
                    );
                    if sewn.shells.len() == 1 && sewn.free_edges.is_empty() {
                        chosen = Some(sewn);
                        break;
                    }
                }
                Err(error) => println!("assemble gap={gap:e}: {error}"),
            }
        }
        let sewn = chosen.ok_or("the four faces do not sew into one closed shell")?;
        let mut made = make_solid(model, &sewn.shells)?.shape;
        for f in faces(model, &made)? {
            let (p, n) = face_normal(model, &f, tol)?;
            let kind = model
                .node(&f)
                .and_then(|n| n.data().as_face())
                .and_then(|d| model.geometry().surface(d.surface));
            println!(
                "  result face area={:.3} orientation={:?} point={p:?} normal={n:?} kind={}",
                area(model, &f, tol)?,
                f.orientation(),
                match kind {
                    Some(SurfaceGeometry::Plane(_)) => "plane",
                    Some(SurfaceGeometry::Cylinder(_)) => "cylinder",
                    Some(SurfaceGeometry::BSpline(_)) => "bspline",
                    Some(_) => "other",
                    None => "none",
                }
            );
        }
        let v = volume(model, &made, tol)?;
        println!("signed volume {v:.6}");
        if v < 0.0 {
            made = made.reversed();
        }
        match ogeom::heal::fix_shape(model, &made, tol) {
            Ok(fixed) => {
                println!("fix_shape: {:?}", fixed.report);
                made = fixed.shape;
            }
            Err(error) => println!("fix_shape: {error}"),
        }
        made
    } else {
        let cut = cut_shape(model, &solid, &wedge, tol)?;
        report(model, &cut, "cam minus wedge", tol)?;
        cut
    };
    report(model, &made, "cam result", tol)?;
    write_step(
        &mut document,
        &made,
        "output/playwright/probe-cam.step",
        tol,
    )?;
    Ok(())
}

/// The tube's joint sub-problem: a plane and a leaning cylinder, rounded
/// where they cross with the ball on the plane's and the wall's front.
fn tube_sub() -> Result<(), AnyError> {
    let tol = Tolerances::millimetres();
    let lean = 25.0_f64.to_radians();
    let (s, c) = lean.sin_cos();
    let normal = Direction::new(Vector::new(0.0, -s, c), tol)?;
    let frame = Frame::new(Point::ORIGIN, normal, Direction::X, tol)?;
    let x = frame.x().vector();
    let y = frame.y().vector();
    let half = 30.0;
    let corners = [
        Point::ORIGIN + x * half + y * half,
        Point::ORIGIN - x * half + y * half,
        Point::ORIGIN - x * half - y * half,
        Point::ORIGIN + x * half - y * half,
    ];
    let mut document = Document::new();
    let model = document.model_mut();
    let wire = make_polygon(model, &corners, true, tol)?.shape;
    let edges = model.children_of(&wire)?;
    let floor = make_face_with_pcurves(
        model,
        PlaneSurface::new(Plane::new(frame)).into(),
        &[edges],
        tol,
    )?
    .shape;
    let tube_solid = make_cylinder(
        model,
        Frame::new(Point::new(0.0, 0.0, -20.0), Direction::Z, Direction::X, tol)?,
        6.0,
        40.0,
        tol,
    )?
    .shape;
    let tube = faces(model, &tube_solid)?
        .into_iter()
        .find(|f| {
            matches!(
                model
                    .node(f)
                    .and_then(|n| n.data().as_face())
                    .and_then(|d| model.geometry().surface(d.surface)),
                Some(SurfaceGeometry::Cylinder(_))
            )
        })
        .ok_or("no tube wall")?;
    let built = fillet_faces(model, &floor, &tube, 2.0, true, tol)?;
    println!(
        "tube sub shell: faces={} kind={:?}",
        faces(model, &built.shape)?.len(),
        model.kind_of(&built.shape)?
    );
    for face in faces(model, &built.shape)? {
        let a = area(model, &face, tol)?;
        let kind = model
            .node(&face)
            .and_then(|n| n.data().as_face())
            .and_then(|d| model.geometry().surface(d.surface));
        println!(
            "  face area={a:.3} surface={}",
            match kind {
                Some(SurfaceGeometry::Plane(_)) => "plane",
                Some(SurfaceGeometry::Cylinder(_)) => "cylinder",
                Some(SurfaceGeometry::BSpline(_)) => "bspline",
                Some(_) => "other",
                None => "none",
            }
        );
    }
    Ok(())
}

fn cylinder_radius(model: &Model, face: &Shape) -> Option<f64> {
    match model
        .node(face)
        .and_then(|n| n.data().as_face())
        .and_then(|d| model.geometry().surface(d.surface))
    {
        Some(SurfaceGeometry::Cylinder(c)) => Some(c.cylinder().radius()),
        _ => None,
    }
}

/// The whole tube fixture: the tilted plate, the outer tube, the bore, and
/// both outer joints rounded with `fillet_faces` (the ball on the outside).
fn tube_full() -> Result<(), AnyError> {
    let tol = Tolerances::millimetres();
    let lean = 25.0_f64.to_radians();
    let mut document = Document::new();
    let model = document.model_mut();
    let plate = make_box(
        model,
        Frame::new(
            Point::new(-25.0, -25.0, -3.0),
            Direction::Z,
            Direction::X,
            tol,
        )?,
        (50.0, 50.0, 3.0),
        tol,
    )?
    .shape;
    let plate = ogeom::algo::transformed(
        model,
        &plate,
        ogeom::math::Transform::rotation(ogeom::math::Axis::X, lean),
    )?
    .shape;
    let plate = baked_shape(model, &plate, tol)?.shape;
    let outer = make_cylinder(
        model,
        Frame::new(Point::new(0.0, 0.0, -20.0), Direction::Z, Direction::X, tol)?,
        6.0,
        40.0,
        tol,
    )?
    .shape;
    let fused = ogeom::boolean::fuse(model, &plate, &outer, tol)?.shape;
    let bore = make_cylinder(
        model,
        Frame::new(Point::new(0.0, 0.0, -25.0), Direction::Z, Direction::X, tol)?,
        4.0,
        50.0,
        tol,
    )?
    .shape;
    let base = cut_shape(model, &fused, &bore, tol)?;
    report(model, &base, "tube base", tol)?;

    let (s, c) = lean.sin_cos();
    let top_normal = Vector::new(0.0, -s, c);
    let bottom_normal = Vector::new(0.0, s, -c);
    let all = faces(model, &base)?;
    let top = all
        .iter()
        .find(|f| face_normal(model, f, tol).is_ok_and(|(_, n)| n.dot(top_normal) > 0.999))
        .cloned()
        .ok_or("no plate top")?;
    let bottom = all
        .iter()
        .find(|f| face_normal(model, f, tol).is_ok_and(|(_, n)| n.dot(bottom_normal) > 0.999))
        .cloned()
        .ok_or("no plate bottom")?;
    let outer_faces: Vec<Shape> = all
        .iter()
        .filter(|f| cylinder_radius(model, f).is_some_and(|r| (r - 6.0).abs() < 1e-6))
        .cloned()
        .collect();
    println!("outer cylinder faces: {}", outer_faces.len());
    let top_outer = outer_faces
        .iter()
        .max_by(|a, b| {
            let za = face_normal(model, a, tol).map(|p| p.0.z).unwrap_or(0.0);
            let zb = face_normal(model, b, tol).map(|p| p.0.z).unwrap_or(0.0);
            za.total_cmp(&zb)
        })
        .cloned()
        .ok_or("no top outer cylinder")?;
    let bottom_outer = outer_faces
        .iter()
        .filter(|f| !f.is_same(&top_outer))
        .min_by(|a, b| {
            let za = face_normal(model, a, tol).map(|p| p.0.z).unwrap_or(0.0);
            let zb = face_normal(model, b, tol).map(|p| p.0.z).unwrap_or(0.0);
            za.total_cmp(&zb)
        })
        .cloned()
        .ok_or("no bottom outer cylinder")?;

    let top_built = fillet_faces(model, &top_outer, &top, 2.0, true, tol)?;
    println!(
        "top joint shell: {} faces",
        faces(model, &top_built.shape)?.len()
    );
    let bottom_built = fillet_faces(model, &bottom_outer, &bottom, 2.0, true, tol)?;
    println!(
        "bottom joint shell: {} faces",
        faces(model, &bottom_built.shape)?.len()
    );

    let replaced = [&top, &bottom, &top_outer, &bottom_outer];
    let mut assembled: Vec<Shape> = all
        .iter()
        .filter(|f| !replaced.iter().any(|r| f.is_same(r)))
        .cloned()
        .collect();
    assembled.extend(faces(model, &top_built.shape)?);
    assembled.extend(faces(model, &bottom_built.shape)?);
    println!("assembled faces: {}", assembled.len());
    let sewn = sew(model, &assembled, tol)?;
    println!(
        "tube sew shells={} free={}",
        sewn.shells.len(),
        sewn.free_edges.len()
    );
    let made = make_solid(model, &sewn.shells)?.shape;
    report(model, &made, "tube solid", tol)?;
    write_step(
        &mut document,
        &made,
        "output/playwright/probe-tube.step",
        tol,
    )?;
    Ok(())
}

/// The cam with the top rim split into two open edges, each rounded on the
/// prism's shell by `fillet_sheet_edges`. An open edge is rounded by marching;
/// the two rounds meet in the ball's section at the split.
fn cam_split(path: &str) -> Result<(), AnyError> {
    let tol = Tolerances::millimetres();
    let bytes = fs::read(path)?;
    let read = ogeom::io::stl::read_with_quantum(&bytes, tol)?;
    let mesh = read.mesh;
    let (points, low, high) = bottom_profile(&mesh, tol)?;
    let height = high - low;
    let profile = BSplineCurve::periodic(&points[..points.len() - 1], 3, tol)?;
    let curve = Curve::BSpline(profile);
    let domain = curve.domain();
    let mid = f64::midpoint(domain.0, domain.1);
    let mut document = Document::new();
    let model = document.model_mut();
    let start = make_vertex(model, curve.point_at(domain.0, tol)?).shape;
    let joint = make_vertex(model, curve.point_at(mid, tol)?).shape;
    let e1 = make_edge_between(model, curve.clone(), (domain.0, mid), &start, &joint, tol)?.shape;
    let e2 = make_edge_between(model, curve, (mid, domain.1), &joint, &start, tol)?.shape;
    let wire = make_wire(model, &[e1, e2], tol)?.shape;
    let plane = Plane::through(Point::new(0.0, 0.0, low), Direction::Z);
    let face = make_face(model, PlaneSurface::new(plane).into(), &[wire], tol)?.shape;
    let solid = make_prism(model, &face, Vector::new(0.0, 0.0, height), tol)?.shape;
    let baked = baked_shape(model, &solid, tol)?.shape;
    report(model, &baked, "split cam prism", tol)?;
    let shell = shell(model, &baked)?;
    let top = face_with_normal(model, &shell, Vector::new(0.0, 0.0, 1.0), tol)?;
    let rims = explore_unique(model, &top, ShapeType::Edge)?;
    println!("top rim edges: {}", rims.len());
    let rounded = fillet_sheet_edges(model, &shell, &rims, 1.5, tol)?.shape;
    println!(
        "rounded shell: faces={} closed={}",
        faces(model, &rounded)?.len(),
        ogeom::algo::is_shell_closed(model, &rounded)?
    );
    let made = make_solid(model, &[rounded])?.shape;
    report(model, &made, "split cam solid", tol)?;
    write_step(
        &mut document,
        &made,
        "output/playwright/probe-cam-split.step",
        tol,
    )?;
    Ok(())
}

/// A fallback cam: a smooth loft through horizontal sections, each the
/// profile offset inward by the rounded top's inset at that height. The
/// arc is sampled by the sections rather than swept exactly.
fn cam_loft(path: &str) -> Result<(), AnyError> {
    let tol = Tolerances::millimetres();
    let bytes = fs::read(path)?;
    let read = ogeom::io::stl::read_with_quantum(&bytes, tol)?;
    let mesh = read.mesh;
    let (points, low, high) = bottom_profile(&mesh, tol)?;
    let r = 1.5;
    let profile = BSplineCurve::periodic(&points[..points.len() - 1], 3, tol)?;
    let curve = Curve::BSpline(profile);
    let domain = curve.domain();
    let ring: usize = 200;
    let ccw = loop_is_ccw(&points);
    let mut samples = Vec::with_capacity(ring);
    let mut normals = Vec::with_capacity(ring);
    for k in 0..ring {
        let t = domain.0 + (domain.1 - domain.0) * (k as f64) / (ring as f64);
        let p = curve.point_at(t, tol)?;
        let d = curve.d1_at(t, tol)?.normalized(tol)?;
        let left = Vector::new(-d.y, d.x, 0.0);
        let inward = if ccw { left } else { -left };
        samples.push(p);
        normals.push(inward);
    }
    let mut heights = Vec::new();
    for k in 0..=17 {
        heights.push(low + (high - r - low) * (k as f64) / 17.0);
    }
    for k in 1..=16 {
        let theta = std::f64::consts::FRAC_PI_2 * (k as f64) / 16.0;
        heights.push(high - r + r * theta.sin());
    }
    let mut document = Document::new();
    let model = document.model_mut();
    let mut sections = Vec::with_capacity(heights.len());
    for z in heights {
        let inset = if z <= high - r {
            0.0
        } else {
            let dz = z - (high - r);
            r - (r * r - dz * dz).max(0.0).sqrt()
        };
        let mut ring_points: Vec<Point> = samples
            .iter()
            .zip(&normals)
            .map(|(p, n)| Point::new(p.x + n.x * inset, p.y + n.y * inset, z))
            .collect();
        ring_points.push(ring_points[0]);
        let section = ogeom::geom::fit::interpolate(
            &ring_points,
            3,
            ogeom::geom::fit::Spacing::Chordal,
            tol,
        )?;
        let section = Curve::BSpline(section);
        let d = section.domain();
        let edge = make_edge(model, section, d, tol)?.shape;
        sections.push(make_wire(model, &[edge], tol)?.shape);
    }
    println!("loft sections: {}", sections.len());
    let made = ogeom::offset::make_loft_solid(model, &sections, &[], true, tol)?.shape;
    report(model, &made, "cam loft", tol)?;
    write_step(
        &mut document,
        &made,
        "output/playwright/probe-cam-loft.step",
        tol,
    )?;
    Ok(())
}

/// A cylinder rounded at its top rim by cutting away the swept wedge.
fn cyl_wedge() -> Result<(), AnyError> {
    let tol = Tolerances::millimetres();
    let r = 1.5;
    let mut document = Document::new();
    let solid = circle_prism(&mut document, tol)?;
    let model = document.model_mut();
    report(model, &solid, "cylinder before", tol)?;
    let frame = Frame::new(
        Point::new(0.0, 0.0, 10.0 - r),
        Direction::Z,
        Direction::X,
        tol,
    )?;
    let spine = make_edge(
        model,
        Curve::Circle(CircleCurve::new(Circle::new(frame, 5.0 - r, tol)?)),
        (0.0, TAU),
        tol,
    )?
    .shape;
    let profile = wedge_profile(
        model,
        Point::new(5.0 - r, 0.0, 10.0 - r),
        Vector::new(1.0, 0.0, 0.0),
        Vector::new(0.0, 0.0, 1.0),
        Vector::new(0.0, 1.0, 0.0).normalized(tol)?,
        r,
        tol,
    )?;
    let swept = ogeom::offset::make_pipe_shell(model, &profile, &spine, false, 1e-4, tol)?.shape;
    println!("swept wedge kind={:?}", model.kind_of(&swept)?);
    let shells = explore_unique(model, &swept, ShapeType::Shell)?;
    println!("wedge shells={}", shells.len());
    for shell in &shells {
        println!("  closed={}", ogeom::algo::is_shell_closed(model, shell)?);
    }
    let wedge = make_solid(model, &shells)?.shape;
    report(model, &wedge, "wedge solid", tol)?;
    let cut = ogeom::boolean::cut(model, &solid, &wedge, tol)?.shape;
    report(model, &cut, "cylinder minus wedge", tol)?;
    Ok(())
}

/// The lowest planar cap's boundary loop, as ordered 3D points (the first
/// repeated at the end). The cam's bottom cap is the whole sharp profile;
/// its top cap is the fillet's contact loop, so the bottom is the one to fit.
fn bottom_profile(
    mesh: &Triangulation,
    tol: Tolerances,
) -> Result<(Vec<Point>, f64, f64), AnyError> {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for point in &mesh.positions {
        lo = lo.min(point.z);
        hi = hi.max(point.z);
    }
    let eps = ((hi - lo) * 1e-4).max(1e-6);
    let mut cap = vec![false; mesh.triangles.len()];
    for (k, triangle) in mesh.triangles.iter().enumerate() {
        cap[k] = triangle.iter().all(|&v| {
            let p = mesh.positions[v as usize];
            (p.z - lo).abs() <= eps
        });
    }
    if !cap.iter().any(|&yes| yes) {
        return Err("no bottom cap triangles".into());
    }
    let mut edges: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for (k, triangle) in mesh.triangles.iter().enumerate() {
        for (a, b) in [
            (triangle[0], triangle[1]),
            (triangle[1], triangle[2]),
            (triangle[2], triangle[0]),
        ] {
            let key = (a.min(b), a.max(b));
            edges.entry(key).or_default().push(k);
        }
    }
    let mut around: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut count = 0usize;
    for ((a, b), owners) in &edges {
        if owners.len() != 2 {
            continue;
        }
        if cap[owners[0]] == cap[owners[1]] {
            continue;
        }
        around.entry(*a).or_default().push(*b);
        around.entry(*b).or_default().push(*a);
        count += 1;
    }
    if count < 3 {
        return Err(format!("only {count} cap boundary edges").into());
    }
    if around.values().any(|next| next.len() != 2) {
        return Err("the bottom cap boundary is not one simple loop".into());
    }
    let start = *around.keys().min().ok_or("empty boundary")?;
    let mut order = vec![start];
    let mut previous = start;
    let mut current = around[&start][0];
    while current != start {
        order.push(current);
        let next = &around[&current];
        let next = if next[0] == previous {
            next[1]
        } else {
            next[0]
        };
        previous = current;
        current = next;
        if order.len() > around.len() {
            return Err("the bottom cap boundary does not close".into());
        }
    }
    if order.len() != around.len() {
        return Err(format!(
            "the bottom cap boundary visits {} of {} vertices",
            order.len(),
            around.len()
        )
        .into());
    }
    let mut points: Vec<Point> = order.iter().map(|&v| mesh.positions[v as usize]).collect();
    points.push(points[0]);
    println!(
        "bottom cap: z={lo:.6}, {} triangles, {} boundary vertices, {} edges",
        cap.iter().filter(|&&yes| yes).count(),
        order.len(),
        count
    );
    let _ = tol;
    Ok((points, lo, hi))
}

fn cam(command: &str, path: &str) -> Result<(), AnyError> {
    let tol = Tolerances::millimetres();
    let bytes = fs::read(path)?;
    let read = ogeom::io::stl::read_with_quantum(&bytes, tol)?;
    let mesh = read.mesh;
    let (points, low, high) = bottom_profile(&mesh, tol)?;
    let height = high - low;
    println!("profile points {} height {height:.6}", points.len());
    let fitted = BSplineCurve::periodic(&points[..points.len() - 1], 3, tol)?;
    println!(
        "periodic profile: controls={} knots={}",
        fitted.control_points().len(),
        fitted.knots().knots().len()
    );
    let mut document = Document::new();
    let model = document.model_mut();
    let curve = Curve::BSpline(fitted);
    let domain = curve.domain();
    let edge = make_edge(model, curve, domain, tol)?.shape;
    let wire = make_wire(model, &[edge], tol)?.shape;
    let plane = Plane::through(Point::new(0.0, 0.0, low), Direction::Z);
    let face = make_face(model, PlaneSurface::new(plane).into(), &[wire], tol)?.shape;
    let solid = make_prism(model, &face, Vector::new(0.0, 0.0, height), tol)?.shape;
    report(model, &solid, "cam prism", tol)?;
    let baked = baked_shape(model, &solid, tol)?.shape;
    report(model, &baked, "cam prism baked", tol)?;
    let shell = shell(model, &baked)?;
    let top = face_with_normal(model, &shell, Vector::new(0.0, 0.0, 1.0), tol)?;
    let rim = explore_unique(model, &top, ShapeType::Edge)?;
    println!("top rim edges: {}", rim.len());
    if command == "cam-sheet" {
        let rounded = fillet_sheet_edges(model, &shell, &rim, 1.5, tol)?.shape;
        report(model, &rounded, "cam fillet_sheet_edges shell", tol)?;
        let made = make_solid(model, &[rounded])?.shape;
        report(model, &made, "cam solid", tol)?;
        write_step(
            &mut document,
            &made,
            "output/playwright/probe-cam-sheet.step",
            tol,
        )?;
        let step = ogeom::io::write_step(&document, tol)?;
        println!("step bytes {}", step.len());
    } else {
        let bottom = face_with_normal(model, &shell, Vector::new(0.0, 0.0, -1.0), tol)?;
        let side = faces(model, &baked)?
            .into_iter()
            .find(|f| !f.is_same(&top) && !f.is_same(&bottom))
            .ok_or("no side face")?;
        // The ball on the normals' side fills a concave corner.  Reversed
        // faces put the normals inside the material, so the same ball rounds
        // the convex top edge off instead of adding a bead outside it.
        let built = fillet_faces(model, &side.reversed(), &top.reversed(), 1.5, true, tol)?;
        println!(
            "cam fillet_faces reversed shell: kind={:?} faces={}",
            model.kind_of(&built.shape)?,
            faces(model, &built.shape)?.len()
        );
        let mut sewn_faces = faces(model, &built.shape)?;
        sewn_faces.push(bottom.reversed());
        let sewn = sew(model, &sewn_faces, tol)?;
        println!(
            "sew shells={} free={}",
            sewn.shells.len(),
            sewn.free_edges.len()
        );
        let mut made = make_solid(model, &sewn.shells)?.shape;
        let v = volume(model, &made, tol)?;
        println!("signed volume {v:.6}");
        if v < 0.0 {
            made = made.reversed();
        }
        report(model, &made, "cam fillet_faces solid", tol)?;
        write_step(
            &mut document,
            &made,
            "output/playwright/probe-cam-faces.step",
            tol,
        )?;
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    let result = match args.get(1).map(String::as_str) {
        Some("cyl-sheet") => cyl_sheet(),
        Some("cyl-faces") => cyl_faces(),
        Some("circle-prism-sheet") => circle_prism_sheet(),
        Some("cyl-wedge") => cyl_wedge(),
        Some("tube-sub") => tube_sub(),
        Some("tube-full") => tube_full(),
        Some(command @ ("cam-wedge" | "cam-wedge-binormal" | "cam-assemble")) => {
            let Some(path) = args.get(2) else {
                eprintln!("{command} needs an STL path");
                return ExitCode::FAILURE;
            };
            cam_wedge(command, path)
        }
        Some("cam-loft") => {
            let Some(path) = args.get(2) else {
                eprintln!("cam-loft needs an STL path");
                return ExitCode::FAILURE;
            };
            cam_loft(path)
        }
        Some("cam-split") => {
            let Some(path) = args.get(2) else {
                eprintln!("cam-split needs an STL path");
                return ExitCode::FAILURE;
            };
            cam_split(path)
        }
        Some(command @ ("cam-sheet" | "cam-faces")) => {
            let Some(path) = args.get(2) else {
                eprintln!("{command} needs an STL path");
                return ExitCode::FAILURE;
            };
            cam(command, path)
        }
        _ => {
            eprintln!(
                "usage: sweep_probe <cyl-sheet|cyl-faces|cyl-wedge|circle-prism-sheet|tube-sub|tube-full|cam-sheet|cam-faces|cam-wedge> [stl]"
            );
            return ExitCode::FAILURE;
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("probe failed: {error}");
            ExitCode::FAILURE
        }
    }
}
