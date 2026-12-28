//! Art libraries: reusable designs with their operations and images in one `.taglio-art` file.
use crate::store::{self, Loaded, Previous, Stored};
use crate::{LibraryError, Result, zipio};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use taglio_document::{Operation, OperationId, Project, Resource, ResourceId, Shape, ShapeId, ShapeKind};

pub const EXTENSION: &str = "taglio-art";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ArtId(pub uuid::Uuid);
impl ArtId {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self(uuid::Uuid::new_v4())
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct ArtItem {
    pub id: ArtId,
    pub name: String,
    pub tags: BTreeSet<String>,
    /// PNG file made by the caller.
    pub thumbnail: Option<Arc<Vec<u8>>>,
    pub fragment: Arc<Project>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OperationPolicy {
    /// Use the project's operation with the same colour when there is one, as pasting does.
    #[default]
    MatchColor,
    /// Always bring the operations of the item, with their settings.
    AddNew,
}
/// One open library.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ArtLibrary {
    pub name: String,
    items: Vec<ArtItem>,
    path: Option<PathBuf>,
    modified: bool,
}

#[derive(Serialize, Deserialize)]
struct Index {
    name: String,
    items: Vec<IndexItem>,
}
#[derive(Serialize, Deserialize)]
struct IndexItem {
    id: ArtId,
    name: String,
    #[serde(default)]
    tags: BTreeSet<String>,
}
impl Stored for Index {
    const FORMAT: &'static str = "taglio-art";
    const VERSION: u32 = 1;
}

/// The given top-level or nested shapes with only the operations and resources they use.
pub fn fragment(project: &Project, shapes: &BTreeSet<ShapeId>) -> Project {
    let mut f = Project::new(project.workspace.0, project.workspace.1);
    fn pick(v: &[Arc<Shape>], ids: &BTreeSet<ShapeId>, out: &mut Vec<Arc<Shape>>) {
        for s in v {
            if ids.contains(&s.id) { out.push(s.clone()) } else { pick(s.children(), ids, out) }
        }
    }
    pick(&project.shapes, shapes, &mut f.shapes);
    f.operations = project.operations.clone();
    f.resources = project.resources.clone();
    trim(&mut f);
    f
}
fn trim(f: &mut Project) {
    let (mut ops, mut res) = (BTreeSet::new(), BTreeSet::new());
    for s in &f.shapes {
        used(s, &mut ops, &mut res);
    }
    f.operations.retain(|o| ops.contains(&o.id));
    f.resources.retain(|k, _| res.contains(k));
}
/// Also looks into conversion backups, which `Project::used_resources` leaves out.
fn used(s: &Shape, ops: &mut BTreeSet<OperationId>, res: &mut BTreeSet<ResourceId>) {
    ops.extend(s.operation);
    for k in std::iter::once(&s.kind).chain(s.backup.as_deref()) {
        match k {
            ShapeKind::Bitmap(b) => drop(res.insert(b.image)),
            ShapeKind::Model(m) => drop(res.insert(m.source)),
            ShapeKind::Group { children } => children.iter().for_each(|c| used(c, ops, res)),
            ShapeKind::Array(a) => a.source.iter().for_each(|c| used(c, ops, res)),
            _ => {}
        }
    }
}
fn remap(s: &mut Shape, ops: &BTreeMap<OperationId, OperationId>, res: &BTreeMap<ResourceId, ResourceId>) {
    s.id = ShapeId::new();
    // An operation the fragment does not contain cannot be right in another project.
    s.operation = s.operation.and_then(|o| ops.get(&o).copied());
    for k in std::iter::once(&mut s.kind).chain(s.backup.as_deref_mut()) {
        match k {
            ShapeKind::Bitmap(b) => b.image = res.get(&b.image).copied().unwrap_or(b.image),
            ShapeKind::Model(m) => m.source = res.get(&m.source).copied().unwrap_or(m.source),
            ShapeKind::Group { children } => children.iter_mut().for_each(|c| remap(Arc::make_mut(c), ops, res)),
            ShapeKind::Array(a) => a.source.iter_mut().for_each(|c| remap(Arc::make_mut(c), ops, res)),
            _ => {}
        }
    }
}
/// Adds a fragment to a project with fresh identities, moved by `offset` millimetres.
/// Returns the new top-level shapes, for the selection. Run it inside `Editor::edit`.
pub fn insert_fragment(fragment: &Project, into: &mut Project, offset: (f64, f64), policy: OperationPolicy) -> Vec<ShapeId> {
    let (mut used_ops, mut used_res) = (BTreeSet::new(), BTreeSet::new());
    fragment.shapes.iter().for_each(|s| used(s, &mut used_ops, &mut used_res));
    let mut ops = BTreeMap::new();
    for o in fragment.operations.iter().filter(|o| used_ops.contains(&o.id)) {
        let known = into.operations.iter().find(|x| policy == OperationPolicy::MatchColor && x.color == o.color).map(|x| x.id);
        let id = known.unwrap_or_else(|| {
            let id = OperationId::new();
            into.operations.push(Operation { id, ..o.clone() });
            id
        });
        ops.insert(o.id, id);
    }
    let picked = fragment.resources.iter().filter(|(k, _)| used_res.contains(k));
    let res = picked.map(|(k, r)| (*k, into.add_resource(r.clone()))).collect();
    let mut out = vec![];
    for s in &fragment.shapes {
        let mut s = (**s).clone().at(offset.0, offset.1);
        remap(&mut s, &ops, &res);
        out.push(s.id);
        into.shapes.push(Arc::new(s));
    }
    out
}
fn check_name(name: &str) -> Result<()> {
    if name.trim().is_empty() { Err(LibraryError::Invalid("the art item needs a name".into())) } else { Ok(()) }
}
fn clean_tags(tags: impl IntoIterator<Item = String>) -> BTreeSet<String> {
    tags.into_iter().map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()).collect()
}

