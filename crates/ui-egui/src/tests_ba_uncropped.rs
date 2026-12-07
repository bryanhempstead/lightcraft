//! Before/After's corner thumbnail of the uncropped original (`view.beforeAfterUncropped`): the pair is cropped
//! by default, a click on the thumbnail switches to whole uncropped frames (the thumbnail then holds the cropped
//! one), the pointer on it enlarges it a little.

use std::time::Duration;

use egui::Rect;
use serde_json::{Value, json};

use crate::headless::Headless;
use crate::render::Slot;
use crate::state::BeforeAfter;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(60);

fn demo() -> Headless {
    let services = Services { png: None, ..Default::default() };
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services);
    Headless::new(app, [1200.0, 760.0], 1.0)
}

fn exec(h: &mut Headless, command: &str, params: Value) -> Value {
    let r = h.request("engine.execute", json!({"command": command, "params": params}), T);
    assert_eq!(r["ok"], true, "{command}: {r}");
    r["result"].clone()
}

/// Develop's loupe on a photo cropped to a tilted, narrower frame, in Before/After side by side.
fn open(mode: BeforeAfter) -> Headless {
    let mut h = demo();
    h.request("ui.set", json!({"module": "develop", "view": "detail", "right": "none", "leftPanel": false, "filmstrip": false}), T);
    exec(&mut h, "crop.set", json!({"rect": [0.2, 0.1, 0.8, 0.9], "angle": 4.0}));
    exec(&mut h, "develop.set", json!({"control": "light.exposure", "value": 1.0}));
    h.app.ui.before_after = mode;
    assert!(h.settle(T));
    h
}

fn aspect(r: Rect) -> f32 {
    r.width() / r.height()
}

fn main_aspect(h: &Headless) -> f32 {
    aspect(h.app.image_rect.expect("the loupe's photo rect"))
}

fn thumb_aspect(h: &Headless) -> f32 {
    let t = h.app.renderer.textures.get(&Slot::BeforeThumb).expect("the thumbnail's render");
    t.size[0] as f32 / t.size[1] as f32
}

fn thumb_rect(h: &Headless) -> Rect {
    h.app.widgets.iter().rev().find(|(w, _)| w == "baThumb").map(|(_, r)| *r).expect("the corner thumbnail is on screen")
}

/// (cropped, uncropped) frame aspects of the active photo.
fn frames(h: &Headless) -> (f32, f32) {
    let id = h.app.session.active().expect("active photo");
    let p = h.app.session.catalog.photo(id).expect("photo").clone();
    let a = |crop| lightcraft_pipeline::geometry::Frame::new(p.width as usize, p.height as usize, &p.develop, crop).aspect() as f32;
    (a(true), a(false))
}

fn near(a: f32, b: f32) -> bool {
    (a / b - 1.0).abs() < 0.04
}

#[test]
fn before_after_shows_the_cropped_pair_first_and_the_corner_thumbnail_switches_it() {
    for mode in [BeforeAfter::SideBySide, BeforeAfter::Split] {
        let mut h = open(mode);
        let (cropped, whole) = frames(&h);
        assert!(!near(cropped, whole), "the test crop changes the shape: {cropped} vs {whole}");
        // default: the cropped pair, the whole uncropped original in the corner
        assert!(!h.app.ui.before_after_uncropped);
        assert!(near(main_aspect(&h), cropped), "{mode:?}: cropped by default: {} vs {cropped}", main_aspect(&h));
        assert!(h.step_until(T, |h| h.app.renderer.textures.contains_key(&Slot::BeforeThumb)));
        assert!(near(thumb_aspect(&h), whole), "{mode:?}: the thumbnail is the uncropped original: {} vs {whole}", thumb_aspect(&h));
        // a click on it: the whole frames, the cropped before in the corner
        assert_eq!(h.request("ui.clickWidget", json!({"id": "baThumb"}), T)["ok"], true);
        assert!(h.app.ui.before_after_uncropped, "{mode:?}: the click toggles");
        assert!(h.settle(T));
        assert!(near(main_aspect(&h), whole), "{mode:?}: uncropped main: {} vs {whole}", main_aspect(&h));
        assert!(h.step_until(T, |h| near(thumb_aspect(h), cropped)), "{mode:?}: the thumbnail now holds the cropped one: {}", thumb_aspect(&h));
        // and back
        h.request("ui.clickWidget", json!({"id": "baThumb"}), T);
        assert!(h.settle(T));
        assert!(!h.app.ui.before_after_uncropped);
        assert!(near(main_aspect(&h), cropped), "{mode:?}: cropped again");
    }
}

