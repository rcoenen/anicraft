//! DefineShape4 encoding (Adobe SWF File Format Specification v19): solid, linear, radial,
//! focal and bitmap fills; `LINESTYLE2`; and the SHAPE edge records, with cubic-to-quadratic
//! subdivision of [`crate::cubic`].

use anicraft_doc::{BitmapId, Paint, Rgba, Spread, Stroke};
use anicraft_geom::{Affine, FillRule, Path, PathCmd, Rect, Vec2};
use crate::cubic::cubic_to_quads;
use crate::writer::{px_to_twips, signed_bits, signed_bits_of, Writer};

/// Twips per pixel.
const TWIPS: f32 = 20.0;
/// The SWF gradient space spans -16384..16384 units.
const GRADIENT_SPAN: f32 = 16384.0;
/// Cubic-to-quadratic tolerance, in twips.
const CUBIC_TOL: f64 = 0.25;

/// The fewest bits needed for the values `0..=max` (a fill or line style index, 1-based).
fn value_bits(max: usize) -> u32 {
    if max <= 1 {
        1
    } else {
        (max as u32).ilog2() + 1
    }
}

fn twips(v: f32) -> i32 {
    px_to_twips(v)
}

/// A gradient matrix that maps SWF gradient space onto the shape (twips).
fn gradient_matrix(frame: &Affine) -> Affine {
    Affine::scale(TWIPS, TWIPS).mul(frame).mul(&Affine::scale(1.0 / GRADIENT_SPAN, 1.0 / GRADIENT_SPAN))
}

/// A bitmap fill matrix: the paint's pixel→shape map, carried into twips.
fn bitmap_matrix(m: &Affine) -> Affine {
    Affine::scale(TWIPS, TWIPS).mul(m)
}

/// One fill style (deduplicated per shape).
enum FillStyle {
    Solid(Rgba),
    Gradient { linear: bool, spread: u8, linear_rgb: bool, stops: Vec<(f32, Rgba)>, matrix: Affine, focal: Option<f32> },
    Bitmap { bitmap: BitmapId, matrix: Affine, repeat: bool, smooth: bool },
}

impl FillStyle {
    fn from(paint: &Paint) -> FillStyle {
        match paint {
            Paint::Solid(c) => FillStyle::Solid(*c),
            Paint::Linear { start, end, stops, spread, linear_rgb } => {
                let h = (*end - *start) * 0.5;
                let mid = start.lerp(*end, 0.5);
                let frame = Affine { m: [h.x, h.y, -h.y, h.x, mid.x, mid.y] };
                FillStyle::Gradient {
                    linear: true,
                    spread: spread_code(*spread),
                    linear_rgb: *linear_rgb,
                    stops: stops.iter().map(|s| (s.offset, s.color)).collect(),
                    matrix: gradient_matrix(&frame),
                    focal: None,
                }
            }
            Paint::Radial { center, radius, stops, spread, linear_rgb, focal, matrix } => {
                let frame = matrix.mul(&Affine::translate(center.x, center.y)).mul(&Affine::scale(*radius, *radius));
                FillStyle::Gradient {
                    linear: false,
                    spread: spread_code(*spread),
                    linear_rgb: *linear_rgb,
                    stops: stops.iter().map(|s| (s.offset, s.color)).collect(),
                    matrix: gradient_matrix(&frame),
                    focal: (*focal != 0.0).then_some(*focal),
                }
            }
            Paint::Bitmap { bitmap, repeat, matrix } => FillStyle::Bitmap { bitmap: *bitmap, matrix: bitmap_matrix(matrix), repeat: *repeat, smooth: true },
        }
    }

    /// The style type byte.
    fn type_code(&self) -> u8 {
        match self {
            FillStyle::Solid(_) => 0x00,
            FillStyle::Gradient { linear: true, .. } => 0x10,
            FillStyle::Gradient { linear: false, focal: None, .. } => 0x12,
            FillStyle::Gradient { linear: false, focal: Some(_), .. } => 0x13,
            FillStyle::Bitmap { repeat: true, smooth: true, .. } => 0x40,
            FillStyle::Bitmap { repeat: false, smooth: true, .. } => 0x41,
            FillStyle::Bitmap { repeat: true, smooth: false, .. } => 0x42,
            FillStyle::Bitmap { repeat: false, smooth: false, .. } => 0x43,
        }
    }

