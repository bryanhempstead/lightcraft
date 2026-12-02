//! `docs/shortcuts.md` is written from the app's own menu and keymap data and must be current.
//! `cargo xtask shortcuts` (= `LIGHTCRAFT_WRITE_SHORTCUTS=1 cargo test -p lightcraft-ui-egui --lib shortcuts_page_is_current`)
//! rewrites it.

use crate::shortcuts_page::{PAGE, markdown};

#[test]
fn shortcuts_page_is_current() {
    let now = markdown();
    if std::env::var_os("LIGHTCRAFT_WRITE_SHORTCUTS").is_some() {
        std::fs::write(PAGE, &now).unwrap();
        return;
    }
    let on_disk = std::fs::read_to_string(PAGE).unwrap_or_default();
    if on_disk != now {
        // name the first line that differs, so the failure says what changed
        let (a, b) = (on_disk.lines().collect::<Vec<_>>(), now.lines().collect::<Vec<_>>());
        let at = (0..a.len().max(b.len())).find(|i| a.get(*i) != b.get(*i)).unwrap_or(0);
        panic!(
            "docs/shortcuts.md is stale (a menu or a shortcut changed): run `cargo xtask shortcuts` and commit it.\n\
             first difference, line {}:\n  page: {:?}\n  now:  {:?}",
            at + 1,
            a.get(at),
            b.get(at)
        );
    }
}

#[test]
fn the_page_lists_menus_keys_and_profiles() {
    let page = markdown();
    for needle in
        ["### File", "### Edit", "### Window", "`⌘⌥⇧G`", "`⌘⌥⇧H`", "tool.targetedAdjustment", "## Keys without a menu item", "### classic", "`⌘,`"]
    {
        assert!(page.contains(needle), "page lacks {needle}");
    }
    // generated the same twice (no clock, no ordering by address, nothing of the user's)
    assert_eq!(page, markdown());
    assert!(!page.contains("/Users/"), "no local paths");
}
