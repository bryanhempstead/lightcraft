//! LC-GALLERIES: name tokens. A gallery's name (and, by reuse, an export's folder or file name)
//! may carry `{album}`, `{client}`, `{date}`, `{count}` and `{camera}`; they are filled in when
//! the gallery is made. The expander is a plain function over a [`NameContext`], so the UI can
//! show the result while it is typed and other features can reuse it.
//!
//! - `{album}`: the collection the view or the picked photos are in, else the shoot (folder) name.
//! - `{client}`: the client's name as typed.
//! - `{date}`: today, `14.Jan.2026` (the same form as `{date}` in file renaming).
//! - `{count}`: how many photos.
//! - `{camera}`: the camera most of the photos were taken with.
//!
//! An unknown `{word}` stays as typed; a token with nothing to fill leaves no stray separator
//! (`{album} - {client}` with no client is just the album).

use lightcraft_catalog::PhotoId;

use crate::Session;

/// What the tokens fill to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NameContext {
    pub album: String,
    pub client: String,
    /// Already formatted (`14.Jan.2026`).
    pub date: String,
    pub count: usize,
    pub camera: String,
}

/// Each token with what it means, for hints in the UI.
pub const TOKENS: &[(&str, &str)] = &[
    ("{album}", "the collection or shoot name"),
    ("{client}", "the client's name"),
    ("{date}", "today, like 14.Jan.2026"),
    ("{count}", "the number of photos"),
    ("{camera}", "the camera most photos came from"),
];

/// `"2026-01-14T09:30:00"` → `14.Jan.2026`.
pub fn date_label(iso: &str) -> String {
    crate::rename::format_date(iso, crate::rename::DATE_DEFAULT)
}

/// Fill the tokens of `template`. Names without a `{` come back trimmed, otherwise untouched.
pub fn expand(template: &str, ctx: &NameContext) -> String {
    if !template.contains('{') {
        return template.trim().to_string();
    }
    let mut out = String::new();
    let mut rest = template;
    let mut emptied = false;
    while let Some(open) = rest.find('{') {
        out.push_str(rest.get(..open).unwrap_or(""));
        let tail = rest.get(open..).unwrap_or("");
        let Some(close) = tail.find('}') else {
            out.push_str(tail);
            rest = "";
            break;
        };
        let word = tail.get(1..close).unwrap_or("");
        let value = match word.trim().to_ascii_lowercase().as_str() {
            "album" => Some(ctx.album.clone()),
            "client" => Some(ctx.client.trim().to_string()),
            "date" => Some(ctx.date.clone()),
            "count" => Some(ctx.count.to_string()),
            "camera" => Some(ctx.camera.clone()),
            _ => None,
        };
        match value {
            Some(v) => {
                emptied |= v.is_empty();
                out.push_str(&v);
            }
            None => out.push_str(tail.get(..=close).unwrap_or("")),
        }
        rest = tail.get(close + 1..).unwrap_or("");
    }
    out.push_str(rest);
    if emptied {
        // "Ann & Bo -  " → "Ann & Bo": drop separators left dangling by an empty token
        let collapsed = out.split_whitespace().collect::<Vec<_>>().join(" ");
        collapsed.trim_matches(|c: char| matches!(c, '-' | '_' | '–' | '·' | ',' | '|' | ' ')).to_string()
    } else {
        out.trim().to_string()
    }
}

/// The context for a gallery of `ids` (the photos it will hold) made for `client`.
pub fn context_for(s: &Session, ids: &[PhotoId], client: &str) -> NameContext {
    NameContext {
        album: album_name(s, ids),
        client: client.trim().to_string(),
        date: date_label(&(s.clock)()),
        count: ids.len(),
        camera: common_camera(s, ids),
    }
}

/// The collection the grid shows, else the one collection all `ids` are in, else the shoot name.
pub fn album_name(s: &Session, ids: &[PhotoId]) -> String {
    if let crate::LibrarySource::Album(a) = s.source
        && let Some(al) = s.catalog.album(a)
        && !al.name.is_empty()
    {
        return al.name.clone();
    }
    // checked on a bounded sample: a few hundred photos tell whether they share a collection
    let sample: Vec<&PhotoId> = ids.iter().take(300).collect();
    if let Some(first) = sample.first() {
        let mut shared: Vec<_> = s.catalog.albums_of(**first).into_iter().filter(|a| s.catalog.album(*a).is_some_and(|al| !al.quick)).collect();
        shared.retain(|a| sample.iter().all(|id| s.catalog.photo(**id).is_some_and(|p| s.catalog.album_contains(*a, p))));
        let mut names: Vec<String> = shared.iter().filter_map(|a| s.catalog.album(*a)).map(|al| al.name.clone()).filter(|n| !n.is_empty()).collect();
        names.sort();
        if let Some(n) = names.into_iter().next() {
            return n;
        }
    }
    crate::galleries::shoot_name(s, ids)
}