    fn write(&self, w: &mut Writer, bitmap_char: &mut dyn FnMut(BitmapId) -> u16) {
        w.u8(self.type_code());
        match self {
            FillStyle::Solid(c) => w.rgba(*c),
            FillStyle::Gradient { spread, linear_rgb, stops, matrix, focal, .. } => {
                // SWF v19 FILLSTYLE: GradientMatrix precedes GRADIENT / FOCALGRADIENT.
                w.matrix(matrix);
                w.bits(u32::from(*spread), 2);
                w.bits(u32::from(*linear_rgb), 2);
                let stops: Vec<&(f32, Rgba)> = stops.iter().take(15).collect();
                w.bits(stops.len() as u32, 4);
                for (offset, color) in stops {
                    w.u8((offset.clamp(0.0, 1.0) * 255.0).round() as u8);
                    w.rgba(*color);
                }
                if let Some(focal) = focal {
                    w.fixed8(*focal);
                }
            }
            FillStyle::Bitmap { bitmap, matrix, .. } => {
                w.u16(bitmap_char(*bitmap));
                w.matrix(matrix);
            }
        }
    }
}

fn spread_code(s: Spread) -> u8 {
    match s {
        Spread::Pad => 0,
        Spread::Reflect => 1,
        Spread::Repeat => 2,
    }
}

/// One uniform line style.
struct LineStyle {
    width: u16,
    cap: u8,
    join: u8,
    color: Rgba,
    miter: u16,
    no_close: bool,
}

impl LineStyle {
    fn from(stroke: &Stroke, no_close: bool) -> LineStyle {
        use anicraft_doc::{Cap, Join};
        let cap = match stroke.style.cap {
            Cap::Round => 0,
            Cap::Butt => 1,
            Cap::Square => 2,
        };
        let join = match stroke.style.join {
            Join::Round => 0,
            Join::Bevel => 1,
            Join::Miter => 2,
        };
        let miter = (stroke.style.miter_limit * 256.0).round().clamp(0.0, u16::MAX as f32) as u16;
        LineStyle { width: (stroke.width * TWIPS).round().clamp(0.0, u16::MAX as f32) as u16, cap, join, color: stroke.color, miter, no_close }
    }

    fn write(&self, w: &mut Writer) {
        w.u16(self.width);
        w.bits(u32::from(self.cap), 2); // StartCapStyle
        w.bits(u32::from(self.join), 2); // JoinStyle
        w.bit(false); // HasFillFlag
        w.bit(false); // NoHScaleFlag
        w.bit(false); // NoVScaleFlag
        w.bit(false); // PixelHintingFlag
        w.bits(0, 5); // Reserved
        w.bit(self.no_close); // NoClose
        w.bits(u32::from(self.cap), 2); // EndCapStyle
        if self.join == 2 {
            w.u16(self.miter);
        }
        w.rgba(self.color);
    }
}

/// One filled or stroked region of a shape, drawn in order.
pub(crate) struct Layer<'a> {
    pub fill: Option<&'a Paint>,
    /// A uniform stroke (no dash, no width profile) over `path`; expanded strokes are drawn as
    /// filled layers instead.
    pub stroke: Option<&'a Stroke>,
    pub path: &'a Path,
}

pub(crate) struct ShapeInput<'a> {
    pub fill_rule: FillRule,
    pub layers: Vec<Layer<'a>>,
}

fn shape_bounds(input: &ShapeInput<'_>) -> Rect {
    let mut r = Rect::EMPTY;
    for layer in &input.layers {
        let pad = layer.stroke.map_or(0.0, Stroke::reach);
        r = r.union(&layer.path.bounds().inflate(pad));
    }
    r
}

fn sanitized_rect(bounds: Rect) -> Rect {
    if bounds.is_empty() || !bounds.min.is_finite() || !bounds.max.is_finite() {
        Rect::new(0.0, 0.0, 0.0, 0.0)
    } else {
        bounds
    }
}