impl ArtLibrary {
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), ..Self::default() }
    }
    pub fn items(&self) -> &[ArtItem] {
        &self.items
    }
    pub fn item(&self, id: ArtId) -> Result<&ArtItem> {
        self.items.iter().find(|i| i.id == id).ok_or_else(|| LibraryError::NotFound("the art item".into()))
    }
    fn item_mut(&mut self, id: ArtId) -> Result<&mut ArtItem> {
        self.items.iter_mut().find(|i| i.id == id).ok_or_else(|| LibraryError::NotFound("the art item".into()))
    }
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }
    pub fn is_modified(&self) -> bool {
        self.modified
    }
    /// Unused operations and resources of the fragment are left out.
    pub fn add(
        &mut self,
        name: &str,
        mut fragment: Project,
        thumbnail: Option<Vec<u8>>,
        tags: impl IntoIterator<Item = String>,
    ) -> Result<ArtId> {
        check_name(name)?;
        if fragment.shapes.is_empty() {
            return Err(LibraryError::Invalid("the art item contains no shapes".into()));
        }
        check_png(thumbnail.as_deref())?;
        trim(&mut fragment);
        let id = ArtId::new();
        self.items.push(ArtItem {
            id,
            name: name.into(),
            tags: clean_tags(tags),
            thumbnail: thumbnail.map(Arc::new),
            fragment: Arc::new(fragment),
        });
        self.modified = true;
        Ok(id)
    }
    pub fn rename(&mut self, id: ArtId, name: &str) -> Result<()> {
        check_name(name)?;
        self.item_mut(id)?.name = name.into();
        self.modified = true;
        Ok(())
    }
    pub fn set_tags(&mut self, id: ArtId, tags: impl IntoIterator<Item = String>) -> Result<()> {
        self.item_mut(id)?.tags = clean_tags(tags);
        self.modified = true;
        Ok(())
    }
    pub fn set_thumbnail(&mut self, id: ArtId, png: Option<Vec<u8>>) -> Result<()> {
        check_png(png.as_deref())?;
        self.item_mut(id)?.thumbnail = png.map(Arc::new);
        self.modified = true;
        Ok(())
    }
    pub fn delete(&mut self, id: ArtId) -> Result<ArtItem> {
        let i = self.items.iter().position(|i| i.id == id).ok_or_else(|| LibraryError::NotFound("the art item".into()))?;
        self.modified = true;
        Ok(self.items.remove(i))
    }
    /// All tags with their number of uses.
    pub fn tags(&self) -> BTreeMap<&str, usize> {
        let mut m = BTreeMap::new();
        self.items.iter().flat_map(|i| &i.tags).for_each(|t| *m.entry(t.as_str()).or_default() += 1);
        m
    }
    /// Every word must occur in the name or a tag, and every tag in `tags` must be present.
    pub fn filter(&self, query: &str, tags: &BTreeSet<String>) -> Vec<&ArtItem> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let fits = |i: &&ArtItem| {
            let text = i.tags.iter().fold(i.name.to_lowercase(), |a, t| a + " " + &t.to_lowercase());
            tags.is_subset(&i.tags) && words.iter().all(|w| text.contains(w))
        };
        self.items.iter().filter(fits).collect()
    }
    pub fn insert(&self, id: ArtId, into: &mut Project, offset: (f64, f64), policy: OperationPolicy) -> Result<Vec<ShapeId>> {
        Ok(insert_fragment(&self.item(id)?.fragment, into, offset, policy))
    }

    // ------------------------------------------------------------ files

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let mut files: BTreeMap<String, Arc<Vec<u8>>> = BTreeMap::new();
        let items = self.items.iter().map(|i| IndexItem { id: i.id, name: i.name.clone(), tags: i.tags.clone() }).collect();
        files.insert("index.json".into(), store::encode(&Index { name: self.name.clone(), items })?.into());
        for i in &self.items {
            let json = serde_json::to_vec(&*i.fragment).map_err(|e| LibraryError::Invalid(format!("cannot store '{}': {e}", i.name)))?;
            // NaN becomes null in JSON and could not be opened again.
            serde_json::from_slice::<Project>(&json)
                .map_err(|e| LibraryError::Invalid(format!("'{}' contains a value that cannot be stored: {e}", i.name)))?;
            files.insert(format!("items/{}/project.json", i.id.0), json.into());
            if let Some(t) = &i.thumbnail {
                files.insert(format!("items/{}/thumbnail.png", i.id.0), t.clone());
            }
            for r in i.fragment.resources.values().filter(|r| !r.is_missing()) {
                files.insert(format!("resources/{}", r.sha256), r.bytes.clone());
            }
        }
        zipio::pack(files.iter().map(|(k, v)| (k.clone(), &v[..])))
    }
    pub fn from_bytes(bytes: &[u8], what: &str) -> Result<Loaded<Self>> {
        let mut files = zipio::unpack(bytes, what)?;
        let index = files.remove("index.json").ok_or_else(|| LibraryError::corrupt(what, "the index is missing"))?;
        let Loaded { value: index, mut warnings } = store::decode::<Index>(&index, what)?;
        let files: BTreeMap<String, Arc<Vec<u8>>> = files.into_iter().map(|(k, v)| (k, Arc::new(v))).collect();
        let mut items: Vec<ArtItem> = vec![];
        for i in index.items {
            // One damaged item must not hide the others.
            let project = files.get(&format!("items/{}/project.json", i.id.0)).ok_or_else(|| "its design is missing".to_owned());
            let mut p: Project = match project.and_then(|b| serde_json::from_slice(b).map_err(|e| e.to_string())) {
                Ok(p) => p,
                Err(e) => {
                    warnings.push(format!("the art item '{}' was skipped: {e}", i.name));
                    continue;
                }
            };
            for r in p.resources.values_mut() {
                match files.get(&format!("resources/{}", r.sha256)) {
                    Some(b) if Resource::new("", None, b.to_vec()).sha256 == r.sha256 => r.bytes = b.clone(),
                    Some(_) => warnings.push(format!("the image '{}' in '{}' is damaged", r.name, i.name)),
                    None => warnings.push(format!("the image '{}' in '{}' is missing", r.name, i.name)),
                }
            }
            let id = if items.iter().any(|x| x.id == i.id) { ArtId::new() } else { i.id };
            let thumbnail = files.get(&format!("items/{}/thumbnail.png", i.id.0)).filter(|t| check_png(Some(t)).is_ok()).cloned();
            items.push(ArtItem { id, name: i.name, tags: i.tags, thumbnail, fragment: Arc::new(p) });
        }
        Ok(Loaded { value: Self { name: index.name, items, path: None, modified: false }, warnings })
    }
    pub fn open(path: &Path) -> Result<Loaded<Self>> {
        let mut l = Self::from_bytes(&store::read_limited(path, zipio::MAX_TOTAL)?, &path.display().to_string())?;
        l.value.path = Some(path.to_owned());
        // Saving must not silently drop what could not be read: keep it marked as changed.
        l.value.modified = !l.warnings.is_empty();
        Ok(l)
    }
    /// Saves where the library was opened. The previous file stays as `.bak`.
    pub fn save(&mut self) -> Result<()> {
        let p = self.path.clone().ok_or_else(|| LibraryError::Invalid("choose a file for this art library first".into()))?;
        self.save_as(&p)
    }
    pub fn save_as(&mut self, path: &Path) -> Result<()> {
        store::write_atomic(path, &self.to_bytes()?, Previous::Keep)?;
        self.path = Some(path.to_owned());
        self.modified = false;
        Ok(())
    }
    /// A copy to give away: only `ids` (all when `None`), without the source paths and notes of
    /// your computer. Fails when an image is missing, since the copy would be incomplete.
    pub fn export_portable(&self, path: &Path, ids: Option<&BTreeSet<ArtId>>) -> Result<()> {
        let mut out = Self::new(self.name.clone());
        for i in self.items.iter().filter(|i| ids.is_none_or(|s| s.contains(&i.id))) {
            let mut p = (*i.fragment).clone();
            if let Some((_, r)) = p.missing_resources().first() {
                return Err(LibraryError::Invalid(format!("the image '{}' used by '{}' is missing; relink it first", r.name, i.name)));
            }
            p.resources.values_mut().for_each(|r| r.source_path = None);
            p.notes.clear();
            p.device = None;
            p.variables.csv = None;
            out.items.push(ArtItem { fragment: Arc::new(p), ..i.clone() });
        }
        if out.items.is_empty() {
            return Err(LibraryError::Invalid("there is nothing to export".into()));
        }
        store::write_atomic(path, &out.to_bytes()?, Previous::Discard)
    }
}
fn check_png(b: Option<&[u8]>) -> Result<()> {
    match b {
        Some(b) if !b.starts_with(b"\x89PNG\r\n\x1a\n") => Err(LibraryError::Invalid("the thumbnail is not a PNG image".into())),
        _ => Ok(()),
    }
}

