//! Round-trip tests: export a document, parse the result structurally, and verify headers,
//! tag framing, and shape edge structure.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashMap;
use std::sync::Arc;

use anicraft_doc::{
    BlendMode, Cap, ColorEffect, Dash, Document, Element, ElementId, ElementKind, Join, Keyframe, Layer, LayerId,
    LoopMode, Paint, Rgba, Shape, Stage, Stroke, StrokeStyle, Symbol, SymbolId, SymbolKind, Timeline,
};
use anicraft_geom::{Affine as GeomAffine, FillRule, Path as GeomPath, Vec2};

use crate::export::{ExportOptions, export};
use crate::reader::{parse, shape_edges};

const DEFINE_SHAPE4: u16 = 83;
const DEFINE_SPRITE: u16 = 39;
const PLACE_OBJECT3: u16 = 70;
const FILE_ATTRIBUTES: u16 = 69;

fn make_doc() -> Document {
    Document { stage: Stage { width: 550, height: 400, fps: 24.0, background: Rgba::WHITE }, ..Document::default() }
}

fn add_shape(doc: &mut Document, path: GeomPath, fill: Option<Paint>, stroke: Option<Stroke>) {
    let shape = Shape { path: Arc::new(path), fill, stroke, fill_rule: FillRule::NonZero, merge: false, warp: None, primitive: None };
    let el = Element { id: ElementId(doc.alloc_id()), name: String::new(), transform: GeomAffine::IDENTITY, color: ColorEffect::None, kind: ElementKind::Shape(shape) };
    let tl = doc.timeline_mut(0);
    let layer = Arc::make_mut(&mut tl.layers[0]);
    let kf = Arc::make_mut(&mut layer.keyframes[0]);
    kf.elements.push(Arc::new(el));
}

fn set_frames(doc: &mut Document, n: u32) {
    let tl = doc.timeline_mut(0);
    let layer = Arc::make_mut(&mut tl.layers[0]);
    Arc::make_mut(&mut layer.keyframes[0]).duration = n;
}

fn export_doc(doc: &Document, compress: bool) -> Vec<u8> {
    export(doc, &ExportOptions { compress, version: 10, use_network: false, ..ExportOptions::default() }).expect("export").swf
}

#[test]
fn a_minimal_movie_exports_a_compressed_swf_with_as3() {
    let mut doc = make_doc();
    set_frames(&mut doc, 12);
    let data = export_doc(&doc, true);
    assert_eq!(&data[0..3], b"CWS");
    assert!(data[3] >= 10);
    let swf = parse(&data).expect("parse");
    assert_eq!(swf.version, 10);
    assert_eq!(swf.frame_rate, 24 * 256);
    assert_eq!(swf.frame_count, 12);
    // FileAttributes sets ActionScript3 (0x0800_0000).
    let fa = swf.tags.iter().find(|(c, _)| *c == FILE_ATTRIBUTES).expect("FileAttributes");
    assert_eq!(fa.1, vec![0x08, 0x00, 0x00, 0x00]);
    // Ends with End.
    assert_eq!(swf.tags.last().map(|(c, _)| *c), Some(0));
}

#[test]
fn uncompressed_movie_declares_its_exact_length() {
    let doc = make_doc();
    let data = export_doc(&doc, false);
    assert_eq!(&data[0..3], b"FWS");
    let declared = u32::from_le_bytes([data[4], data[5], data[6], data[7]]) as usize;
    assert_eq!(declared, data.len());
    parse(&data).expect("parse");
}

#[test]
fn a_cubic_shape_exports_quadratic_edges() {
    let mut doc = make_doc();
    // A circle drawn with cubic arcs.
    add_shape(&mut doc, GeomPath::ellipse(0.0, 0.0, 80.0, 80.0), Some(Paint::Solid(Rgba::hex(0xff0000))), None);
    let data = export_doc(&doc, true);
    let swf = parse(&data).expect("parse");
    let shape = swf.tags.iter().find(|(c, _)| *c == DEFINE_SHAPE4).expect("DefineShape4");
    // Body is ShapeId (2 bytes) then the shape records.
    let (straight, curved, _moves) = shape_edges(&shape.1[2..]).expect("shape edges");
    assert!(curved > 0, "a cubic ellipse subdivides into quadratic curves: {straight} straight, {curved} curved");
}

#[test]
fn a_rect_exports_straight_edges() {
    let mut doc = make_doc();
    add_shape(&mut doc, GeomPath::rect(0.0, 0.0, 100.0, 100.0), Some(Paint::Solid(Rgba::hex(0x00ff00))), None);
    let data = export_doc(&doc, true);
    let swf = parse(&data).expect("parse");
    let shape = swf.tags.iter().find(|(c, _)| *c == DEFINE_SHAPE4).expect("DefineShape4");
    let char_id = u16::from_le_bytes([shape.1[0], shape.1[1]]);
    assert!(char_id >= 1, "SWF character IDs are 1-based (0 is root)");
    let (straight, curved, _) = shape_edges(&shape.1[2..]).expect("shape edges");
    assert_eq!(straight, 4, "a closed rectangle emits 4 straight edges");
    assert_eq!(curved, 0);
}

