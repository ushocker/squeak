//! A line drawing of an Aerox 5, seen from above.

use std::sync::LazyLock;

use eframe::egui::{
    Button, Color32, Pos2, Rect, Response, Role, Sense, Shape, Stroke, StrokeKind, TextWrapMode, Ui, Vec2, WidgetInfo,
    pos2, vec2,
};

use crate::app::ACCENT;

// The drawing has its own units: the mouse is LENGTH long, with its front at
// FRONT and its centre line at CENTRE.
const FRONT: f32 = 35.0;
const LENGTH: f32 = 1567.0;
const CENTRE: f32 = 464.0;

type Points = &'static [(f32, f32)];

/// Front tip of each main button, round to the middle of the back.
const LEFT_EDGE: Points = &[
    (388.0, 37.0),
    (254.0, 80.0),
    (176.0, 120.0),
    (122.0, 162.0),
    (98.0, 205.0),
    (84.0, 260.0),
    (78.0, 320.0),
    (78.0, 420.0),
    (79.0, 520.0),
    (68.0, 560.0),
    (64.0, 660.0),
    (68.0, 760.0),
    (74.0, 840.0),
    (80.0, 920.0),
    (70.0, 1000.0),
    (57.0, 1090.0),
    (54.0, 1150.0),
    (62.0, 1210.0),
    (71.0, 1280.0),
    (80.0, 1330.0),
    (111.0, 1400.0),
    (176.0, 1480.0),
    (270.0, 1556.0),
    (360.0, 1592.0),
    (464.0, 1602.0),
];
const RIGHT_EDGE: Points = &[
    (540.0, 37.0),
    (658.0, 80.0),
    (734.0, 120.0),
    (794.0, 162.0),
    (822.0, 205.0),
    (838.0, 260.0),
    (844.0, 320.0),
    (843.0, 440.0),
    (840.0, 600.0),
    (840.0, 760.0),
    (850.0, 920.0),
    (866.0, 1070.0),
    (871.0, 1140.0),
    (861.0, 1200.0),
    (843.0, 1265.0),
    (837.0, 1330.0),
    (808.0, 1400.0),
    (752.0, 1480.0),
    (658.0, 1556.0),
    (568.0, 1592.0),
    (464.0, 1602.0),
];

/// Seams that follow the same curve on both sides. Given for the right.
const MIRRORED: &[Points] = &[
    // Between the main buttons and the body.
    &[(504.0, 692.0), (620.0, 684.0), (705.0, 655.0), (775.0, 617.0), (808.0, 580.0), (840.0, 515.0)],
    // Where the top of a main button meets its side.
    &[(792.0, 160.0), (790.0, 350.0), (778.0, 612.0)],
    // Between the top shell and the sides.
    &[
        (748.0, 640.0),
        (742.0, 740.0),
        (730.0, 870.0),
        (730.0, 950.0),
        (744.0, 1010.0),
        (784.0, 1085.0),
        (822.0, 1160.0),
        (841.0, 1240.0),
    ],
    // The channel between the main buttons, round the DPI button.
    &[(540.0, 37.0), (540.0, 400.0), (545.0, 640.0), (546.0, 740.0), (524.0, 800.0), (464.0, 828.0)],
];

/// The side buttons, as far as they show from above.
const SIDE_BUTTONS: &[Points] = &[
    &[(79.0, 530.0), (108.0, 592.0), (82.0, 660.0), (66.0, 645.0)],
    &[(82.0, 660.0), (80.0, 760.0), (90.0, 870.0), (136.0, 942.0)],
    &[(120.0, 600.0), (134.0, 760.0), (146.0, 900.0), (136.0, 985.0), (108.0, 1032.0)],
    &[(84.0, 940.0), (98.0, 1010.0), (97.0, 1082.0), (68.0, 1180.0)],
];

/// The perforated parts of the shell, right half.
const BODY_HOLES: Points = &[
    (464.0, 705.0),
    (708.0, 705.0),
    (697.0, 800.0),
    (692.0, 900.0),
    (698.0, 1000.0),
    (722.0, 1058.0),
    (759.0, 1100.0),
    (794.0, 1170.0),
    (819.0, 1270.0),
    (806.0, 1370.0),
    (779.0, 1420.0),
    (744.0, 1470.0),
    (701.0, 1510.0),
    (654.0, 1545.0),
    (574.0, 1576.0),
    (464.0, 1582.0),
];
const BUTTON_HOLES: Points =
    &[(566.0, 380.0), (768.0, 380.0), (768.0, 572.0), (700.0, 612.0), (630.0, 638.0), (566.0, 646.0)];