/// Encodes a DefineShape4 body (everything after the ShapeId). `bitmap_char` assigns a bitmap
/// character id (and may emit its definition as a side effect).
pub(crate) fn encode_shape4(input: &ShapeInput<'_>, bitmap_char: &mut dyn FnMut(BitmapId) -> u16) -> Vec<u8> {
    let mut fill_styles: Vec<FillStyle> = Vec::new();
    let mut line_styles: Vec<LineStyle> = Vec::new();
    // Per-layer style indices (1-based; 0 = none), so the records need not re-derive them.
    let mut layer_fill: Vec<u32> = Vec::with_capacity(input.layers.len());
    let mut layer_line: Vec<u32> = Vec::with_capacity(input.layers.len());
    for layer in &input.layers {
        let fi = match layer.fill {
            Some(paint) => {
                // Deduplicate by equality: a shape has at most a couple of distinct paints.
                match fill_styles.iter().position(|f| f.matches(paint)) {
                    Some(i) => i as u32 + 1,
                    None => {
                        fill_styles.push(FillStyle::from(paint));
                        fill_styles.len() as u32
                    }
                }
            }
            None => 0,
        };
        let li = match layer.stroke {
            Some(stroke) => {
                if line_styles.is_empty() {
                    line_styles.push(LineStyle::from(stroke, path_is_open(layer.path)));
                }
                1
            }
            None => 0,
        };
        layer_fill.push(fi);
        layer_line.push(li);
    }

    let mut w = Writer::new();
    let bounds = sanitized_rect(shape_bounds(input));
    let r = bounds;
    w.rect(twips(r.min.x), twips(r.max.x), twips(r.min.y), twips(r.max.y));
    w.rect(twips(r.min.x), twips(r.max.x), twips(r.min.y), twips(r.max.y));
    w.bits(0, 5); // Reserved (UB5)
    w.bit(matches!(input.fill_rule, FillRule::NonZero)); // UsesFillWindingRule (1 = non-zero)
    w.bit(false); // UsesNonScalingStrokes
    w.bit(!line_styles.is_empty()); // UsesScalingStrokes

    write_count(&mut w, fill_styles.len());
    for style in &fill_styles {
        style.write(&mut w, bitmap_char);
    }
    write_count(&mut w, line_styles.len());
    for style in &line_styles {
        style.write(&mut w);
    }

    let fill_bits = value_bits(fill_styles.len());
    let line_bits = value_bits(line_styles.len());
    w.bits(fill_bits, 4);
    w.bits(line_bits, 4);

    write_records(&mut w, input, &layer_fill, &layer_line, fill_bits, line_bits);
    w.into_bytes()
}

impl FillStyle {
    fn matches(&self, paint: &Paint) -> bool {
        match (self, paint) {
            (FillStyle::Solid(a), Paint::Solid(b)) => a == b,
            (FillStyle::Gradient { linear: la, spread: sa, linear_rgb: ra, stops: sta, matrix: ma, focal: fa }, Paint::Linear { start, end, stops, spread, linear_rgb }) => {
                *la && spread_code(*spread) == *sa && *linear_rgb == *ra && fa.is_none() && stops_equal(sta, stops) && {
                    let h = (*end - *start) * 0.5;
                    let mid = start.lerp(*end, 0.5);
                    gradient_matrix(&Affine { m: [h.x, h.y, -h.y, h.x, mid.x, mid.y] }) == *ma
                }
            }
            (FillStyle::Gradient { linear: la, spread: sa, linear_rgb: ra, stops: sta, matrix: ma, focal: fa }, Paint::Radial { center, radius, stops, spread, linear_rgb, focal, matrix }) => {
                !*la && spread_code(*spread) == *sa && *linear_rgb == *ra && focal_option(*focal) == *fa && stops_equal(sta, stops) && {
                    let frame = matrix.mul(&Affine::translate(center.x, center.y)).mul(&Affine::scale(*radius, *radius));
                    gradient_matrix(&frame) == *ma
                }
            }
            (FillStyle::Bitmap { bitmap: a, matrix: ma, repeat: ra, .. }, Paint::Bitmap { bitmap, repeat, matrix }) => a == bitmap && ra == repeat && bitmap_matrix(matrix) == *ma,
            _ => false,
        }
    }
}

fn focal_option(f: f32) -> Option<f32> {
    (f != 0.0).then_some(f)
}

fn stops_equal(a: &[(f32, Rgba)], b: &[anicraft_doc::GradientStop]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|((o, c), s)| (*o - s.offset).abs() < 1e-4 && *c == s.color)
}

fn path_is_open(path: &Path) -> bool {
    !matches!(path.cmds.last(), Some(PathCmd::Close))
}