#[test]
fn gradient_fill_and_uniform_stroke_encode_valid_define_shape4_and_place_object3() {
    let mut doc = make_doc();
    let stops = vec![
        anicraft_doc::GradientStop { offset: 0.0, color: Rgba::hex(0xff0000) },
        anicraft_doc::GradientStop { offset: 1.0, color: Rgba::hex(0x0000ff) },
    ];
    let fill = Paint::Radial {
        center: Vec2::new(50.0, 50.0),
        radius: 50.0,
        stops,
        spread: anicraft_doc::Spread::Pad,
        linear_rgb: false,
        focal: 0.5,
        matrix: GeomAffine::IDENTITY,
    };
    let stroke = Stroke::new(Rgba::hex(0x112233), 3.0).with_style(StrokeStyle {
        cap: Cap::Square,
        join: Join::Miter,
        miter_limit: 4.0,
        dash: None,
    });
    add_shape(&mut doc, GeomPath::rect(10.0, 20.0, 100.0, 80.0), Some(fill), Some(stroke));

    let data = export_doc(&doc, false);
    let swf = parse(&data).expect("parse");
    let shape = swf.tags.iter().find(|(c, _)| *c == DEFINE_SHAPE4).expect("DefineShape4");
    let (straight, curved, _) = shape_edges(&shape.1[2..]).expect("gradient + stroke DefineShape4 parses");
    assert_eq!(straight, 4);
    assert_eq!(curved, 0);

    let place = swf.tags.iter().find(|(c, _)| *c == PLACE_OBJECT3).expect("PlaceObject3");
    // PlaceObject3 byte 0: HasMatrix (0x04) | HasCharacter (0x02) = 0x06; byte 1: 0x00.
    assert_eq!(place.1[0], 0x06, "PlaceObject3 flags1 must have HasMatrix | HasCharacter");
    assert_eq!(place.1[1], 0x00, "PlaceObject3 flags2 must be 0 when no blend/filters");
}

#[test]
fn a_dashed_stroke_expands_to_a_filled_shape() {
    let mut doc = make_doc();
    let style = StrokeStyle { cap: Cap::Round, join: Join::Round, miter_limit: 3.0, dash: Dash::dashed(6.0, 3.0) };
    let stroke = Stroke::new(Rgba::hex(0x0000ff), 4.0).with_style(style);
    add_shape(&mut doc, GeomPath::line(Vec2::new(0.0, 0.0), Vec2::new(100.0, 0.0)), None, Some(stroke));
    let data = export_doc(&doc, true);
    let swf = parse(&data).expect("parse");
    // The expanded outline is a filled shape (no line style). We only check it parses and has a shape.
    let shapes: Vec<_> = swf.tags.iter().filter(|(c, _)| *c == DEFINE_SHAPE4).collect();
    assert!(!shapes.is_empty());
    for (_, body) in &shapes {
        shape_edges(&body[2..]).expect("expanded stroke outline parses");
    }
}

#[test]
fn a_nested_movie_clip_exports_a_sprite_and_place_object() {
    let mut doc = make_doc();
    // A symbol containing one shape.
    let sid = SymbolId(doc.alloc_id());
    let mut layer = Layer::new(LayerId(doc.alloc_id()), "Layer 1");
    let shape = Shape { path: Arc::new(GeomPath::rect(0.0, 0.0, 50.0, 50.0)), fill: Some(Paint::Solid(Rgba::hex(0xff8800))), stroke: None, fill_rule: FillRule::NonZero, merge: false, warp: None, primitive: None };
    layer.keyframes[0] = Arc::new(Keyframe { start: 0, duration: 1, elements: vec![Arc::new(Element { id: ElementId(doc.alloc_id()), name: String::new(), transform: GeomAffine::IDENTITY, color: ColorEffect::None, kind: ElementKind::Shape(shape) })], tween: None, motion: None, hints: Vec::new(), label: String::new(), sound: None, script: None, pose: Default::default(), effects: Default::default() });
    let symbol = Symbol { id: sid, name: "Clip".into(), kind: SymbolKind::MovieClip, linkage: None, scale_grid: None, scale_grid_kept: None, timeline: Timeline { layers: vec![Arc::new(layer)] } };
    doc.library.push(Arc::new(symbol));

    // Place the symbol on the stage.
    let el_id = ElementId(doc.alloc_id());
    let tl = doc.timeline_mut(0);
    let layer = Arc::make_mut(&mut tl.layers[0]);
    let kf = Arc::make_mut(&mut layer.keyframes[0]);
    kf.elements.push(Arc::new(Element {
        id: el_id,
        name: "hero".into(),
        transform: GeomAffine::translate(10.0, 20.0),
        color: ColorEffect::None,
        kind: ElementKind::Symbol { symbol: sid, loop_mode: LoopMode::Loop, first_frame: 0, blend: BlendMode::Normal, filters: Vec::new(), events: Vec::new(), pivot: None },
    }));

    let data = export_doc(&doc, true);
    let swf = parse(&data).expect("parse");
    assert!(swf.tags.iter().any(|(c, _)| *c == DEFINE_SPRITE), "a DefineSprite for the symbol");
    assert!(swf.tags.iter().any(|(c, _)| *c == PLACE_OBJECT3), "a PlaceObject3 for the instance");
}

#[test]
fn export_is_deterministic() {
    let mut doc = make_doc();
    set_frames(&mut doc, 5);
    add_shape(&mut doc, GeomPath::rounded_rect(0.0, 0.0, 90.0, 60.0, 8.0), Some(Paint::Solid(Rgba::hex(0x336699))), None);
    let a = export_doc(&doc, true);
    let b = export_doc(&doc, true);
    assert_eq!(a, b);
}