/// The camera most of `ids` (first 300) were taken with ("" when none says).
fn common_camera(s: &Session, ids: &[PhotoId]) -> String {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for id in ids.iter().take(300) {
        let Some(p) = s.catalog.photo(*id) else { continue };
        let c = p.meta.camera.trim();
        if c.is_empty() {
            continue;
        }
        match counts.iter_mut().find(|(n, _)| n == c) {
            Some((_, k)) => *k += 1,
            None => counts.push((c.to_string(), 1)),
        }
    }
    counts.into_iter().max_by_key(|(_, k)| *k).map(|(n, _)| n).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ctx() -> NameContext {
        NameContext { album: "Ann & Bo".into(), client: " Ann ".into(), date: "14.Jan.2026".into(), count: 42, camera: "Fujifilm X-T2".into() }
    }

    #[test]
    fn every_token_fills() {
        assert_eq!(expand("{album} · {client} · {date}", &ctx()), "Ann & Bo · Ann · 14.Jan.2026");
        assert_eq!(expand("{count} photos on {camera}", &ctx()), "42 photos on Fujifilm X-T2");
        assert_eq!(expand("{ALBUM}{ client }", &ctx()), "Ann & BoAnn", "case and inner spaces don't matter");
    }

    #[test]
    fn plain_names_and_unknown_tokens_stay() {
        assert_eq!(expand("  Wedding  ", &ctx()), "Wedding");
        assert_eq!(expand("{album} {nope}", &ctx()), "Ann & Bo {nope}");
        assert_eq!(expand("{album", &ctx()), "{album", "an unclosed brace is just text");
        assert_eq!(expand("}{", &ctx()), "}{");
        assert_eq!(expand("é{count}ü{", &ctx()), "é42ü{", "multi-byte text is never cut");
    }

    #[test]
    fn an_empty_token_leaves_no_dangling_separator() {
        let c = NameContext { client: String::new(), ..ctx() };
        assert_eq!(expand("{album} - {client}", &c), "Ann & Bo");
        assert_eq!(expand("{client} - {album}", &c), "Ann & Bo");
        assert_eq!(expand("{client}", &c), "");
        let none = NameContext::default();
        assert_eq!(expand("{album} {camera}", &none), "");
    }

    #[test]
    fn date_is_day_month_year() {
        assert_eq!(date_label("2026-01-14T09:30:00"), "14.Jan.2026");
        assert_eq!(date_label("2026-09-30T12:00:00"), "30.Sep.2026");
    }

    #[test]
    fn context_from_a_session() {
        let mut s = Session::with_demo();
        let ids: Vec<PhotoId> = s.catalog.photos().map(|p| p.id).take(4).collect();
        assert_eq!(ids.len(), 4);
        let album = s.execute("album.create", &json!({"name": "Ann & Bo"})).unwrap()["id"].as_u64().unwrap();
        s.execute("album.addPhotos", &json!({"id": album, "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
        // not looking at the collection: the selection's own collection
        let c = context_for(&s, &ids, " Ann ");
        assert_eq!(c.album, "Ann & Bo");
        assert_eq!(c.client, "Ann");
        assert_eq!(c.count, 4);
        assert_eq!(c.date, "30.Sep.2026");
        assert_eq!(c.camera, common_camera(&s, &ids));
        // looking at it: the same
        s.execute("library.source", &json!({"kind": "album", "id": album})).unwrap();
        assert_eq!(context_for(&s, &ids[..1], "").album, "Ann & Bo");
        // a photo outside it, in no collection: the shoot (or the Gallery fallback), never empty
        let other: Vec<PhotoId> = s.catalog.photos().map(|p| p.id).filter(|i| !ids.contains(i)).take(1).collect();
        s.execute("library.source", &json!({"kind": "all"})).unwrap();
        assert!(!context_for(&s, &other, "").album.is_empty());
    }
}
