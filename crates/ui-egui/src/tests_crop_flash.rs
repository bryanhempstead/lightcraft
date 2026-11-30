//! Closing the Crop tool after a crop change shows no wrong frame: until the cropped render
//! arrives, the whole photo the tool showed is drawn cut to the new crop, not squeezed into the
//! crop's frame (Bryan: "cropping … the image flashes (a brief wrong frame)").

use std::time::Duration;

use serde_json::json;

use crate::headless::Headless;
use crate::render::Slot;
use crate::state::RightPanel;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(30);

#[test]
fn closing_the_crop_tool_draws_the_whole_photo_cut_to_the_new_crop() {
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), Services { png: None, ..Default::default() });
    let mut h = Headless::new(app, [1400.0, 900.0], 1.0);
    h.request("ui.set", json!({"view": "detail", "module": "develop", "right": "crop"}), T);
    assert!(h.settle(T), "{}", h.app.renderer.diagnose());
    assert_eq!(h.app.ui.right, RightPanel::Crop);
    let whole = h.app.renderer.textures.get(&Slot::Main).map(|t| t.key).expect("the tool's whole-photo render");
    assert!(h.app.crop_tool_keys.contains(&whole), "the loupe noted the tool's render");
    let r = h.request("engine.execute", json!({"command": "crop.set", "params": {"rect": [0.2, 0.3, 0.7, 0.8]}}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
    // close the tool: this frame still has the whole-photo texture (the cropped render is only asked for now)
    h.app.ui.right = RightPanel::Edit;
    h.step();
    assert_eq!(h.app.renderer.textures.get(&Slot::Main).map(|t| t.key), Some(whole), "the old texture is still the one on screen");
    let (_, uv, _) = h.app.reframe_drawn.get().expect("the whole photo was drawn cut to the crop, not as it is");
    let (min_u, max_u) = (uv.iter().map(|p| p.x).fold(f32::MAX, f32::min), uv.iter().map(|p| p.x).fold(f32::MIN, f32::max));
    assert!((min_u - 0.2).abs() < 0.02 && (max_u - 0.7).abs() < 0.02, "cut to the crop's columns: {min_u}..{max_u}");
    assert!(h.settle(T));
    assert!(h.app.reframe_drawn.get().is_none(), "the cropped render replaced it");
}