#[test]
fn as3_frame_script_emits_verified_do_abc_and_symbol_class() {
    let mut doc = make_doc();
    set_frames(&mut doc, 3);
    let tl = doc.timeline_mut(0);
    let layer = Arc::make_mut(&mut tl.layers[0]);
    let kf = Arc::make_mut(&mut layer.keyframes[0]);
    kf.script = Some(anicraft_actions::FrameScript::Source(Arc::new(anicraft_actions::SourceScript::new(
        anicraft_actions::Language::ActionScript3,
        "var count:int = 1;\nstop();\ntrace(\"ready\");",
    ))));

    let out = export(&doc, &ExportOptions { compress: false, ..ExportOptions::default() }).expect("export");
    assert_eq!(out.report.scripts_compiled, 1);
    assert_eq!(out.report.scripts_unsupported, 0);

    let swf = parse(&out.swf).expect("parse");
    let do_abc = swf.tags.iter().find(|(c, _)| *c == 82).map(|(_, b)| b.as_slice()).expect("DoABC tag 82");
    assert!(swf.tags.iter().any(|(c, _)| *c == 76), "SymbolClass tag 76");
    // DoABC payload: 4-byte flags + NUL-terminated name + ABC bytes.
    let nul = do_abc[4..].iter().position(|&b| b == 0).expect("DoABC name NUL");
    let abc = &do_abc[4 + nul + 1..];
    let issues = anicraft_avm2::verify::verify(abc);
    assert!(issues.is_empty(), "AVM2 verifier issues: {issues:?}");
}

#[test]
fn as2_frame_and_instance_scripts_auto_select_avm1_swf8() {
    let mut doc = make_doc();
    set_frames(&mut doc, 3);
    // Add an AS2 frame script on frame 1.
    let tl = doc.timeline_mut(0);
    let layer = Arc::make_mut(&mut tl.layers[0]);
    let kf = Arc::make_mut(&mut layer.keyframes[0]);
    kf.script = Some(anicraft_actions::FrameScript::Source(Arc::new(anicraft_actions::SourceScript::new(
        anicraft_actions::Language::ActionScript1or2,
        "stop(); trace(\"avm1\");",
    ))));

    // Add a Button symbol and place an instance with an `on (release)` script.
    let btn_id = SymbolId(doc.alloc_id());
    let mut btn_layer = Layer::new(LayerId(doc.alloc_id()), "Up");
    let shape = Shape { path: Arc::new(GeomPath::rect(0.0, 0.0, 40.0, 20.0)), fill: Some(Paint::Solid(Rgba::hex(0x0088ff))), stroke: None, fill_rule: FillRule::NonZero, merge: false, warp: None, primitive: None };
    btn_layer.keyframes[0] = Arc::new(Keyframe { start: 0, duration: 1, elements: vec![Arc::new(Element { id: ElementId(doc.alloc_id()), name: String::new(), transform: GeomAffine::IDENTITY, color: ColorEffect::None, kind: ElementKind::Shape(shape) })], tween: None, motion: None, hints: Vec::new(), label: String::new(), sound: None, script: None, pose: Default::default(), effects: Default::default() });
    doc.library.push(Arc::new(Symbol { id: btn_id, name: "PlayBtn".into(), kind: SymbolKind::Button, linkage: None, scale_grid: None, scale_grid_kept: None, timeline: Timeline { layers: vec![Arc::new(btn_layer)] } }));

    let el_id = ElementId(doc.alloc_id());
    doc.set_instance_script(el_id, "on (release) { play(); }".into());
    let tl = doc.timeline_mut(0);
    let layer = Arc::make_mut(&mut tl.layers[0]);
    let kf = Arc::make_mut(&mut layer.keyframes[0]);
    kf.elements.push(Arc::new(Element {
        id: el_id,
        name: "play_btn".into(),
        transform: GeomAffine::translate(50.0, 50.0),
        color: ColorEffect::None,
        kind: ElementKind::Symbol { symbol: btn_id, loop_mode: LoopMode::Loop, first_frame: 0, blend: BlendMode::Normal, filters: Vec::new(), events: Vec::new(), pivot: None },
    }));

    let out = export(&doc, &ExportOptions { compress: false, ..ExportOptions::default() }).expect("export");
    assert_eq!(out.report.scripts_compiled, 2);
    assert_eq!(out.report.scripts_unsupported, 0);

    let swf = parse(&out.swf).expect("parse");
    assert_eq!(swf.version, 8, "AVM1 auto-target uses SWF v8");
    let fa = swf.tags.iter().find(|(c, _)| *c == FILE_ATTRIBUTES).expect("FileAttributes");
    assert_eq!(fa.1[0] & 0x08, 0, "FileAttributes.ActionScript3 must be 0 for AVM1");
    let do_action = swf.tags.iter().find(|(c, _)| *c == 12).map(|(_, b)| b.as_slice()).expect("DoAction tag 12");
    assert_eq!(anicraft_avm1::verify(do_action), Vec::<String>::new());
    let btn = swf.tags.iter().find(|(c, _)| *c == 34).map(|(_, b)| b.as_slice()).expect("DefineButton2 tag 34");
    let action_offset = u16::from_le_bytes([btn[3], btn[4]]);
    assert!(action_offset > 0, "DefineButton2 must have non-zero ActionOffset for on(release)");
}

#[test]
fn multi_scene_export_removes_previous_scene_objects_before_next_scene() {
    let mut doc = make_doc();
    add_shape(&mut doc, GeomPath::rect(0.0, 0.0, 40.0, 40.0), Some(Paint::Solid(Rgba::hex(0xff0000))), None);
    let mut scene2 = anicraft_doc::Scene::new("Scene 2");
    let lid = LayerId(doc.alloc_id());
    scene2.timeline.layers.push(Arc::new(Layer::new(lid, "Layer 1")));
    doc.scenes.push(Arc::new(scene2));

    let data = export_doc(&doc, false);
    let swf = parse(&data).expect("parse");
    // Between Scene 1's ShowFrame and Scene 2's ShowFrame, RemoveObject2 (tag 28) must clear Scene 1's shape.
    let first_show = swf.tags.iter().position(|(c, _)| *c == 1).expect("first ShowFrame");
    let has_remove_after = swf.tags[first_show + 1..].iter().any(|(c, _)| *c == 28);
    assert!(has_remove_after, "Scene 2 must remove live objects from Scene 1 via RemoveObject2");
}

