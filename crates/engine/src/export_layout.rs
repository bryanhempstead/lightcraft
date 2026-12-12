//! subfld. (Bryan, 2026-12-12): an export whose folders are the real subfolders of the master folder the photos
//! are in — laid out, named and combined the way he wants: "give me where all the folders are laid out and named …
//! let me grab those and move them around into different areas, relabel them, or combine folders".
//!
//! The folders come from the photos being exported: each photo's folder, below the master folder ([`SubLayout::root`],
//! else the folder all the photos share). Every folder on the way down is a row. His changes are kept beside the
//! folders, by key (the folder's path below the master: `raw/M262`), so they survive a new look at the photos:
//!
//! * `names` — a row renamed (what the export writes),
//! * `into` — a row combined into another: its photos go there, and the folders inside it follow,
//! * `parents` — a row moved under another row, or out to the top (`""`),
//! * `order` — the rows' order among their neighbours.
//!
//! One function ([`plan`]) works the rows out, for the page's tree and for the export alike.

use std::collections::{BTreeMap, HashMap, HashSet};

use lightcraft_catalog::{Catalog, PhotoId};
use serde::{Deserialize, Serialize};

use crate::export::MomentsExport;

/// The deepest a folder is nested (a deeper one goes to the top).
const MAX_DEPTH: usize = 64;
/// The most rows a layout has (photos of more folders go in the main folder).
const MAX_ROWS: usize = 5000;
/// The most changes a layout remembers of each kind.
const MAX_KEPT: usize = 5000;

/// How the subfolders are laid out ([`crate::export::MomentFolders::Subfolders`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SubLayout {
    /// The master folder (a path); empty: the folder all the photos share.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub root: String,
    /// Row key → the name the export writes.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub names: BTreeMap<String, String>,
    /// Row key → the row it was moved under (`""`: the top).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub parents: BTreeMap<String, String>,
    /// Row key → the row it was combined into.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub into: BTreeMap<String, String>,
    /// Row keys in his order (rows beside each other follow it; the rest come after, by name).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<String>,
}

/// A row of the layout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubFolder {
    /// What changes are kept under: the folder's path below the master (`raw/M262`).
    pub key: String,
    /// The row it sits under (`None`: directly in the main folder).
    pub parent: Option<String>,
    pub depth: usize,
    /// The name the export writes.
    pub name: String,
    /// Where the export writes it, below the main folder (`raw/M262`, every name on the way down).
    pub path: String,
    /// Photos in this folder (and the folders combined into it).
    pub own: usize,
    /// Photos in it and the folders under it.
    pub total: usize,
    /// How many folders were combined into it.
    pub combined: usize,
}

/// The rows of a layout for some photos, and where each photo goes.
#[derive(Clone, Debug, Default)]
pub struct SubPlan {
    /// The master folder (a folder key), empty when the photos share none.
    pub root: String,
    /// Depth first, in the order the export lists them.
    pub rows: Vec<SubFolder>,
    /// Photo → the folder it is written to, below the main folder (photos right in the master, or outside it, are
    /// not listed: they stay in the main folder).
    pub dir: HashMap<PhotoId, String>,
}

impl SubLayout {
    /// Nothing changed.
    pub fn is_default(&self) -> bool {
        *self == SubLayout::default()
    }

    /// Rename a row (empty: back to the folder's own name).
    pub fn rename(&mut self, key: &str, name: &str) {
        let clean = MomentsExport::clean_name(name);
        if clean.is_empty() {
            self.names.remove(key);
        } else if self.names.len() < MAX_KEPT || self.names.contains_key(key) {
            self.names.insert(key.to_string(), clean);
        }
    }

    /// Take away every change (the master folder stays).
    pub fn reset(&mut self) {
        *self = SubLayout { root: std::mem::take(&mut self.root), ..Default::default() };
    }

    /// The same photos, a new master folder: changes made under another one mean nothing here.
    pub fn set_root(&mut self, root: &str) {
        if self.root != root {
            *self = SubLayout { root: root.to_string(), ..Default::default() };
        }
    }