fn write_count(w: &mut Writer, n: usize) {
    if n >= 0xff {
        w.u8(0xff);
        w.u16(n as u16);
    } else {
        w.u8(n as u8);
    }
}

struct RecordCursor {
    pen: (i32, i32),
    /// Current style slots (1-based values, 0 = none): fill0, fill1, line.
    state: (u32, u32, u32),
    fill_bits: u32,
    line_bits: u32,
}

struct StyleChange {
    move_delta: Option<(i32, i32)>,
    fill0: Option<u32>,
    fill1: Option<u32>,
    line: Option<u32>,
}

fn write_records(w: &mut Writer, input: &ShapeInput<'_>, layer_fill: &[u32], layer_line: &[u32], fill_bits: u32, line_bits: u32) {
    let mut cur = RecordCursor { pen: (0, 0), state: (0, 0, 0), fill_bits, line_bits };
    for (i, layer) in input.layers.iter().enumerate() {
        let tf0 = layer_fill[i];
        let tf1 = 0;
        let tl = layer_line[i];
        emit_path(w, layer.path, (tf0, tf1), tl, &mut cur);
    }
    w.bits(0, 6); // EndShapeRecord
}

fn emit_path(w: &mut Writer, path: &Path, target_fill: (u32, u32), target_line: u32, cur: &mut RecordCursor) {
    let (tf0, tf1) = target_fill;
    // Emit one style change at the path's first MoveTo; later MoveTos carry the same style.
    let mut first = true;
    let mut subpath_start = cur.pen;
    for cmd in &path.cmds {
        match *cmd {
            PathCmd::MoveTo(p) => {
                let (px, py) = (twips(p.x), twips(p.y));
                if first {
                    // Set any changed style slots alongside the move.
                    let mut fill0 = None;
                    let mut fill1 = None;
                    let mut line = None;
                    if tf0 != cur.state.0 {
                        fill0 = Some(tf0);
                        cur.state.0 = tf0;
                    }
                    if tf1 != cur.state.1 {
                        fill1 = Some(tf1);
                        cur.state.1 = tf1;
                    }
                    if target_line != cur.state.2 {
                        line = Some(target_line);
                        cur.state.2 = target_line;
                    }
                    // SWF STYLECHANGERECORD MoveDeltaX/Y are absolute coordinates from shape origin.
                    style_change(w, StyleChange { move_delta: Some((px, py)), fill0, fill1, line }, cur.fill_bits, cur.line_bits);
                    first = false;
                } else {
                    style_change(w, StyleChange { move_delta: Some((px, py)), fill0: None, fill1: None, line: None }, cur.fill_bits, cur.line_bits);
                }
                cur.pen = (px, py);
                subpath_start = (px, py);
            }
            PathCmd::LineTo(p) => {
                let (px, py) = (twips(p.x), twips(p.y));
                straight_edge(w, px - cur.pen.0, py - cur.pen.1);
                cur.pen = (px, py);
            }
            PathCmd::QuadTo(c, p) => {
                let (cx, cy) = (twips(c.x), twips(c.y));
                let (px, py) = (twips(p.x), twips(p.y));
                // SWF CURVEDEDGERECORD: control is delta from pen; anchor is delta from control.
                curved_edge(w, cx - cur.pen.0, cy - cur.pen.1, px - cx, py - cy);
                cur.pen = (px, py);
            }
            PathCmd::CubicTo(c1, c2, p) => {
                let (c1x, c1y) = (twips(c1.x), twips(c1.y));
                let (c2x, c2y) = (twips(c2.x), twips(c2.y));
                let (px, py) = (twips(p.x), twips(p.y));
                let mut quads = Vec::new();
                cubic_to_quads(
                    Vec2::new(cur.pen.0 as f32, cur.pen.1 as f32),
                    Vec2::new(c1x as f32, c1y as f32),
                    Vec2::new(c2x as f32, c2y as f32),
                    Vec2::new(px as f32, py as f32),
                    CUBIC_TOL,
                    &mut quads,
                );
                for q in quads {
                    let (qx, qy) = (q.control.x.round() as i32, q.control.y.round() as i32);
                    let (ax, ay) = (q.end.x.round() as i32, q.end.y.round() as i32);
                    curved_edge(w, qx - cur.pen.0, qy - cur.pen.1, ax - qx, ay - qy);
                    cur.pen = (ax, ay);
                }
            }
            PathCmd::Close => {
                if cur.pen != subpath_start {
                    straight_edge(w, subpath_start.0 - cur.pen.0, subpath_start.1 - cur.pen.1);
                    cur.pen = subpath_start;
                }
            }
        }
    }
}