#[test]
fn sibling_as2_class_emits_do_init_action_and_expands_includes() {
    let mut doc = make_doc();
    let tl = doc.timeline_mut(0);
    let layer = Arc::make_mut(&mut tl.layers[0]);
    let kf = Arc::make_mut(&mut layer.keyframes[0]);
    kf.script = Some(anicraft_actions::FrameScript::Source(Arc::new(anicraft_actions::SourceScript::new(
        anicraft_actions::Language::ActionScript1or2,
        "#include \"helper.as\"\nvar h = new Hero();",
    ))));

    let opts = ExportOptions {
        compress: false,
        as2_files: vec![
            ("helper.as".into(), "var ready = true;".into()),
            ("Hero.as".into(), "\u{feff}class Hero { var hp:Number = 5; function Hero() { hp = 10; } }".into()),
        ],
        ..ExportOptions::default()
    };
    let out = export(&doc, &opts).expect("export");
    assert_eq!(out.report.scripts_compiled, 2);
    assert_eq!(out.report.scripts_unsupported, 0);
    let swf = parse(&out.swf).expect("parse");
    assert!(swf.tags.iter().any(|(c, _)| *c == 59), "DoInitAction tag 59 must be emitted for Hero.as");
}

#[test]
fn button_state_sound_emits_define_button_sound_tag_17() {
    let mut doc = make_doc();
    let sid = anicraft_doc::SoundId(doc.alloc_id());
    let wav = anicraft_audio::wav::encode(11_025, 1, &[0.0, 0.25, -0.25, 0.0], anicraft_audio::wav::Bits::Int16);
    doc.sounds.push(Arc::new(anicraft_doc::Sound::from_data(sid, "blip.wav", wav).expect("wav")));

    let btn_id = SymbolId(doc.alloc_id());
    let mut btn_layer = Layer::new(LayerId(doc.alloc_id()), "States");
    let mut over_kf = Keyframe::new(1, 1);
    over_kf.sound = Some(anicraft_doc::FrameSound::new(sid));
    btn_layer.keyframes.push(Arc::new(over_kf));
    doc.library.push(Arc::new(Symbol {
        id: btn_id,
        name: "ClickBtn".into(),
        kind: SymbolKind::Button,
        linkage: None,
        scale_grid: None,
        scale_grid_kept: None,
        timeline: Timeline { layers: vec![Arc::new(btn_layer)] },
    }));

    let el_id = ElementId(doc.alloc_id());
    let tl = doc.timeline_mut(0);
    let layer = Arc::make_mut(&mut tl.layers[0]);
    let kf = Arc::make_mut(&mut layer.keyframes[0]);
    kf.elements.push(Arc::new(Element {
        id: el_id,
        name: String::new(),
        transform: GeomAffine::IDENTITY,
        color: ColorEffect::None,
        kind: ElementKind::Symbol { symbol: btn_id, loop_mode: LoopMode::Loop, first_frame: 0, blend: BlendMode::Normal, filters: Vec::new(), events: Vec::new(), pivot: None },
    }));

    let data = export_doc(&doc, false);
    let swf = parse(&data).expect("parse");
    let bs = swf.tags.iter().find(|(c, _)| *c == 17).map(|(_, b)| b.as_slice()).expect("DefineButtonSound tag 17");
    let sound0 = u16::from_le_bytes([bs[2], bs[3]]);
    let sound1 = u16::from_le_bytes([bs[4], bs[5]]);
    assert_eq!(sound0, 0, "Up state has no sound");
    assert!(sound1 > 0, "Over state (slot 1) must reference the defined sound");
}

// ----- review fixes -----------------------------------------------------------------------------

use crate::reader::{Placed, button_records, place_object3, shape_bitmap_ids, sprite_tags};

const DEFINE_MORPH_SHAPE2: u16 = 84;
const SOUND_STREAM_BLOCK: u16 = 19;
const SHOW_FRAME: u16 = 1;

fn rect_el(doc: &mut Document, w: f32, h: f32) -> Arc<Element> {
    let shape = Shape { path: Arc::new(GeomPath::rect(0.0, 0.0, w, h)), fill: Some(Paint::Solid(Rgba::hex(0x3366cc))), stroke: None, fill_rule: FillRule::NonZero, merge: false, warp: None, primitive: None };
    Arc::new(Element { id: ElementId(doc.alloc_id()), name: String::new(), transform: GeomAffine::IDENTITY, color: ColorEffect::None, kind: ElementKind::Shape(shape) })
}

fn keyframe(start: u32, duration: u32, elements: Vec<Arc<Element>>) -> Arc<Keyframe> {
    let mut k = Keyframe::new(start, duration);
    k.elements = elements;
    Arc::new(k)
}

fn instance(id: ElementId, symbol: SymbolId, loop_mode: LoopMode, first_frame: u32, blend: BlendMode, filters: Vec<anicraft_doc::FilterEntry>) -> Arc<Element> {
    Arc::new(Element {
        id,
        name: String::new(),
        transform: GeomAffine::IDENTITY,
        color: ColorEffect::None,
        kind: ElementKind::Symbol { symbol, loop_mode, first_frame, blend, filters, events: Vec::new(), pivot: None },
    })
}