    /// Combine rows `keys` into row `target`: their photos go into it, the folders inside them move under it. Returns
    /// how many were combined (a row can't go into itself or into a folder inside it).
    pub fn combine(&mut self, rows: &[SubFolder], keys: &[String], target: &str) -> usize {
        if !rows.iter().any(|r| r.key == target) {
            return 0;
        }
        let mut n = 0;
        for k in keys {
            if k == target || !rows.iter().any(|r| r.key == *k) || inside(rows, target, k) {
                continue;
            }
            if self.into.len() < MAX_KEPT {
                self.into.insert(k.clone(), target.to_string());
                self.parents.remove(k);
                n += 1;
            }
        }
        n
    }

    /// Undo the combining of everything that went into `keys` (rows that are in the layout again). Returns how many.
    pub fn split(&mut self, keys: &[String]) -> usize {
        let before = self.into.len();
        self.into.retain(|_, t| !keys.contains(t));
        before - self.into.len()
    }

    /// Move rows `keys` under row `parent` (`None`: the top), before row `before` among its children (`None`: after
    /// them all). A row can't go under itself or a folder inside it. Returns how many moved.
    pub fn move_to(&mut self, rows: &[SubFolder], keys: &[String], parent: Option<&str>, before: Option<&str>) -> usize {
        if parent.is_some_and(|p| !rows.iter().any(|r| r.key == p)) {
            return 0;
        }
        // the rows to move, in the order they are shown; a folder whose outer folder moves too rides along with it, and
        // nothing goes under itself or a folder inside it
        let picked: HashSet<&str> = keys.iter().map(String::as_str).collect();
        let rides = |r: &SubFolder| {
            let mut cur = r.parent.as_deref();
            for _ in 0..=MAX_DEPTH {
                match cur {
                    Some(k) if picked.contains(k) => return true,
                    Some(k) => cur = rows.iter().find(|x| x.key == k).and_then(|x| x.parent.as_deref()),
                    None => return false,
                }
            }
            false
        };
        let moving: Vec<&SubFolder> =
            rows.iter().filter(|r| picked.contains(r.key.as_str()) && !rides(r) && parent.is_none_or(|p| !inside(rows, p, &r.key))).collect();
        if moving.is_empty() {
            return 0;
        }
        let moved: Vec<String> = moving.iter().map(|r| r.key.clone()).collect();
        // the new row of the children under `parent`
        let mut kids: Vec<String> = rows.iter().filter(|r| r.parent.as_deref() == parent && !moved.contains(&r.key)).map(|r| r.key.clone()).collect();
        let at = before.and_then(|b| kids.iter().position(|k| k == b)).unwrap_or(kids.len());
        for (i, k) in moved.iter().enumerate() {
            kids.insert((at + i).min(kids.len()), k.clone());
        }
        // everything is listed from now on (the other rows keep the order they had)
        let mut order: Vec<String> = rows.iter().map(|r| r.key.clone()).filter(|k| !kids.contains(k)).collect();
        order.extend(kids);
        order.truncate(MAX_ROWS);
        self.order = order;
        for k in &moved {
            self.into.remove(k);
            if self.parents.len() < MAX_KEPT || self.parents.contains_key(k) {
                self.parents.insert(k.clone(), parent.unwrap_or("").to_string());
            }
        }
        moved.len()
    }

    /// The layout as a request writes it (`names`, `parents`, `into`, `order`, `root`), checked.
    pub fn validate(cmd: &str, v: &serde_json::Value) -> crate::Result<()> {
        const KEYS: [&str; 5] = ["root", "names", "parents", "into", "order"];
        let bad = |m: String| crate::cmd::bad(cmd, m);
        let Some(o) = v.as_object() else {
            return Err(bad("`moments.layout` must be an object {root?, names?, parents?, into?, order?}".into()));
        };
        if let Some(k) = o.keys().find(|k| !KEYS.contains(&k.as_str())) {
            return Err(bad(format!("unknown `moments.layout` key `{k}` (use root, names, parents, into, order)")));
        }
        if o.get("root").is_some_and(|x| !x.is_string()) {
            return Err(bad("`moments.layout.root` must be a folder path (text)".into()));
        }
        for k in ["names", "parents", "into"] {
            let ok = o.get(k).is_none_or(|n| n.as_object().is_some_and(|m| m.len() <= MAX_KEPT && m.values().all(|x| x.is_string())));
            if !ok {
                return Err(bad(format!("`moments.layout.{k}` must be an object of row key → text")));
            }
        }
        if o.get("order").is_some_and(|x| !x.as_array().is_some_and(|a| a.len() <= MAX_ROWS && a.iter().all(|k| k.is_string()))) {
            return Err(bad("`moments.layout.order` must be a list of row keys".into()));
        }
        Ok(())
    }
}