/// Half the size of a hole, corner to corner.
const HOLE: f32 = 37.0;

const ZONE_EDGES: [f32; 4] = [0.0, 0.33, 0.67, 1.0];

/// Buttons 1 to 9: where they are in the drawing, and where their label goes,
/// as a share of the length across from the centre and back from the front.
const CALLOUTS: [((f32, f32), (f32, f32)); 9] = [
    ((264.0, 225.0), (-0.37, 0.03)),
    ((664.0, 225.0), (0.37, 0.03)),
    ((464.0, 340.0), (0.0, -0.045)),
    ((76.0, 1026.0), (-0.37, 0.71)),
    ((84.0, 600.0), (-0.37, 0.31)),
    ((464.0, 692.0), (0.37, 0.4193)),
    ((72.0, 738.0), (-0.37, 0.44)),
    ((82.0, 900.0), (-0.37, 0.57)),
    ((78.0, 389.0), (-0.37, 0.17)),
];

pub enum Overlay<'a> {
    /// Button labels, with the given one highlighted.
    Buttons { selected: Option<usize> },
    /// Light zone guides.
    Zones(&'a [bool; 3]),
}

struct Drawing {
    /// The outline and the seams inside it.
    outline: Vec<Vec<Pos2>>,
    seams: Vec<Vec<Pos2>>,
    holes: Vec<Vec<Pos2>>,
}

static DRAWING: LazyLock<Drawing> = LazyLock::new(|| {
    let mut seams: Vec<_> = SIDE_BUTTONS.iter().map(|points| curve(points)).collect();
    for seam in MIRRORED {
        let right = curve(seam);
        seams.push(mirror(&right));
        seams.push(right);
    }
    let mut holes = Vec::new();
    for (region, start, step) in
        [(BODY_HOLES, pos2(CENTRE, 685.0), vec2(43.75, 43.15)), (BUTTON_HOLES, pos2(600.0, 450.0), vec2(45.0, 43.5))]
    {
        for row in -1..22 {
            for column in -1..10 {
                if (row + column) % 2 != 0 {
                    continue;
                }
                let centre = start + vec2(column as f32, row as f32) * step;
                // Above their first row the buttons only have a hole next to the wheel.
                if region == BUTTON_HOLES && row < 0 && centre.x > 600.0 {
                    continue;
                }
                if let Some(hole) = hole(centre, region) {
                    // The middle column of the body is its own mirror image.
                    if centre.x > CENTRE + 1.0 {
                        holes.push(mirror(&hole));
                    }
                    if centre.x > CENTRE - 1.0 {
                        holes.push(hole);
                    }
                }
            }
        }
    }
    Drawing { outline: vec![curve(LEFT_EDGE), curve(RIGHT_EDGE)], seams, holes }
});

fn mirror(points: &[Pos2]) -> Vec<Pos2> {
    points.iter().map(|p| pos2(2.0 * CENTRE - p.x, p.y)).collect()
}

/// A smooth line through the points.
fn curve(points: Points) -> Vec<Pos2> {
    const STEPS: usize = 8;
    let last = points.len() - 1;
    let at = |i: usize| match points[i.min(last)] {
        // Lines ending on the centre continue into their mirror image.
        _ if i > last && points[last].0 == CENTRE => vec2(2.0 * CENTRE - points[last - 1].0, points[last - 1].1),
        point => point.into(),
    };
    let mut line = Vec::new();
    for i in 0..last {
        let (before, from, to, after) = (at(i.saturating_sub(1)), at(i), at(i + 1), at(i + 2));
        // Tangents are scaled to this piece's length, or uneven points would make loops.
        let length = (to - from).length();
        let (start, end) = ((to - before).normalized() * length, (after - from).normalized() * length);
        for step in 0..STEPS {
            let t = step as f32 / STEPS as f32;
            let (t2, t3) = (t * t, t * t * t);
            let point = (2.0 * t3 - 3.0 * t2 + 1.0) * from
                + (t3 - 2.0 * t2 + t) * start
                + (3.0 * t2 - 2.0 * t3) * to
                + (t3 - t2) * end;
            line.push(point.to_pos2());
        }
    }
    line.push(at(last).to_pos2());
    line
}