fn add_symbol(doc: &mut Document, kind: SymbolKind, layers: Vec<Layer>) -> SymbolId {
    let id = SymbolId(doc.alloc_id());
    doc.library.push(Arc::new(Symbol { id, name: format!("Sym{}", id.0), kind, linkage: None, scale_grid: None, scale_grid_kept: None, timeline: Timeline { layers: layers.into_iter().map(Arc::new).collect() } }));
    id
}

fn root_layers(doc: &mut Document, layers: Vec<Layer>) {
    doc.timeline_mut(0).layers = layers.into_iter().map(Arc::new).collect();
}

/// The PlaceObject3 tags of `tags`, each with the frame it is on.
fn placements(tags: &[(u16, Vec<u8>)]) -> Vec<(u32, Placed)> {
    let mut frame = 0;
    let mut out = Vec::new();
    for (code, body) in tags {
        match *code {
            PLACE_OBJECT3 => out.push((frame, place_object3(body).expect("PlaceObject3 parses"))),
            SHOW_FRAME => frame += 1,
            _ => {}
        }
    }
    out
}

fn blur(n: f32) -> anicraft_doc::FilterEntry {
    anicraft_doc::FilterEntry { filter: anicraft_doc::Filter::Blur { blur_x: n, blur_y: n, quality: 1 }, enabled: true }
}

#[test]
fn a_mask_clips_the_layers_it_masks() {
    let mut doc = make_doc();
    let mask_id = LayerId(doc.alloc_id());
    let mut mask = Layer::new(mask_id, "Mask");
    mask.kind = anicraft_doc::LayerKind::Mask;
    mask.keyframes[0] = keyframe(0, 1, vec![rect_el(&mut doc, 40.0, 40.0)]);
    let mut art = Layer::new(LayerId(doc.alloc_id()), "Art");
    art.parent = Some(mask_id);
    art.keyframes[0] = keyframe(0, 1, vec![rect_el(&mut doc, 100.0, 100.0)]);
    root_layers(&mut doc, vec![mask, art]);

    let swf = parse(&export_doc(&doc, false)).expect("parse");
    let placed = placements(&swf.tags);
    let mask = placed.iter().map(|(_, p)| p).find(|p| p.clip.is_some()).expect("the mask is placed as a clipping layer");
    let art = placed.iter().map(|(_, p)| p).find(|p| p.clip.is_none()).expect("the masked art is placed");
    let clip = mask.clip.unwrap_or(0);
    assert!(mask.depth < art.depth && art.depth <= clip, "art at {} is inside the mask's range {}..={clip}", art.depth, mask.depth);
}

#[test]
fn an_unchanged_text_field_keeps_its_character_across_frames() {
    let mut doc = make_doc();
    set_frames(&mut doc, 4);
    let block = anicraft_doc::TextBlock {
        text: "type here".into(),
        box_width: 120.0,
        box_height: 20.0,
        field: Some(anicraft_doc::TextField::new(anicraft_doc::TextKind::Input)),
        ..anicraft_doc::TextBlock::default()
    };
    let el = Element { id: ElementId(doc.alloc_id()), name: "entry".into(), transform: GeomAffine::IDENTITY, color: ColorEffect::None, kind: ElementKind::Text(Arc::new(block)) };
    Arc::make_mut(&mut Arc::make_mut(&mut doc.timeline_mut(0).layers[0]).keyframes[0]).elements.push(Arc::new(el));

    let swf = parse(&export_doc(&doc, false)).expect("parse");
    let fields = swf.tags.iter().filter(|(c, _)| *c == 37).count();
    let placed_new = placements(&swf.tags).iter().filter(|(_, p)| p.character.is_some()).count();
    assert_eq!(fields, 1, "one DefineEditText for a field that never changes");
    assert_eq!(placed_new, 1, "the field is placed once, so what was typed stays");
}

#[test]
fn placements_are_written_in_depth_order() {
    let mut doc = make_doc();
    let els: Vec<_> = (0..16).map(|i| rect_el(&mut doc, 10.0 + i as f32, 10.0)).collect();
    Arc::make_mut(&mut Arc::make_mut(&mut doc.timeline_mut(0).layers[0]).keyframes[0]).elements = els;
    let a = export_doc(&doc, false);
    let b = export_doc(&doc, false);
    assert_eq!(a, b, "the same document writes the same bytes");
    let depths: Vec<u16> = placements(&parse(&a).expect("parse").tags).iter().map(|(_, p)| p.depth).collect();
    assert!(depths.windows(2).all(|w| w[0] < w[1]), "{depths:?}");
}

#[test]
fn a_bitmap_fill_never_refers_to_an_undefined_character() {
    let mut doc = make_doc();
    let fill = Paint::Bitmap { bitmap: anicraft_doc::BitmapId(9_999), repeat: false, matrix: GeomAffine::IDENTITY };
    add_shape(&mut doc, GeomPath::rect(0.0, 0.0, 30.0, 30.0), Some(fill), None);
    let out = export(&doc, &ExportOptions { compress: false, ..ExportOptions::default() }).expect("export");
    let swf = parse(&out.swf).expect("parse");
    let defined: Vec<u16> = swf.tags.iter().filter(|(c, _)| *c == 36).map(|(_, b)| u16::from_le_bytes([b[0], b[1]])).collect();
    for (_, body) in swf.tags.iter().filter(|(c, _)| *c == DEFINE_SHAPE4) {
        for id in shape_bitmap_ids(&body[2..]).expect("fill styles parse") {
            assert!(defined.contains(&id), "bitmap fill refers to undefined character {id}");
        }
    }
    assert!(out.report.notes.iter().any(|n| n.contains("bitmap")), "the missing bitmap is reported: {:?}", out.report.notes);
}

