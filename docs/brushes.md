# Brush size: what changes the next spot, what changes a placed one

Bryan, 2026-11-30: "when i change the brush size of things it also changes the previous applied one as well".
Rule since then, for every brush in LightCraft: **changing the brush size only changes the next spot or stroke.**
A spot you already placed changes size only when you edit that spot directly.

## What LightCraft does

| Brush | Size slider | `[` / `]` | Mouse wheel | Resize a placed one |
|---|---|---|---|---|
| Remove / Heal / Clone / Fill / generative remove | brush only | brush only | brush only | drag the selected spot's edge (cursor turns into ↔) |
| Masking brush (size, feather, flow, density) | brush only | brush only | brush only | not possible (as Lightroom: strokes are fixed once painted; erase and repaint) |
| Lens Blur refine brush | brush only | brush only | brush only | not possible |
| Red Eye | no brush size (placed by drag) | — | — | — |

Feather and Opacity in the Remove panel (and ⇧`[` / ⇧`]` feather) still edit the selected spot as well as the brush:
they are not size, and Bryan's ask was about size. A new spot stays selected after you place it, as in Lightroom.

## What Lightroom Classic does (sources)

- Lightroom Classic's help names `[` / `]` and the scroll wheel as changing the **tool radius** (the brush cursor):
  [Adobe — Use the Healing tool](https://helpx.adobe.com/lightroom-classic/help/healing-tool.html). It does not say
  whether they also resize a selected spot. **Not verified** either way.
- Julieanne Kost lists `[` / `]` as "increases/decreases the size of the brush" and ⌘-click on a mode icon to deselect
  the active spot (so a placed spot stays active): [jkost.com, Nov 2022](https://jkost.com/blog/2022/11/tips-and-tricks-for-removing-dust-imperfections-and-distracting-elements-in-lightroom-classic.html).
- Older material (Lightroom 4, Peachpit, seen only as a search excerpt — the page loops on redirects) says you can select
  a spot and move the Size slider to resize it, **or click the edge of the circle and drag**:
  [peachpit.com article 1930487](https://peachpit.com/articles/article.aspx?p=1930487). Kost's 2022 shortcut PDF also
  says the Size slider enlarges a brush spot after it is drawn. So in Lightroom Classic the **Size slider probably does
  resize the selected spot**. LightCraft deliberately does not: Bryan asked that a size change never touch the spot
  he just placed, and the edge drag is kept as the explicit way to resize one.
- Masking brush: in Lightroom Classic the Brush settings (Size, Feather, Flow, Density) apply to the next stroke; painted
  strokes keep theirs. This matches every tutorial and how LightCraft stores strokes, but no page read tonight states it
  in words — **not verified against a source**.

Not checked against the real Lightroom Classic app (its subscription is ending; no oracle run tonight).

## Tests

`crates/ui-egui/src/tests_brush_next_only.rs`: slider, `[` / `]` and wheel leave a placed spot alone and the next spot
takes the new size; an edge drag resizes only that spot; Masking brush settings never change a painted stroke.
Also `tests_remove_brush.rs` and `tests_brush_wheel.rs`.