#[test]
fn the_command_toggles_and_each_opening_of_before_after_starts_cropped() {
    let mut h = open(BeforeAfter::SideBySide);
    assert_eq!(exec(&mut h, "view.beforeAfterUncropped", json!({}))["uncropped"], true);
    assert_eq!(exec(&mut h, "view.beforeAfterUncropped", json!({"show": true}))["uncropped"], true, "show: true is not a toggle");
    assert_eq!(exec(&mut h, "view.beforeAfterUncropped", json!({}))["uncropped"], false);
    exec(&mut h, "view.beforeAfterUncropped", json!({"show": true}));
    // a layout change inside Before/After keeps the choice; closing and opening it starts cropped
    exec(&mut h, "view.beforeAfterTopBottom", json!({}));
    assert!(h.app.ui.before_after_uncropped);
    exec(&mut h, "view.beforeAfterTopBottom", json!({})); // off
    assert_eq!(h.app.ui.before_after, BeforeAfter::Off);
    exec(&mut h, "view.beforeAfterSplit", json!({}));
    assert!(!h.app.ui.before_after_uncropped, "opened again: cropped");
    // not in the single loupe
    h.app.ui.before_after = BeforeAfter::Off;
    let r = h.request("engine.execute", json!({"command": "view.beforeAfterUncropped", "params": {}}), T);
    assert_eq!(r["ok"], false, "{r}");
    // the Crop tool shows the whole frame itself: no thumbnail there
    h.app.ui.before_after = BeforeAfter::SideBySide;
    h.request("ui.set", json!({"right": "crop"}), T);
    assert!(h.settle(T));
    assert!(!h.app.widgets.iter().any(|(w, _)| w == "baThumb"));
}

#[test]
fn the_pointer_on_the_corner_thumbnail_enlarges_it_and_leaving_shrinks_it_back() {
    let mut h = open(BeforeAfter::SideBySide);
    assert!(h.step_until(T, |h| h.app.renderer.textures.contains_key(&Slot::BeforeThumb)));
    let canvas = h.app.canvas_rect.expect("canvas");
    let rest = thumb_rect(&h);
    assert!(canvas.contains_rect(rest.expand(8.0)), "clear of the view's edges: {rest:?} in {canvas:?}");
    assert!(rest.width().max(rest.height()) <= canvas.size().min_elem() * 0.25, "modest: {rest:?}");
    h.request("ui.hoverWidget", json!({"id": "baThumb"}), T);
    assert!(h.step_until(T, |h| thumb_rect(h).width() >= rest.width() * 1.28), "enlarged: {:?} from {rest:?}", thumb_rect(&h));
    let big = thumb_rect(&h);
    assert!(near(big.width() / rest.width(), crate::panels::ba_thumb::HOVER_SCALE) && (big.right_bottom() - rest.right_bottom()).length() < 0.6);
    assert!(canvas.contains_rect(big.expand(8.0)));
    assert_eq!(h.cursor(), egui::CursorIcon::PointingHand);
    // away: back to its size
    h.request("ui.move", json!({"x": canvas.center().x, "y": canvas.top() + 60.0}), T);
    assert!(h.step_until(T, |h| thumb_rect(h).width() <= rest.width() * 1.01), "back: {:?}", thumb_rect(&h));
}