#[test]
fn too_many_filters_are_capped_and_reported() {
    let mut doc = make_doc();
    let empty = Layer::new(LayerId(doc.alloc_id()), "L");
    let clip = add_symbol(&mut doc, SymbolKind::MovieClip, vec![empty]);
    let id = ElementId(doc.alloc_id());
    let filters: Vec<_> = (0..300).map(|i| blur(i as f32 % 10.0)).collect();
    let inst = instance(id, clip, LoopMode::Loop, 0, BlendMode::Normal, filters.clone());
    Arc::make_mut(&mut Arc::make_mut(&mut doc.timeline_mut(0).layers[0]).keyframes[0]).elements.push(inst);
    let out = export(&doc, &ExportOptions { compress: false, ..ExportOptions::default() }).expect("export");
    let swf = parse(&out.swf).expect("parse");
    let written = placements(&swf.tags).iter().find_map(|(_, p)| p.filters).expect("a filter list");
    assert!(usize::from(written) < filters.len(), "the list is capped at what a UI8 counts");
    assert!(out.report.notes.iter().any(|n| n.contains("filters")), "the dropped filters are reported: {:?}", out.report.notes);
}

#[test]
fn removing_an_instances_filters_clears_them_in_the_player() {
    let mut doc = make_doc();
    let empty = Layer::new(LayerId(doc.alloc_id()), "L");
    let clip = add_symbol(&mut doc, SymbolKind::MovieClip, vec![empty]);
    let id = ElementId(doc.alloc_id());
    let mut layer = Layer::new(LayerId(doc.alloc_id()), "L");
    layer.keyframes = vec![
        keyframe(0, 1, vec![instance(id, clip, LoopMode::Loop, 0, BlendMode::Normal, vec![blur(4.0)])]),
        keyframe(1, 1, vec![instance(id, clip, LoopMode::Loop, 0, BlendMode::Normal, Vec::new())]),
    ];
    root_layers(&mut doc, vec![layer]);
    let swf = parse(&export_doc(&doc, false)).expect("parse");
    let placed = placements(&swf.tags);
    let (_, later) = placed.iter().find(|(f, _)| *f == 1).expect("frame 2 updates the instance");
    assert!(later.moved && later.character.is_none(), "frame 2 modifies the same instance");
    assert_eq!(later.filters, Some(0), "an empty filter list clears the old filters");
}

fn shape_tween_doc(end_size: f32, opacity: f32) -> Document {
    let mut doc = make_doc();
    let mut layer = Layer::new(LayerId(doc.alloc_id()), "Tween");
    let mut start = Keyframe::new(0, 4);
    start.elements = vec![rect_el(&mut doc, 40.0, 40.0)];
    start.tween = Some(anicraft_doc::Tween { kind: anicraft_doc::TweenKind::Shape, ..anicraft_doc::Tween::default() });
    layer.keyframes = vec![Arc::new(start), keyframe(4, 1, vec![rect_el(&mut doc, end_size, end_size)])];
    layer.opacity = opacity;
    root_layers(&mut doc, vec![layer]);
    doc
}

#[test]
fn a_morph_keeps_its_layers_opacity() {
    let doc = shape_tween_doc(80.0, 0.5);
    let swf = parse(&export_doc(&doc, false)).expect("parse");
    let morph = swf.tags.iter().find(|(c, _)| *c == DEFINE_MORPH_SHAPE2).map(|(_, b)| u16::from_le_bytes([b[0], b[1]])).expect("a morph shape");
    let placed = placements(&swf.tags);
    let p = placed.iter().map(|(_, p)| p).find(|p| p.character == Some(morph)).expect("the morph is placed");
    assert!(p.alpha_mul.is_some_and(|a| a < 256), "a half-opaque layer fades its morph: {:?}", p.alpha_mul);
}

#[test]
fn a_morph_edge_too_long_for_swf_falls_back_to_frames_and_is_reported() {
    // 5000 px is 100 000 twips: more than the 17 signed bits an edge record holds.
    let doc = shape_tween_doc(5_000.0, 1.0);
    let out = export(&doc, &ExportOptions { compress: false, ..ExportOptions::default() }).expect("export");
    let swf = parse(&out.swf).expect("parse");
    assert!(!swf.tags.iter().any(|(c, _)| *c == DEFINE_MORPH_SHAPE2), "no morph with truncated edges");
    assert!(out.report.notes.iter().any(|n| n.contains("17-bit")), "{:?}", out.report.notes);
    for (_, body) in swf.tags.iter().filter(|(c, _)| *c == DEFINE_SHAPE4) {
        shape_edges(&body[2..]).expect("the per-frame shapes parse");
    }
}

/// A three-frame graphic (a different shape on each frame) placed for three frames.
fn graphic_doc(loop_mode: LoopMode, first_frame: u32) -> Document {
    let mut doc = make_doc();
    let mut inner = Layer::new(LayerId(doc.alloc_id()), "Frames");
    inner.keyframes = (0..3).map(|f| keyframe(f, 1, vec![rect_el(&mut doc, 10.0 + 10.0 * f as f32, 10.0)])).collect();
    let g = add_symbol(&mut doc, SymbolKind::Graphic, vec![inner]);
    let mut layer = Layer::new(LayerId(doc.alloc_id()), "L");
    let id = ElementId(doc.alloc_id());
    layer.keyframes = vec![keyframe(0, 3, vec![instance(id, g, loop_mode, first_frame, BlendMode::Normal, Vec::new())])];
    root_layers(&mut doc, vec![layer]);
    doc
}