fn style_change(w: &mut Writer, change: StyleChange, fill_bits: u32, line_bits: u32) {
    w.bit(false); // TypeFlag = 0 (style change)
    w.bit(false); // StateNewStyles = 0
    w.bit(change.line.is_some()); // StateLineStyle
    w.bit(change.fill1.is_some()); // StateFillStyle1
    w.bit(change.fill0.is_some()); // StateFillStyle0
    w.bit(change.move_delta.is_some()); // StateMoveTo
    if let Some((dx, dy)) = change.move_delta {
        let nb = signed_bits_of(&[dx, dy]).max(1);
        w.bits(nb, 5);
        w.sbits(dx, nb);
        w.sbits(dy, nb);
    }
    if let Some(v) = change.fill0 {
        w.bits(v, fill_bits);
    }
    if let Some(v) = change.fill1 {
        w.bits(v, fill_bits);
    }
    if let Some(v) = change.line {
        w.bits(v, line_bits);
    }
}

/// SWF v19 STRAIGHTEDGERECORD / CURVEDEDGERECORD: `NumBits` is UB[4], two less than the
/// bits per value, so one record's deltas hold at most 17 signed bits. A longer edge is
/// written as several shorter ones along the same line or curve.
const MAX_EDGE_BITS: u32 = 17;

fn straight_edge(w: &mut Writer, dx: i32, dy: i32) {
    if dx == 0 && dy == 0 {
        return;
    }
    if signed_bits_of(&[dx, dy]) > MAX_EDGE_BITS {
        let (hx, hy) = (dx / 2, dy / 2);
        straight_edge(w, hx, hy);
        straight_edge(w, dx - hx, dy - hy);
        return;
    }
    w.bit(true); // TypeFlag
    w.bit(true); // StraightFlag
    if dx == 0 {
        let nb = signed_bits(dy).max(2);
        w.bits(nb - 2, 4);
        w.bit(false); // GeneralLineFlag = 0
        w.bit(true); // VertLineFlag = 1
        w.sbits(dy, nb);
    } else if dy == 0 {
        let nb = signed_bits(dx).max(2);
        w.bits(nb - 2, 4);
        w.bit(false); // GeneralLineFlag = 0
        w.bit(false); // VertLineFlag = 0
        w.sbits(dx, nb);
    } else {
        let nb = signed_bits_of(&[dx, dy]).max(2);
        w.bits(nb - 2, 4);
        w.bit(true); // GeneralLineFlag = 1
        w.sbits(dx, nb);
        w.sbits(dy, nb);
    }
}

fn curved_edge(w: &mut Writer, cx: i32, cy: i32, ax: i32, ay: i32) {
    if signed_bits_of(&[cx, cy, ax, ay]) > MAX_EDGE_BITS {
        // Split at t = 1/2 (de Casteljau), on whole twips, from the pen at the origin.
        let (c, p) = ((i64::from(cx), i64::from(cy)), (i64::from(cx) + i64::from(ax), i64::from(cy) + i64::from(ay)));
        let half = |a: (i64, i64), b: (i64, i64)| ((a.0 + b.0).div_euclid(2), (a.1 + b.1).div_euclid(2));
        let c1 = half((0, 0), c);
        let c2 = half(c, p);
        let m = half(c1, c2);
        let d = |a: (i64, i64), b: (i64, i64)| (i32::try_from(b.0 - a.0).unwrap_or(0), i32::try_from(b.1 - a.1).unwrap_or(0));
        let (q1, a1, q2, a2) = (d((0, 0), c1), d(c1, m), d(m, c2), d(c2, p));
        curved_edge(w, q1.0, q1.1, a1.0, a1.1);
        curved_edge(w, q2.0, q2.1, a2.0, a2.1);
        return;
    }
    w.bit(true); // TypeFlag
    w.bit(false); // StraightFlag = 0
    let nb = signed_bits_of(&[cx, cy, ax, ay]).max(2);
    w.bits(nb - 2, 4);
    w.sbits(cx, nb);
    w.sbits(cy, nb);
    w.sbits(ax, nb);
    w.sbits(ay, nb);
}