/// All open libraries, in display order.
#[derive(Debug, Clone, Default)]
pub struct ArtShelf {
    pub libraries: Vec<ArtLibrary>,
}
impl ArtShelf {
    /// Index of the library; one that is already open is not read again.
    pub fn open(&mut self, path: &Path) -> Result<(usize, Vec<String>)> {
        let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
        let wanted = real(path);
        if let Some(i) = self.libraries.iter().position(|l| l.path().is_some_and(|p| real(p) == wanted)) {
            return Ok((i, vec![]));
        }
        let l = ArtLibrary::open(path)?;
        self.libraries.push(l.value);
        Ok((self.libraries.len() - 1, l.warnings))
    }
    pub fn close(&mut self, index: usize) -> Result<ArtLibrary> {
        if index < self.libraries.len() { Ok(self.libraries.remove(index)) } else { Err(LibraryError::NotFound("the art library".into())) }
    }
    /// Matching items of all libraries with the index of their library.
    pub fn filter(&self, query: &str, tags: &BTreeSet<String>) -> Vec<(usize, &ArtItem)> {
        self.libraries.iter().enumerate().flat_map(|(n, l)| l.filter(query, tags).into_iter().map(move |i| (n, i))).collect()
    }
    pub fn modified(&self) -> Vec<usize> {
        (0..self.libraries.len()).filter(|i| self.libraries[*i].modified).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use taglio_document::{BitmapShape, ProcessMode};
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

    fn project() -> Project {
        let mut p = Project::new(100.0, 100.0);
        p.operations[0].color = [1, 2, 3];
        p.operations.push(Operation::new(1, ProcessMode::Fill));
        p.operations.push(Operation::new(2, ProcessMode::Fill));
        let img = p.add_resource(Resource::new("cat.png", Some("C:/Users/me/cat.png".into()), b"cat bytes".to_vec()));
        p.add_resource(Resource::new("unused.png", None, b"unused".to_vec()));
        let bmp =
            ShapeKind::Bitmap(BitmapShape { image: img, width: 5.0, height: 5.0, settings: Default::default(), mask: None, crop: None });
        let rect = Shape::new(ShapeKind::Rect { width: 3.0, height: 4.0, radius: 0.0 }, Some(p.operations[0].id));
        let mut traced = Shape::new(ShapeKind::Ellipse { rx: 1.0, ry: 1.0 }, Some(p.operations[1].id));
        traced.backup = Some(Box::new(bmp));
        p.shapes.push(Arc::new(Shape::new(ShapeKind::Group { children: vec![Arc::new(rect), Arc::new(traced)] }, None)));
        p
    }
    fn all_ids(p: &Project) -> Vec<ShapeId> {
        let mut v = vec![];
        p.shapes.iter().for_each(|s| s.walk(&mut |s| v.push(s.id)));
        v
    }
    #[test]
    fn items_and_filter() {
        let mut l = ArtLibrary::new("Animals");
        assert!(l.add("Cat", Project::new(1.0, 1.0), None, []).is_err());
        assert!(l.add("Cat", project(), Some(b"GIF".to_vec()), []).is_err());
        let a = l.add("Black cat", project(), Some(PNG.to_vec()), ["pets".into(), " ".into()]).unwrap();
        l.add("Oak", project(), None, ["trees".into()]).unwrap();
        assert_eq!(l.item(a).unwrap().fragment.operations.len(), 2, "the unused operation is dropped");
        assert_eq!(l.item(a).unwrap().fragment.resources.len(), 1);
        assert_eq!(l.filter("CAT pet", &BTreeSet::new()).len(), 1);
        assert_eq!(l.filter("", &["trees".to_owned()].into()).len(), 1);
        assert_eq!(l.tags()["pets"], 1);
        l.rename(a, "Cat").unwrap();
        assert!(l.rename(a, "").is_err());
        l.delete(a).unwrap();
        assert!(l.delete(a).is_err() && l.insert(a, &mut project(), (0., 0.), OperationPolicy::AddNew).is_err());
    }
    #[test]
    fn file_round_trip() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a.taglio-art");
        let mut l = ArtLibrary::new("A");
        assert!(l.save().is_err());
        l.add("x", project(), Some(PNG.to_vec()), ["t".into()]).unwrap();
        assert!(l.is_modified());
        l.save_as(&f).unwrap();
        assert!(!l.is_modified());
        let r = ArtLibrary::open(&f).unwrap();
        assert_eq!((&r.value, r.warnings.len()), (&l, 0));
        assert_eq!(r.value.items()[0].fragment.resources.values().next().unwrap().bytes[..], b"cat bytes"[..]);
        l.save().unwrap();
        assert!(store::sibling(&f, "bak").exists());
        let mut s = ArtShelf::default();
        assert_eq!(s.open(&f).unwrap().0, s.open(&f).unwrap().0);
        let g = d.path().join("b.taglio-art");
        l.export_portable(&g, None).unwrap();
        assert_eq!(s.open(&g).unwrap().0, 1);
        assert!(s.libraries[1].items()[0].fragment.resources.values().all(|r| r.source_path.is_none() && !r.is_missing()));
        assert_eq!(s.filter("x", &BTreeSet::new()).len(), 2);
        assert!(s.modified().is_empty());
        s.close(1).unwrap();
        assert!(s.close(1).is_err());
    }
    #[test]
    fn damaged_files() {
        let mut l = ArtLibrary::new("A");
        l.add("good", project(), None, []).unwrap();
        let bad = l.add("bad", project(), None, []).unwrap();
        let mut files = zipio::unpack(&l.to_bytes().unwrap(), "t").unwrap();
        files.insert(format!("items/{}/project.json", bad.0), b"{".to_vec());
        for (k, v) in &mut files {
            if k.starts_with("resources/") {
                v.push(0);
            }
        }
        let z = zipio::pack(files.iter().map(|(k, v)| (k.clone(), &v[..]))).unwrap();
        let r = ArtLibrary::from_bytes(&z, "t").unwrap();
        assert_eq!((r.value.items().len(), r.warnings.len()), (1, 2));
        assert!(r.value.items()[0].fragment.resources.values().all(Resource::is_missing));
        assert!(ArtLibrary::from_bytes(b"not a zip", "t").is_err());
        let mut broken = ArtLibrary::new("B");
        broken.items = r.value.items.clone();
        // The missing image is only referenced by a conversion backup, so make it visible.
        let p = Arc::make_mut(&mut broken.items[0].fragment);
        let k = *p.resources.keys().next().unwrap();
        p.shapes.push(Arc::new(Shape::new(
            ShapeKind::Bitmap(BitmapShape { image: k, width: 1., height: 1., settings: Default::default(), mask: None, crop: None }),
            None,
        )));
        assert!(broken.export_portable(Path::new("never-written.taglio-art"), None).is_err());
    }
    #[test]
    fn insert_remaps_everything() {
        let mut l = ArtLibrary::new("A");
        let id = l.add("x", project(), None, []).unwrap();
        let mut p = Project::new(50.0, 50.0);
        p.operations[0].color = [1, 2, 3];
        let own = p.operations[0].id;
        l.insert(id, &mut p, (1.0, 2.0), OperationPolicy::MatchColor).unwrap();
        let sel = l.insert(id, &mut p, (0.0, 0.0), OperationPolicy::MatchColor).unwrap();
        assert_eq!((sel.len(), p.shapes.len(), p.operations.len(), p.resources.len()), (1, 2, 2, 1));
        assert_eq!(p.shapes[0].children()[0].operation, Some(own));
        assert!(p.operation(p.shapes[0].children()[1].operation.unwrap()).is_some());
        let ids = all_ids(&p);
        assert_eq!(ids.iter().collect::<BTreeSet<_>>().len(), 6);
        assert!(all_ids(&l.items()[0].fragment).iter().all(|i| !ids.contains(i)));
        let Some(ShapeKind::Bitmap(b)) = p.shapes[0].children()[1].backup.as_deref() else { panic!() };
        assert!(p.resources.contains_key(&b.image));
        l.insert(id, &mut p, (0.0, 0.0), OperationPolicy::AddNew).unwrap();
        assert_eq!(p.operations.len(), 4);
    }
    #[test]
    fn fragment_of_a_selection() {
        let p = project();
        let inner = p.shapes[0].children()[0].id;
        let f = fragment(&p, &[inner].into());
        assert_eq!((f.shapes.len(), f.operations.len(), f.resources.len()), (1, 1, 0));
    }
}