#[test]
fn a_graphic_keeps_its_first_frame_and_loop_mode() {
    let doc = graphic_doc(LoopMode::Loop, 1);
    let swf = parse(&export_doc(&doc, false)).expect("parse");
    let sprite_frames: HashMap<u16, u16> = swf.tags.iter().filter(|(c, _)| *c == DEFINE_SPRITE).map(|(_, b)| {
        let (id, frames, _) = sprite_tags(b).expect("sprite parses");
        (id, frames)
    }).collect();
    let placed = placements(&swf.tags);
    let chars: Vec<(u32, u16, bool)> = placed.iter().filter_map(|(f, p)| p.character.map(|c| (*f, c, p.moved))).collect();
    assert_eq!(chars.len(), 3, "each frame shows the graphic's own frame: {chars:?}");
    assert!(chars.windows(2).all(|w| w[0].1 != w[1].1), "the shown frame changes every frame: {chars:?}");
    assert!(chars[1..].iter().all(|c| c.2), "later frames replace the object at its depth: {chars:?}");
    assert!(chars.iter().all(|c| sprite_frames.get(&c.1) == Some(&1)), "each is one frame of the graphic");

    // Play once from frame 2 of 3: it reaches the last frame and stays there.
    let doc = graphic_doc(LoopMode::PlayOnce, 1);
    let swf = parse(&export_doc(&doc, false)).expect("parse");
    let shown: Vec<u16> = placements(&swf.tags).iter().filter_map(|(_, p)| p.character).collect();
    assert_eq!(shown.len(), 2, "frames 2 and 3, then it holds: {shown:?}");
}

#[test]
fn a_single_frame_graphic_keeps_its_childrens_blend_modes() {
    let mut doc = make_doc();
    let empty = Layer::new(LayerId(doc.alloc_id()), "L");
    let clip = add_symbol(&mut doc, SymbolKind::MovieClip, vec![empty]);
    let mut inner = Layer::new(LayerId(doc.alloc_id()), "Inner");
    let child = ElementId(doc.alloc_id());
    inner.keyframes[0] = keyframe(0, 1, vec![instance(child, clip, LoopMode::Loop, 0, BlendMode::Multiply, Vec::new())]);
    let g = add_symbol(&mut doc, SymbolKind::Graphic, vec![inner]);
    let id = ElementId(doc.alloc_id());
    Arc::make_mut(&mut Arc::make_mut(&mut doc.timeline_mut(0).layers[0]).keyframes[0]).elements.push(instance(id, g, LoopMode::SingleFrame, 0, BlendMode::Normal, Vec::new()));
    let swf = parse(&export_doc(&doc, false)).expect("parse");
    let blended = swf.tags.iter().filter(|(c, _)| *c == DEFINE_SPRITE).any(|(_, b)| {
        let (_, _, tags) = sprite_tags(b).expect("sprite parses");
        placements(&tags).iter().any(|(_, p)| p.blend.is_some())
    });
    assert!(blended, "the snapshot places its child with its blend mode");
}

#[test]
fn a_button_state_keeps_its_layers_opacity() {
    let mut doc = make_doc();
    let mut up = Layer::new(LayerId(doc.alloc_id()), "Up");
    up.keyframes[0] = keyframe(0, 1, vec![rect_el(&mut doc, 30.0, 30.0)]);
    up.opacity = 0.4;
    let btn = add_symbol(&mut doc, SymbolKind::Button, vec![up]);
    let id = ElementId(doc.alloc_id());
    Arc::make_mut(&mut Arc::make_mut(&mut doc.timeline_mut(0).layers[0]).keyframes[0]).elements.push(instance(id, btn, LoopMode::Loop, 0, BlendMode::Normal, Vec::new()));
    let swf = parse(&export_doc(&doc, false)).expect("parse");
    let body = swf.tags.iter().find(|(c, _)| *c == 34).map(|(_, b)| b.as_slice()).expect("DefineButton2");
    let records = button_records(body).expect("records parse");
    assert!(!records.is_empty());
    assert!(records.iter().all(|(_, a)| a.is_some_and(|a| a < 256)), "{records:?}");
}

#[test]
fn overlapping_stream_sounds_write_one_stream_and_report_the_other() {
    let mut doc = make_doc();
    let samples: Vec<f32> = (0..8_000).map(|i| ((i % 50) as f32 / 50.0) - 0.5).collect();
    let mut layers = Vec::new();
    for name in ["a.wav", "b.wav"] {
        let sid = anicraft_doc::SoundId(doc.alloc_id());
        let wav = anicraft_audio::wav::encode(11_025, 1, &samples, anicraft_audio::wav::Bits::Int16);
        doc.sounds.push(Arc::new(anicraft_doc::Sound::from_data(sid, name, wav).expect("wav")));
        let mut fs = anicraft_doc::FrameSound::new(sid);
        fs.sync = anicraft_doc::SoundSync::Stream;
        let mut k = Keyframe::new(0, 4);
        k.sound = Some(fs);
        let mut layer = Layer::new(LayerId(doc.alloc_id()), name);
        layer.keyframes = vec![Arc::new(k)];
        layers.push(layer);
    }
    root_layers(&mut doc, layers);
    let out = export(&doc, &ExportOptions { compress: false, ..ExportOptions::default() }).expect("export");
    let swf = parse(&out.swf).expect("parse");
    let mut per_frame = vec![0usize];
    for (c, _) in &swf.tags {
        match *c {
            SOUND_STREAM_BLOCK => *per_frame.last_mut().expect("a frame") += 1,
            SHOW_FRAME => per_frame.push(0),
            _ => {}
        }
    }
    assert!(per_frame.iter().any(|&n| n > 0), "the kept stream plays");
    assert!(per_frame.iter().all(|&n| n <= 1), "one SoundStreamBlock per frame: {per_frame:?}");
    assert!(out.report.notes.iter().any(|n| n.contains("stream")), "{:?}", out.report.notes);
}

