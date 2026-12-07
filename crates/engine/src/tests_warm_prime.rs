//! A view's warm-up render ([`crate::RenderJob::tone_primed`]) leaves in the stage cache what the first Highlights /
//! Shadows / Dehaze / Clarity draft of the next turn reads, so that draft does not measure the whole photo (0.4–0.8 s
//! on a loupe-size photo) before it draws.

use std::sync::Arc;

use lightcraft_pipeline::{StageCache, counts};
use serde_json::json;

use crate::Session;

#[test]
fn the_warm_up_render_measures_the_photo_so_the_first_highlights_draft_does_not() {
    let mut s = Session::with_demo();
    let id = s.catalog.photos().next().unwrap().id;
    s.execute("library.select", &json!({"ids": [id.0]})).unwrap();
    let stages = Arc::new(StageCache::default());
    // a draft larger than the 1024 px analysis frame, so that it reads the whole photo's statistics
    let (w, h) = (1400, 933);
    let warm = s.view_draft_job(id, w, h, true, w).unwrap().with_stages(stages.clone());
    let key = warm.key;
    let shown = warm.settings.clone();
    let primed = warm.tone_primed();
    assert_eq!(primed.key, key, "the warm-up keeps its key (one warm-up per picture)");
    assert_ne!(primed.settings.light.highlights, 0.0, "primed: Highlights nudged off zero");
    assert_eq!(primed.settings.light.exposure, shown.light.exposure, "the rest of the edit is the photo's own");
    assert_eq!(shown.light.highlights, 0.0, "the photo itself is untouched");

    let before = counts::analysis();
    assert!(primed.run().rendered.is_ok());
    assert_eq!(counts::analysis() - before, 1, "the warm-up render measured the photo");

    // the first Highlights draft of a turn
    s.execute("develop.set", &json!({"values": {"light.highlights": -30}})).unwrap();
    let draft = s.view_draft_job(id, w, h, true, w).unwrap().with_stages(stages.clone());
    assert_eq!(draft.settings.light.highlights, -30.0);
    let before = counts::analysis();
    assert!(draft.run().rendered.is_ok());
    assert_eq!(counts::analysis() - before, 0, "and the draft did not measure it again");
    // nor does the next slider
    s.execute("develop.set", &json!({"values": {"effects.dehaze": -20}})).unwrap();
    let draft = s.view_draft_job(id, w, h, true, w).unwrap().with_stages(stages);
    let before = counts::analysis();
    assert!(draft.run().rendered.is_ok());
    assert_eq!(counts::analysis() - before, 0, "Dehaze neither");
}