/// One diamond-shaped hole, cut off where it would leave the region or run
/// into the DPI button. Regions go clockwise.
fn hole(centre: Pos2, region: Points) -> Option<Vec<Pos2>> {
    let mut shape: Vec<Pos2> =
        [(0.0, -HOLE), (HOLE, 0.0), (0.0, HOLE), (-HOLE, 0.0)].iter().map(|&(x, y)| centre + vec2(x, y)).collect();
    let mut near_edge = false;
    for (i, &from) in region.iter().enumerate() {
        let (from, to) = (Pos2::from(from), Pos2::from(region[(i + 1) % region.len()]));
        // The centre line isn't an edge of the shell, only of this half.
        if from.x == CENTRE && to.x == CENTRE {
            continue;
        }
        let along = (to - from).normalized();
        let nearest = from + along * (centre - from).dot(along).clamp(0.0, (to - from).length());
        if centre.distance(nearest) < HOLE {
            near_edge = true;
            shape = cut(&shape, from, vec2(-along.y, along.x));
        }
    }
    if !near_edge && !inside(centre, region) {
        return None;
    }
    let dpi = pos2(CENTRE, centre.y.min(745.0));
    let away = centre - dpi;
    if away.length() < 90.0 + HOLE {
        shape = cut(&shape, dpi + away.normalized() * 90.0, away.normalized());
    }
    let size = Rect::from_points(&shape).size();
    (shape.len() >= 3 && size.min_elem() > 14.0 && area(&shape) > 300.0).then(|| rounded(&shape))
}

/// Whether a point is in a region: a ray from it then crosses the edge an odd number of times.
fn inside(point: Pos2, region: Points) -> bool {
    let crossed = |i: usize| {
        let ((x0, y0), (x1, y1)) = (region[i], region[(i + 1) % region.len()]);
        (y0 > point.y) != (y1 > point.y) && point.x < x0 + (x1 - x0) * (point.y - y0) / (y1 - y0)
    };
    (0..region.len()).filter(|&i| crossed(i)).count() % 2 == 1
}

/// The part of a convex shape on the inner side of a line.
fn cut(shape: &[Pos2], on_line: Pos2, inwards: Vec2) -> Vec<Pos2> {
    let depth = |p: Pos2| (p - on_line).dot(inwards);
    let mut kept = Vec::new();
    for (i, &from) in shape.iter().enumerate() {
        let to = shape[(i + 1) % shape.len()];
        let (a, b) = (depth(from), depth(to));
        if a >= 0.0 {
            kept.push(from);
        }
        if (a >= 0.0) != (b >= 0.0) {
            kept.push(from + (to - from) * (a / (a - b)));
        }
    }
    kept
}

fn area(shape: &[Pos2]) -> f32 {
    let cross = |i: usize| {
        let (a, b) = (shape[i], shape[(i + 1) % shape.len()]);
        a.x * b.y - b.x * a.y
    };
    (0..shape.len()).map(cross).sum::<f32>().abs() / 2.0
}

fn rounded(shape: &[Pos2]) -> Vec<Pos2> {
    let mut points = Vec::new();
    for (i, &corner) in shape.iter().enumerate() {
        let towards = |other: Pos2| {
            let side = other - corner;
            corner + side * (14.0 / side.length().max(1.0)).min(0.4)
        };
        let (from, to) = (towards(shape[(i + shape.len() - 1) % shape.len()]), towards(shape[(i + 1) % shape.len()]));
        for t in [0.0, 0.33, 0.67, 1.0] {
            points.push(from.lerp(corner, t).lerp(corner.lerp(to, t), t));
        }
    }
    points
}

/// Where the drawing is on screen.
struct Placement {
    front: Pos2,
    length: f32,
}

impl Placement {
    /// From shares of the length, across from the centre and back from the front.
    fn share(&self, x: f32, y: f32) -> Pos2 {
        self.front + vec2(x, y) * self.length
    }

    /// From the drawing's units.
    fn point(&self, p: Pos2) -> Pos2 {
        self.share((p.x - CENTRE) / LENGTH, (p.y - FRONT) / LENGTH)
    }

    fn line(&self, points: &[Pos2]) -> Vec<Pos2> {
        points.iter().map(|&p| self.point(p)).collect()
    }

    fn rect(&self, left: f32, top: f32, right: f32, bottom: f32) -> Rect {
        Rect::from_min_max(self.point(pos2(left, top)), self.point(pos2(right, bottom)))
    }
}

/// Draws the mouse lit in the given colours. Returns the clicked button or zone, from 0.
pub fn show(ui: &mut Ui, lights: [Color32; 3], overlay: &Overlay) -> Option<usize> {
    const ABOVE: f32 = 40.0;
    let length = (ui.available_height() - ABOVE - 34.0).min(ui.available_width() / 0.84).clamp(240.0, 560.0);
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), length + ABOVE + 8.0), Sense::hover());
    let place = Placement { front: area.center_top() + vec2(0.0, ABOVE), length };

    draw(ui, &place, lights);
    match overlay {
        Overlay::Buttons { selected } => button_labels(ui, &place, *selected),
        Overlay::Zones(selected) => zone_guides(ui, &place, selected),
    }
}