/// Whether row `key` is `ancestor` or lies somewhere under it.
fn inside(rows: &[SubFolder], key: &str, ancestor: &str) -> bool {
    let mut cur = Some(key);
    for _ in 0..=MAX_DEPTH {
        match cur {
            Some(k) if k == ancestor => return true,
            Some(k) => cur = rows.iter().find(|r| r.key == k).and_then(|r| r.parent.as_deref()),
            None => return false,
        }
    }
    false
}

/// The folder all of `folders` (folder keys) share: the longest run of path parts they have in common.
fn common_folder(folders: &[&str]) -> String {
    let mut parts: Option<Vec<&str>> = None;
    for f in folders {
        let these: Vec<&str> = f.split('/').collect();
        parts = Some(match parts {
            None => these,
            Some(p) => p.iter().zip(these.iter()).take_while(|(a, b)| a == b).map(|(a, _)| *a).collect(),
        });
    }
    let joined = parts.unwrap_or_default().join("/");
    joined.trim_end_matches('/').to_string()
}

/// A folder key below the master (`/a/b/raw` under `/a/b` → `raw`; the master itself → ``); `None` outside it.
fn below(folder: &str, root: &str) -> Option<String> {
    if root.is_empty() {
        return Some(folder.trim_matches('/').to_string());
    }
    if !lightcraft_catalog::query::folder_within(folder, root) {
        return None;
    }
    Some(folder.trim_end_matches('/').get(root.trim_end_matches('/').len()..).unwrap_or("").trim_matches('/').to_string())
}

