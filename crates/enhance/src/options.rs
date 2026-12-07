//! What Enhance does to a photo (Lightroom Classic's Enhance dialog: Denoise with an amount, Raw Details, Super
//! Resolution), with Lightroom's file-name suffixes and a stable cache key.

use serde::{Deserialize, Serialize};

/// What to do (Lightroom's Enhance dialog).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Options {
    /// AI Denoise with this amount, 1..100 (0: off).
    pub denoise: f32,
    /// Raw Details: the finer demosaic (implied by Denoise, which demosaics itself).
    pub raw_details: bool,
    /// Super Resolution: twice the width and height.
    pub super_resolution: bool,
    /// Colour noise removal from the original raw data, 1..100 (0: off), independent of the Denoise amount: a
    /// chroma-only filter on the demosaiced camera RGB, before Super Resolution.
    pub color_noise: f32,
}

impl Options {
    pub fn any(&self) -> bool {
        self.denoise > 0.0 || self.color_noise > 0.0 || self.raw_details || self.super_resolution
    }

    /// Lightroom's file name suffix: `Enhanced-NR`, `-RD`, `-SR`, `-NR-SR` …
    pub fn suffix(&self) -> String {
        let mut s = String::from("Enhanced");
        if self.denoise > 0.0 || self.color_noise > 0.0 {
            s.push_str("-NR");
        } else if self.raw_details {
            s.push_str("-RD");
        }
        if self.super_resolution {
            s.push_str("-SR");
        }
        s
    }

    /// A stable text naming these options (cache keys).
    pub fn key(&self) -> String {
        let mut k = format!("nr{:.0}-rd{}-sr{}", self.denoise.clamp(0.0, 100.0), u8::from(self.raw_details), u8::from(self.super_resolution));
        // (only when used: the keys of results made before colour noise removal existed stay the same)
        if self.color_noise > 0.0 {
            k.push_str(&format!("-cn{:.0}", self.color_noise.clamp(0.0, 100.0)));
        }
        k
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suffixes_and_keys_follow_lightroom() {
        let o = |denoise, raw_details, super_resolution| Options { denoise, raw_details, super_resolution, ..Default::default() };
        assert_eq!(o(50.0, false, false).suffix(), "Enhanced-NR");
        assert_eq!(o(0.0, true, false).suffix(), "Enhanced-RD");
        assert_eq!(o(0.0, false, true).suffix(), "Enhanced-SR");
        assert_eq!(o(50.0, true, true).suffix(), "Enhanced-NR-SR");
        assert_ne!(o(50.0, false, false).key(), o(60.0, false, false).key());
        assert!(!o(0.0, false, false).any());
        // colour noise alone is an Enhance too, with a key of its own and the NR suffix
        let c = Options { color_noise: 40.0, ..Default::default() };
        assert!(c.any());
        assert_eq!(c.suffix(), "Enhanced-NR");
        assert_ne!(c.key(), o(0.0, false, false).key());
        assert_ne!(c.key(), Options { color_noise: 41.0, ..Default::default() }.key());
        assert_eq!(o(50.0, false, false).key(), "nr50-rd0-sr0", "keys of older results are unchanged");
    }
}