/// The light at a height from the front (0) to the back (1).
fn light_at(y: f32, lights: [Color32; 3]) -> Color32 {
    let zone = (y * 3.0 - 0.5).clamp(0.0, 2.0);
    lights[zone as usize].lerp_to_gamma(lights[(zone as usize + 1).min(2)], zone.fract())
}

fn draw(ui: &Ui, place: &Placement, lights: [Color32; 3]) {
    let painter = ui.painter();
    let strong = Stroke::new(1.6, Color32::from_gray(190));
    let fine = Stroke::new(1.0, Color32::from_gray(120));
    let dark = Color32::from_rgb(16, 18, 22);

    for hole in &DRAWING.holes {
        let light = light_at((hole[0].y - FRONT) / LENGTH, lights);
        let edge = Stroke::new(1.0, Color32::from_gray(105).lerp_to_gamma(light, 0.5));
        painter.add(Shape::convex_polygon(place.line(hole), dark.lerp_to_gamma(light, 0.6), edge));
    }
    for seam in &DRAWING.seams {
        painter.line(place.line(seam), fine);
    }
    for edge in &DRAWING.outline {
        painter.line(place.line(edge), strong);
    }
    // The front of the base, between the main buttons.
    painter.line_segment([place.point(pos2(388.0, 86.0)), place.point(pos2(540.0, 86.0))], fine);

    let wheel = place.rect(400.0, 232.0, 528.0, 503.0);
    painter.rect(wheel, wheel.width() * 0.28, dark, strong, StrokeKind::Middle);
    for i in 0..7 {
        let y = 268.0 + i as f32 * 32.0;
        let tread = [(424.0, y + 16.0), (464.0, y), (504.0, y + 16.0)].map(|p| place.point(p.into()));
        painter.line(tread.to_vec(), fine);
    }
    painter.line_segment([place.point(pos2(464.0, 503.0)), place.point(pos2(464.0, 597.0))], fine);
    let dpi = place.rect(424.0, 597.0, 504.0, 788.0);
    painter.rect(dpi, dpi.width() * 0.4, dark, strong, StrokeKind::Middle);
}

fn button_labels(ui: &mut Ui, place: &Placement, selected: Option<usize>) -> Option<usize> {
    let mut clicked = None;
    for (i, (target, (label_x, label_y))) in CALLOUTS.into_iter().enumerate() {
        let target = place.point(target.into());
        let rect = Rect::from_center_size(place.share(label_x, label_y), vec2(34.0, 24.0));
        let button = Button::selectable(selected == Some(i), format!("B{}", i + 1))
            .frame_when_inactive(true)
            .wrap_mode(TextWrapMode::Extend);
        let response: Response = ui.put(rect, button);
        let color = if response.hovered() || selected == Some(i) { ACCENT } else { Color32::from_gray(150) };
        let side = if label_x < 0.0 { rect.right_center() } else { rect.left_center() };
        let line = match i {
            // The wheel's label is right above it.
            2 => vec![rect.center_bottom(), target],
            // The main buttons: across, then down.
            0 | 1 => vec![side, pos2(target.x, side.y), target],
            _ => {
                let bend = side.x + (target.x - side.x).signum() * 14.0;
                vec![side, pos2(bend, side.y), pos2(bend, target.y), target]
            }
        };
        ui.painter().line(line, Stroke::new(1.0, color));
        ui.painter().circle_filled(target, 3.5, color);
        if response.clicked() {
            clicked = Some(i);
        }
    }
    clicked
}

fn zone_guides(ui: &mut Ui, place: &Placement, selected: &[bool; 3]) -> Option<usize> {
    let mut clicked = None;
    for (i, name) in ["Front", "Middle", "Back"].into_iter().enumerate() {
        let corners = (place.share(-0.3, ZONE_EDGES[i]), place.share(0.3, ZONE_EDGES[i + 1]));
        let rect = Rect::from_min_max(corners.0, corners.1).shrink(2.0);
        let response = ui.interact(rect, ui.scope_id().with(("zone", i)), Sense::click());
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected[i], name));
        let stroke = match (selected[i], response.hovered()) {
            (true, _) => Stroke::new(2.0, ACCENT),
            (_, true) => Stroke::new(1.5, Color32::WHITE),
            _ => Stroke::new(1.0, Color32::from_gray(110)),
        };
        ui.painter().rect_stroke(rect, 4.0, stroke, StrokeKind::Inside);
        if response.clicked() {
            clicked = Some(i);
        }
    }
    clicked
}