/// The rows of the layout for `ids`, and the folder each photo is written to. With `num` (the `num.` chip) each
/// row's name starts with its place among the rows beside it (`01-`, `02-` …): the order he dragged them into.
pub fn plan(cat: &Catalog, ids: &[PhotoId], l: &SubLayout, num: bool) -> SubPlan {
    // each photo's folder
    let located: Vec<(PhotoId, String)> =
        ids.iter().filter_map(|id| cat.photo(*id)).filter_map(|p| lightcraft_catalog::local::folder_of(p).map(|f| (p.id, f))).collect();
    if located.is_empty() {
        return SubPlan::default();
    }
    let root = if l.root.trim().is_empty() {
        common_folder(&located.iter().map(|(_, f)| f.as_str()).collect::<Vec<_>>())
    } else {
        lightcraft_catalog::query::folder_key(&l.root)
    };
    // the folders on the way down, and the photos each holds
    let mut own: BTreeMap<String, usize> = BTreeMap::new();
    let mut photo_row: Vec<(PhotoId, String)> = Vec::new();
    for (id, f) in &located {
        let Some(rel) = below(f, &root).filter(|r| !r.is_empty()) else { continue };
        let mut at = String::new();
        let mut room = true;
        for part in rel.split('/').filter(|s| !s.is_empty()) {
            if !at.is_empty() {
                at.push('/');
            }
            at.push_str(part);
            if !own.contains_key(&at) {
                if own.len() >= MAX_ROWS {
                    room = false;
                    break;
                }
                own.insert(at.clone(), 0);
            }
        }
        if room && let Some(n) = own.get_mut(&at) {
            *n += 1;
            photo_row.push((*id, at));
        }
    }
    // a row combined into another (followed a few steps, a loop stops where it is)
    let resolve = |k: &str| -> String {
        let mut cur = k.to_string();
        for _ in 0..16 {
            match l.into.get(&cur).filter(|t| **t != cur && own.contains_key(*t)) {
                Some(t) => cur = t.clone(),
                None => break,
            }
        }
        cur
    };
    let kept: Vec<String> = own.keys().filter(|k| resolve(k) == **k).cloned().collect();
    let mut direct: HashMap<String, usize> = HashMap::new();
    let mut combined: HashMap<String, usize> = HashMap::new();
    for (k, n) in &own {
        let to = resolve(k);
        if to != *k {
            *combined.entry(to.clone()).or_default() += 1;
        }
        *direct.entry(to).or_default() += n;
    }
    // each kept row's parent: where he put it, else the folder it is in
    let parent_of = |k: &str| -> Option<String> {
        let wanted = match l.parents.get(k) {
            Some(p) => p.clone(),
            None => k.rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default(),
        };
        if wanted.is_empty() || !own.contains_key(&wanted) {
            return None;
        }
        let p = resolve(&wanted);
        (p != k).then_some(p)
    };
    let mut parents: HashMap<String, Option<String>> = kept.iter().map(|k| (k.clone(), parent_of(k))).collect();
    // a loop of moves (a under b under a) is cut: the row goes to the top
    for k in &kept {
        let mut cur = parents.get(k).cloned().flatten();
        let mut steps = 0;
        while let Some(c) = cur {
            if c == *k || steps > MAX_DEPTH {
                parents.insert(k.clone(), None);
                break;
            }
            steps += 1;
            cur = parents.get(&c).cloned().flatten();
        }
    }
    // the order beside each other: his, then by name
    let pos: HashMap<&str, usize> = l.order.iter().enumerate().map(|(i, k)| (k.as_str(), i)).collect();
    let own_name = |k: &str| -> String {
        let named = l.names.get(k).map(|n| MomentsExport::clean_name(n)).filter(|n| !n.is_empty());
        named.unwrap_or_else(|| MomentsExport::clean_name(k.rsplit('/').next().unwrap_or(k)))
    };
    let mut kids: HashMap<Option<String>, Vec<&String>> = HashMap::new();
    for k in &kept {
        kids.entry(parents.get(k).cloned().flatten()).or_default().push(k);
    }
    for v in kids.values_mut() {
        v.sort_by(|a, b| {
            let (pa, pb) = (pos.get(a.as_str()).copied().unwrap_or(usize::MAX), pos.get(b.as_str()).copied().unwrap_or(usize::MAX));
            pa.cmp(&pb).then_with(|| own_name(a).to_lowercase().cmp(&own_name(b).to_lowercase())).then_with(|| a.cmp(b))
        });
    }
    // photos in each row and under it (a folder nothing is written to takes no number)
    let mut under: HashMap<&str, usize> = HashMap::new();
    for k in &kept {
        let n = direct.get(k).copied().unwrap_or(0);
        let mut cur = Some(k);
        for _ in 0..=MAX_DEPTH {
            let Some(c) = cur else { break };
            *under.entry(c.as_str()).or_default() += n;
            cur = parents.get(c).and_then(|p| p.as_ref());
        }
    }
    // depth first, each name made different from its neighbours (`raw`, `raw-2`)
    let mut rows: Vec<SubFolder> = Vec::new();
    let mut done: HashSet<String> = HashSet::new();
    fn walk(
        parent: Option<String>,
        depth: usize,
        base: &str,
        kids: &HashMap<Option<String>, Vec<&String>>,
        own_name: &dyn Fn(&str) -> String,
        num: Option<&HashMap<&str, usize>>,
        rows: &mut Vec<SubFolder>,
        done: &mut HashSet<String>,
    ) {
        if depth >= MAX_DEPTH {
            return;
        }
        let mut used: HashSet<String> = HashSet::new();
        let siblings = kids.get(&parent).map(Vec::as_slice).unwrap_or_default();
        let width = if siblings.len() > 99 { 3 } else { 2 };
        let mut place = 0;
        for k in siblings {
            if !done.insert((*k).clone()) {
                continue;
            }
            // (a folder nothing goes into is no folder: it takes no number)
            let numbered = num.is_some_and(|under| under.get(k.as_str()).copied().unwrap_or(0) > 0);
            if numbered {
                place += 1;
            }
            let wanted = if numbered { format!("{place:0width$}-{}", own_name(k)) } else { own_name(k) };
            let mut name = wanted.clone();
            let mut n = 2;
            while !used.insert(name.to_lowercase()) {
                name = format!("{wanted}-{n}");
                n += 1;
            }
            let path = if base.is_empty() { name.clone() } else { format!("{base}/{name}") };
            rows.push(SubFolder { key: (*k).clone(), parent: parent.clone(), depth, name, path: path.clone(), own: 0, total: 0, combined: 0 });
            walk(Some((*k).clone()), depth + 1, &path, kids, own_name, num, rows, done);
        }
    }
    walk(None, 0, "", &kids, &own_name, num.then_some(&under), &mut rows, &mut done);
    // the counts: a row's own photos, and with the rows under it
    for r in &mut rows {
        r.own = direct.get(&r.key).copied().unwrap_or(0);
        r.combined = combined.get(&r.key).copied().unwrap_or(0);
        r.total = r.own;
    }
    let index: HashMap<String, usize> = rows.iter().enumerate().map(|(i, r)| (r.key.clone(), i)).collect();
    for i in (0..rows.len()).rev() {
        let (parent, total) = match rows.get(i) {
            Some(r) => (r.parent.clone(), r.total),
            None => continue,
        };
        if let Some(p) = parent.and_then(|p| index.get(&p).copied())
            && let Some(pr) = rows.get_mut(p)
        {
            pr.total += total;
        }
    }
    let by_key: HashMap<&str, &str> = rows.iter().map(|r| (r.key.as_str(), r.path.as_str())).collect();
    let dir = photo_row.iter().filter_map(|(id, k)| by_key.get(resolve(k).as_str()).map(|p| (*id, (*p).to_string()))).collect();
    SubPlan { root, rows, dir }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lightcraft_catalog::{Op, Photo, Source};

    const ROOT: &str = "/Volumes/LC-layout-test/Wedding";

    fn catalog(files: &[&str]) -> (Catalog, Vec<PhotoId>) {
        let mut cat = Catalog::default();
        let mut ids = Vec::new();
        for (i, rel) in files.iter().enumerate() {
            let id = cat.alloc_photo_id();
            let p =
                Photo::new(id, Source::File { path: format!("{ROOT}/{rel}") }, "x.jpg", "JPEG", 60, 40, &format!("2026-03-0{}T10:00:00", 1 + i % 9));
            cat.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
            ids.push(id);
        }
        (cat, ids)
    }

    fn names(p: &SubPlan) -> Vec<(String, usize, usize)> {
        p.rows.iter().map(|r| (r.path.clone(), r.depth, r.total)).collect()
    }

    #[test]
    fn rows_are_the_real_subfolders_with_counts() {
        let (cat, ids) = catalog(&["ceremony/a.jpg", "ceremony/b.jpg", "raw/M262/c.dng", "raw/R6/d.cr3", "raw/R6/e.cr3", "e.jpg"]);
        let l = SubLayout { root: ROOT.into(), ..Default::default() };
        let p = plan(&cat, &ids, &l, false);
        assert_eq!(
            names(&p),
            vec![("ceremony".to_string(), 0, 2), ("raw".to_string(), 0, 3), ("raw/M262".to_string(), 1, 1), ("raw/R6".to_string(), 1, 2)]
        );
        // the photo right in the master stays in the main folder
        assert_eq!(p.dir.len(), 5);
        assert_eq!(p.dir.get(&ids[0]).map(String::as_str), Some("ceremony"));
        assert_eq!(p.dir.get(&ids[3]).map(String::as_str), Some("raw/R6"));
    }

    #[test]
    fn without_a_master_the_shared_folder_is_it() {
        let (cat, ids) = catalog(&["a/x/1.jpg", "a/y/2.jpg"]);
        let p = plan(&cat, &ids, &SubLayout::default(), false);
        assert!(p.root.ends_with("/Wedding/a"), "{}", p.root);
        assert_eq!(names(&p), vec![("x".to_string(), 0, 1), ("y".to_string(), 0, 1)]);
    }

    #[test]
    fn rename_combine_move_and_order() {
        let (cat, ids) = catalog(&["ceremony/a.jpg", "ceremony/b.jpg", "raw/M262/c.dng", "raw/R6/d.cr3", "reception/e.jpg"]);
        let mut l = SubLayout { root: ROOT.into(), ..Default::default() };
        let rows = plan(&cat, &ids, &l, false).rows;
        // rename
        l.rename("reception", "party");
        // combine raw/R6 into raw/M262
        assert_eq!(l.combine(&rows, &["raw/R6".into()], "raw/M262"), 1);
        // a folder can't go into one inside it
        assert_eq!(l.combine(&rows, &["raw".into()], "raw/M262"), 0);
        let p = plan(&cat, &ids, &l, false);
        assert_eq!(
            names(&p),
            vec![("ceremony".to_string(), 0, 2), ("party".to_string(), 0, 1), ("raw".to_string(), 0, 2), ("raw/M262".to_string(), 1, 2)]
        );
        assert_eq!(p.dir.get(&ids[3]).map(String::as_str), Some("raw/M262"), "the combined folder's photo goes into the other");
        assert_eq!(p.rows.iter().find(|r| r.key == "raw/M262").map(|r| r.combined), Some(1));
        // un-nest raw/M262 and put it first
        let rows = p.rows;
        assert_eq!(l.move_to(&rows, &["raw/M262".into()], None, Some("ceremony")), 1);
        let p = plan(&cat, &ids, &l, false);
        assert_eq!(
            names(&p),
            vec![("M262".to_string(), 0, 2), ("ceremony".to_string(), 0, 2), ("party".to_string(), 0, 1), ("raw".to_string(), 0, 0)]
        );
        // nothing goes under itself
        let rows = p.rows;
        assert_eq!(l.move_to(&rows, &["raw".into()], Some("raw"), None), 0);
        // split gives the combined folder back
        assert_eq!(l.split(&["raw/M262".into()]), 1);
        let p = plan(&cat, &ids, &l, false);
        assert_eq!(p.dir.get(&ids[3]).map(String::as_str), Some("raw/R6"));
    }

    #[test]
    fn two_folders_with_one_name_are_made_different_and_loops_are_cut() {
        let (cat, ids) = catalog(&["a/x/1.jpg", "b/x/2.jpg"]);
        let mut l = SubLayout { root: ROOT.into(), ..Default::default() };
        let rows = plan(&cat, &ids, &l, false).rows;
        l.move_to(&rows, &["a/x".into(), "b/x".into()], None, None);
        let p = plan(&cat, &ids, &l, false);
        let top: Vec<&str> = p.rows.iter().filter(|r| r.depth == 0).map(|r| r.path.as_str()).collect();
        assert_eq!(top, vec!["a", "b", "x", "x-2"]);
        // a hand-written loop does not hang
        let l = SubLayout {
            root: ROOT.into(),
            parents: [("a".to_string(), "b".to_string()), ("b".to_string(), "a".to_string())].into(),
            ..Default::default()
        };
        let p = plan(&cat, &ids, &l, false);
        assert_eq!(p.rows.len(), 4);
        let l = SubLayout {
            root: ROOT.into(),
            into: [("a".to_string(), "b".to_string()), ("b".to_string(), "a".to_string())].into(),
            ..Default::default()
        };
        let _ = plan(&cat, &ids, &l, false);
    }

    #[test]
    fn num_puts_the_order_in_front_of_the_names() {
        let (cat, ids) = catalog(&["ceremony/a.jpg", "raw/R6/d.cr3", "reception/e.jpg"]);
        let mut l = SubLayout { root: ROOT.into(), ..Default::default() };
        let rows = plan(&cat, &ids, &l, true).rows;
        let paths: Vec<&str> = rows.iter().map(|r| r.path.as_str()).collect();
        assert_eq!(paths, vec!["01-ceremony", "02-raw", "02-raw/01-R6", "03-reception"]);
        // drag reception to the top: it is 01- now
        l.move_to(&rows, &["reception".into()], None, Some("ceremony"));
        let p = plan(&cat, &ids, &l, true);
        assert_eq!(p.rows.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(), vec!["01-reception", "02-ceremony", "03-raw", "03-raw/01-R6"]);
        assert_eq!(p.dir.get(&ids[0]).map(String::as_str), Some("02-ceremony"));
    }

    #[test]
    fn layout_in_a_request_is_checked() {
        use serde_json::json;
        assert!(SubLayout::validate("x", &json!({"root": "/a", "names": {"a": "b"}, "order": ["a"]})).is_ok());
        assert!(SubLayout::validate("x", &json!({"names": {"a": 3}})).is_err());
        assert!(SubLayout::validate("x", &json!({"nope": 1})).is_err());
        assert!(SubLayout::validate("x", &json!([])).is_err());
    }
}