#[test]
fn a_linked_symbol_made_only_from_code_is_still_defined() {
    let mut doc = make_doc();
    let mut inner = Layer::new(LayerId(doc.alloc_id()), "L");
    inner.keyframes[0] = keyframe(0, 1, vec![rect_el(&mut doc, 20.0, 20.0)]);
    let sid = add_symbol(&mut doc, SymbolKind::MovieClip, vec![inner]);
    let sym = doc.library.iter_mut().find(|s| s.id == sid).expect("symbol");
    Arc::make_mut(sym).linkage = Some(anicraft_doc::Linkage { class: "Hero".into(), base: String::new() });

    let out = export(&doc, &ExportOptions { compress: false, script_target: anicraft_doc::publish::SwfScriptTarget::ActionScript3, ..ExportOptions::default() }).expect("export");
    let swf = parse(&out.swf).expect("parse");
    let (char_id, _) = out.symbol_classes.iter().find(|(_, c)| c == "Hero").expect("Hero is listed for SymbolClass");
    assert!(
        swf.tags.iter().any(|(c, b)| *c == DEFINE_SPRITE && u16::from_le_bytes([b[0], b[1]]) == *char_id),
        "Hero's DefineSprite is written though nothing places it"
    );
}

fn button_with_over_sound(effect: anicraft_doc::SoundEffect) -> Vec<u8> {
    let mut doc = make_doc();
    let sid = anicraft_doc::SoundId(doc.alloc_id());
    let wav = anicraft_audio::wav::encode(11_025, 1, &[0.0, 0.25, -0.25, 0.0], anicraft_audio::wav::Bits::Int16);
    doc.sounds.push(Arc::new(anicraft_doc::Sound::from_data(sid, "blip.wav", wav).expect("wav")));
    let mut btn_layer = Layer::new(LayerId(doc.alloc_id()), "States");
    let mut over = Keyframe::new(1, 1);
    let mut fs = anicraft_doc::FrameSound::new(sid);
    fs.effect = effect;
    over.sound = Some(fs);
    btn_layer.keyframes.push(Arc::new(over));
    let btn = add_symbol(&mut doc, SymbolKind::Button, vec![btn_layer]);
    let id = ElementId(doc.alloc_id());
    Arc::make_mut(&mut Arc::make_mut(&mut doc.timeline_mut(0).layers[0]).keyframes[0]).elements.push(instance(id, btn, LoopMode::Loop, 0, BlendMode::Normal, Vec::new()));
    let swf = parse(&export_doc(&doc, false)).expect("parse");
    swf.tags.iter().find(|(c, _)| *c == 17).map(|(_, b)| b.clone()).expect("DefineButtonSound tag 17")
}

#[test]
fn a_button_sound_keeps_its_effect() {
    // Button id, slot 0 (none), slot 1's sound id, then its SOUNDINFO flags byte.
    let plain = button_with_over_sound(anicraft_doc::SoundEffect::None);
    let faded = button_with_over_sound(anicraft_doc::SoundEffect::FadeIn);
    assert_eq!(plain[6] & 0b0000_1000, 0, "no effect, no envelope");
    assert_ne!(faded[6] & 0b0000_1000, 0, "a fade writes an envelope");
    assert!(faded.len() > plain.len());
}

/// AS2 statements whose bytecode runs past what a UI16 offset reaches.
fn long_handler_body() -> String {
    "n = 12345;".repeat(9_000)
}

#[test]
fn button_handlers_too_long_for_swf_are_reported_not_mis_sized() {
    let mut doc = make_doc();
    let mut up = Layer::new(LayerId(doc.alloc_id()), "Up");
    up.keyframes[0] = keyframe(0, 1, vec![rect_el(&mut doc, 30.0, 30.0)]);
    let btn = add_symbol(&mut doc, SymbolKind::Button, vec![up]);
    let id = ElementId(doc.alloc_id());
    let body = long_handler_body();
    doc.set_instance_script(id, format!("on (press) {{ {body} }}\non (release) {{ {body} }}\non (rollOver) {{ n = 1; }}"));
    Arc::make_mut(&mut Arc::make_mut(&mut doc.timeline_mut(0).layers[0]).keyframes[0]).elements.push(instance(id, btn, LoopMode::Loop, 0, BlendMode::Normal, Vec::new()));
    let out = export(&doc, &ExportOptions { compress: false, ..ExportOptions::default() }).expect("export");
    assert!(out.report.notes.iter().any(|n| n.contains("too long")), "{:?}", out.report.notes);

    // Walk the BUTTONCONDACTION chain: every CondActionSize lands on the next record inside
    // the tag, and the record marked last (size 0) is reached.
    let swf = parse(&out.swf).expect("parse");
    let tag = swf.tags.iter().find(|(c, _)| *c == 34).map(|(_, b)| b.as_slice()).expect("DefineButton2");
    let action_offset = usize::from(u16::from_le_bytes([tag[3], tag[4]]));
    assert!(action_offset > 0, "the handlers that fit are kept");
    let mut at = 3 + action_offset;
    let mut records = 0;
    loop {
        let size = usize::from(u16::from_le_bytes([tag[at], tag[at + 1]]));
        records += 1;
        if size == 0 {
            break;
        }
        at += size;
        assert!(at + 4 <= tag.len(), "CondActionSize points past the tag");
    }
    assert_eq!(records, 2, "the short handler and one long handler (last) remain");
}
