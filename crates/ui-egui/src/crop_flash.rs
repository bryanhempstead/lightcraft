//! No wrong frame when the Crop tool closes after a crop change. The tool shows the whole photo
//! (crop left out), so the Main texture on screen when it closes is that whole photo until the
//! cropped render arrives: drawn as it was, it squeezed another picture (another tone) into the new
//! crop's frame. It is drawn cut to the crop instead, as a crop dial's draft is.

use crate::LightcraftApp;

impl LightcraftApp {
    /// Is a Main texture with `key` drawn cut to the photo's crop: a crop dial's uncropped draft, or
    /// (the Crop tool closed) the whole photo the tool showed?
    pub fn cut_shows(&self, key: u64, crop_tool_open: bool) -> bool {
        self.reframe_shows(key) || (!crop_tool_open && self.crop_tool_keys.contains(&key))
    }

    /// The loupe asks for the Main render `key`; while the Crop tool is open that is a whole-photo one.
    pub fn note_crop_tool_key(&mut self, key: u64, crop_tool_open: bool) {
        if crop_tool_open && !self.crop_tool_keys.contains(&key) {
            if self.crop_tool_keys.len() >= 6 {
                self.crop_tool_keys.remove(0);
            }
            self.crop_tool_keys.push(key);
        }
    }
}
