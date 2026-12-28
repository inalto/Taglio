//! Material library: tested settings per material, linked to the operations that use them.
use crate::store::{self, Loaded, Stored};
use crate::{LibraryError, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use taglio_document::{Operation, OperationId, PresetId, PresetLink, ProcessSettings, Project, content_hash};

pub const EXTENSION: &str = "taglio-materials";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MaterialId(pub uuid::Uuid);
impl MaterialId {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self(uuid::Uuid::new_v4())
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub id: PresetId,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub layers: Vec<ProcessSettings>,
}
impl Preset {
    pub fn new(name: impl Into<String>, layers: Vec<ProcessSettings>) -> Self {
        Self { id: PresetId::new(), name: name.into(), description: String::new(), layers }
    }
    /// Comparable with `Operation::settings_hash`.
    pub fn settings_hash(&self) -> String {
        content_hash(&self.layers)
    }
    fn same_content(&self, o: &Self) -> bool {
        self.name == o.name && self.description == o.description && self.layers == o.layers
    }
    fn with_new_id(&self) -> Self {
        Self { id: PresetId::new(), ..self.clone() }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MaterialInfo {
    pub name: String,
    /// Millimetres; `None` when the presets do not depend on it.
    #[serde(default)]
    pub thickness: Option<f64>,
    #[serde(default)]
    pub description: String,
}
impl MaterialInfo {
    pub fn new(name: impl Into<String>, thickness: Option<f64>) -> Self {
        Self { name: name.into(), thickness, description: String::new() }
    }
    fn key(&self) -> (String, Option<u64>) {
        (self.name.clone(), self.thickness.map(f64::to_bits))
    }
    fn check(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(LibraryError::Invalid("the material needs a name".into()));
        }
        if self.thickness.is_some_and(|t| !(t.is_finite() && t > 0.0)) {
            return Err(LibraryError::Invalid("the thickness must be greater than zero, or empty".into()));
        }
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Material {
    #[serde(default = "MaterialId::new")]
    pub id: MaterialId,
    #[serde(flatten)]
    pub info: MaterialInfo,
    #[serde(default)]
    pub presets: Vec<Preset>,
}
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MaterialLibrary {
    pub materials: Vec<Material>,
}
impl Stored for MaterialLibrary {
    const FORMAT: &'static str = "taglio-materials";
    const VERSION: u32 = 1;
    fn check(&mut self) -> Vec<String> {
        let mut w = vec![];
        let (mut mats, mut ids) = (BTreeSet::new(), BTreeSet::new());
        for m in &mut self.materials {
            if !mats.insert(m.id) {
                m.id = MaterialId::new();
                w.push(format!("the material '{}' had the identifier of another one and received a new one", m.info.name));
            }
            for p in &mut m.presets {
                if !ids.insert(p.id) {
                    p.id = PresetId::new();
                    w.push(format!("the preset '{}' had the identifier of another one and received a new one", p.name));
                }
                for problem in p.layers.iter().flat_map(ProcessSettings::problems) {
                    w.push(format!("{} / {}: {problem}", m.info.name, p.name));
                }
            }
        }
        w
    }
}
/// How an operation relates to its library preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkState {
    Unlinked,
    InSync,
    /// The library changed since the link was made: offer "update from library".
    LibraryChanged,
    /// The operation was edited: offer "update library" or "unlink".
    OperationChanged,
    BothChanged,
    /// The preset is not in this library.
    PresetMissing,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit<'a> {
    pub material: &'a Material,
    /// `None` when the material itself matches.
    pub preset: Option<&'a Preset>,
}

fn no_material() -> LibraryError {
    LibraryError::NotFound("the material".into())
}
fn no_preset() -> LibraryError {
    LibraryError::NotFound("the material preset".into())
}
fn check_layers(layers: &[ProcessSettings]) -> Result<()> {
    if layers.is_empty() {
        return Err(LibraryError::Invalid("a preset needs at least one layer".into()));
    }
    let p: Vec<_> = layers.iter().flat_map(ProcessSettings::problems).collect();
    if p.is_empty() { Ok(()) } else { Err(LibraryError::Invalid(p.join("; "))) }
}

impl MaterialLibrary {
    pub fn load(path: &Path) -> Result<Option<Loaded<Self>>> {
        store::load(path)
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        store::save(path, self)
    }
    /// Library with only the given materials, for a partial export.
    pub fn subset(&self, ids: &BTreeSet<MaterialId>) -> Self {
        Self { materials: self.materials.iter().filter(|m| ids.contains(&m.id)).cloned().collect() }
    }

    pub fn material(&self, id: MaterialId) -> Option<&Material> {
        self.materials.iter().find(|m| m.id == id)
    }
    fn material_mut(&mut self, id: MaterialId) -> Result<&mut Material> {
        self.materials.iter_mut().find(|m| m.id == id).ok_or_else(no_material)
    }
    pub fn preset(&self, id: PresetId) -> Option<(&Material, &Preset)> {
        self.presets().find(|(_, p)| p.id == id)
    }
    pub fn presets(&self) -> impl Iterator<Item = (&Material, &Preset)> {
        self.materials.iter().flat_map(|m| m.presets.iter().map(move |p| (m, p)))
    }
    fn preset_mut(&mut self, id: PresetId) -> Result<&mut Preset> {
        self.materials.iter_mut().flat_map(|m| &mut m.presets).find(|p| p.id == id).ok_or_else(no_preset)
    }
    fn check_free(&self, info: &MaterialInfo, except: Option<MaterialId>) -> Result<()> {
        info.check()?;
        if self.materials.iter().any(|m| Some(m.id) != except && m.info.key() == info.key()) {
            return Err(LibraryError::Duplicate(format!("the material '{}' with this thickness", info.name)));
        }
        Ok(())
    }
    pub fn add_material(&mut self, info: MaterialInfo) -> Result<MaterialId> {
        self.check_free(&info, None)?;
        let id = MaterialId::new();
        self.materials.push(Material { id, info, presets: vec![] });
        Ok(id)
    }
    pub fn update_material(&mut self, id: MaterialId, info: MaterialInfo) -> Result<()> {
        self.check_free(&info, Some(id))?;
        self.material_mut(id)?.info = info;
        Ok(())
    }
    pub fn remove_material(&mut self, id: MaterialId) -> Result<Material> {
        let i = self.materials.iter().position(|m| m.id == id).ok_or_else(no_material)?;
        Ok(self.materials.remove(i))
    }
    pub fn add_preset(&mut self, material: MaterialId, preset: Preset) -> Result<PresetId> {
        check_layers(&preset.layers)?;
        let id = preset.id;
        if self.preset(id).is_some() {
            return Err(LibraryError::Duplicate("the preset identifier".into()));
        }
        let m = self.material_mut(material)?;
        check_preset_name(m, &preset.name, None)?;
        m.presets.push(preset);
        Ok(id)
    }
    /// Replaces the preset with the same id.
    pub fn update_preset(&mut self, preset: Preset) -> Result<()> {
        check_layers(&preset.layers)?;
        let m = self.preset(preset.id).ok_or_else(no_preset)?.0;
        check_preset_name(m, &preset.name, Some(preset.id))?;
        let slot = self.preset_mut(preset.id)?;
        *slot = preset;
        Ok(())
    }
    pub fn remove_preset(&mut self, id: PresetId) -> Result<Preset> {
        for m in &mut self.materials {
            if let Some(i) = m.presets.iter().position(|p| p.id == id) {
                return Ok(m.presets.remove(i));
            }
        }
        Err(no_preset())
    }
    pub fn move_preset(&mut self, id: PresetId, to: MaterialId) -> Result<()> {
        let (from, p) = self.preset(id).ok_or_else(no_preset)?;
        if from.id != to {
            check_preset_name(self.material(to).ok_or_else(no_material)?, &p.name, None)?;
            let p = self.remove_preset(id)?;
            self.material_mut(to)?.presets.push(p);
        }
        Ok(())
    }
    pub fn duplicate_preset(&mut self, id: PresetId) -> Result<PresetId> {
        let (m, p) = self.preset(id).ok_or_else(no_preset)?;
        let mut copy = p.with_new_id();
        copy.name = free_name(&p.name, |n| m.presets.iter().any(|p| p.name == n));
        self.add_preset(m.id, copy)
    }
    /// Every word must occur in the names, thickness or descriptions; case is ignored.
    pub fn search(&self, query: &str) -> Vec<Hit<'_>> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let mut out = vec![];
        for m in &self.materials {
            let t = m.info.thickness.map(|t| format!("{t} mm {t}mm")).unwrap_or_default();
            let own = format!("{} {} {}", m.info.name, t, m.info.description).to_lowercase();
            if words.iter().all(|w| own.contains(w)) {
                out.push(Hit { material: m, preset: None });
            }
            for p in &m.presets {
                let all = format!("{own} {} {}", p.name, p.description).to_lowercase();
                if words.iter().all(|w| all.contains(w)) {
                    out.push(Hit { material: m, preset: Some(p) });
                }
            }
        }
        out
    }

    // ------------------------------------------------------------ links

    /// Copies the preset into the operation and remembers where it came from.
    pub fn link(&self, op: &mut Operation, id: PresetId) -> Result<()> {
        let (_, p) = self.preset(id).ok_or_else(no_preset)?;
        op.layers = p.layers.clone();
        op.preset = Some(PresetLink { id, hash: p.settings_hash() });
        Ok(())
    }
    /// Keeps the settings.
    pub fn unlink(op: &mut Operation) {
        op.preset = None;
    }
    pub fn link_state(&self, op: &Operation) -> LinkState {
        let Some(l) = &op.preset else { return LinkState::Unlinked };
        let Some((_, p)) = self.preset(l.id) else { return LinkState::PresetMissing };
        let (lib, own) = (p.settings_hash(), op.settings_hash());
        match (lib == own, op.preset_is_stale(&lib), own != l.hash) {
            (true, ..) | (_, false, false) => LinkState::InSync,
            (_, true, false) => LinkState::LibraryChanged,
            (_, false, true) => LinkState::OperationChanged,
            (_, true, true) => LinkState::BothChanged,
        }
    }
    /// Linked operations that are not in sync.
    pub fn stale_links(&self, project: &Project) -> Vec<(OperationId, LinkState)> {
        let s = project.operations.iter().map(|o| (o.id, self.link_state(o)));
        s.filter(|(_, s)| !matches!(s, LinkState::Unlinked | LinkState::InSync)).collect()
    }
    /// Replaces the operation's settings, also those edited by hand.
    pub fn update_from_library(&self, op: &mut Operation) -> Result<()> {
        let id = op.preset.as_ref().map(|l| l.id).ok_or_else(|| LibraryError::Invalid("the operation is not linked to a preset".into()))?;
        self.link(op, id)
    }
    /// Stores the operation's settings in its preset. Other operations linked to it become stale.
    pub fn update_library_from_operation(&mut self, op: &mut Operation) -> Result<()> {
        let l = op.preset.as_mut().ok_or_else(|| LibraryError::Invalid("the operation is not linked to a preset".into()))?;
        check_layers(&op.layers)?;
        let p = self.preset_mut(l.id)?;
        p.layers = op.layers.clone();
        l.hash = p.settings_hash();
        Ok(())
    }
    /// New preset from an operation, which is linked to it.
    pub fn create_preset_from(&mut self, op: &mut Operation, material: MaterialId, name: &str) -> Result<PresetId> {
        let id = self.add_preset(material, Preset::new(name, op.layers.clone()))?;
        self.link(op, id)?;
        Ok(id)
    }
}
fn check_preset_name(m: &Material, name: &str, except: Option<PresetId>) -> Result<()> {
    if name.trim().is_empty() {
        return Err(LibraryError::Invalid("the preset needs a name".into()));
    }
    if m.presets.iter().any(|p| Some(p.id) != except && p.name == name) {
        return Err(LibraryError::Duplicate(format!("the preset '{name}' in '{}'", m.info.name)));
    }
    Ok(())
}
/// `name`, or `name (2)`, `name (3)` … when taken.
pub(crate) fn free_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_owned();
    }
    (2u32..).map(|i| format!("{name} ({i})")).find(|n| !taken(n)).unwrap_or_default()
}

// ---------------------------------------------------------------- merge

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Resolution {
    KeepMine,
    TakeTheirs,
    /// Both versions stay; theirs gets a new identity. If one side deleted the item, it is kept.
    KeepBoth,
}
#[derive(Debug, Clone, PartialEq)]
pub enum ConflictItem {
    /// Name, thickness or description. `None`: deleted on that side.
    Material {
        mine: Option<MaterialInfo>,
        theirs: Option<MaterialInfo>,
    },
    Preset {
        material: String,
        mine: Option<Preset>,
        theirs: Option<Preset>,
    },
}
/// Both sides changed the same thing in different ways.
#[derive(Debug, Clone, PartialEq)]
pub struct Conflict {
    /// Key for [`Merge::apply`].
    pub index: usize,
    pub item: ConflictItem,
}
/// A prepared merge. Nothing changes until [`Merge::apply`].
///
/// With a common `base` (the library as last exchanged) changes and deletions of either side are
/// carried over and only contradictions are conflicts. Without it every difference in a common item
/// is a conflict and nothing is ever deleted. Items are matched by identifier, then by name.
/// A preset that was moved to another material stays where it is in `mine`.
#[derive(Debug, Clone)]
pub struct Merge {
    base: Option<MaterialLibrary>,
    mine: MaterialLibrary,
    theirs: MaterialLibrary,
    pub conflicts: Vec<Conflict>,
}
impl Merge {
    pub fn new(base: Option<MaterialLibrary>, mine: MaterialLibrary, theirs: MaterialLibrary) -> Self {
        let mut conflicts = vec![];
        merge(base.as_ref(), &mine, &theirs, &mut |item| {
            conflicts.push(Conflict { index: conflicts.len(), item });
            Resolution::KeepMine
        });
        Self { base, mine, theirs, conflicts }
    }
    /// Fails when a conflict has no resolution.
    pub fn apply(&self, answers: &BTreeMap<usize, Resolution>) -> Result<MaterialLibrary> {
        let open = self.conflicts.iter().filter(|c| !answers.contains_key(&c.index)).count();
        if open > 0 {
            return Err(LibraryError::Unresolved(open));
        }
        // Conflicts depend on the inputs only, so the second run asks in the same order.
        let mut i = 0;
        Ok(merge(self.base.as_ref(), &self.mine, &self.theirs, &mut |_| {
            i += 1;
            answers.get(&(i - 1)).copied().unwrap_or(Resolution::KeepMine)
        }))
    }
    pub fn apply_all(&self, r: Resolution) -> Result<MaterialLibrary> {
        self.apply(&self.conflicts.iter().map(|c| (c.index, r)).collect())
    }
}

fn merge(
    base: Option<&MaterialLibrary>,
    mine: &MaterialLibrary,
    theirs: &MaterialLibrary,
    decide: &mut dyn FnMut(ConflictItem) -> Resolution,
) -> MaterialLibrary {
    use Resolution::*;
    let base_material = |id| base.and_then(|b| b.material(id));
    let base_preset = |id| base.and_then(|b| b.preset(id)).map(|(_, p)| p);
    let mut out = mine.clone();
    let mut paired = BTreeSet::new();
    // Material in `out` that receives new presets of each of their materials.
    let mut target: BTreeMap<MaterialId, MaterialId> = BTreeMap::new();

    for t in &theirs.materials {
        let same_name =
            || mine.materials.iter().find(|m| m.info.key() == t.info.key() && theirs.material(m.id).is_none() && !paired.contains(&m.id));
        let b = base_material(t.id);
        if let Some(m) = mine.material(t.id).or_else(same_name) {
            paired.insert(m.id);
            target.insert(t.id, m.id);
            if m.info == t.info || b.is_some_and(|b| b.info == t.info) {
                continue;
            }
            let take = b.is_some_and(|b| b.info == m.info)
                || match decide(ConflictItem::Material { mine: Some(m.info.clone()), theirs: Some(t.info.clone()) }) {
                    KeepMine => false,
                    TakeTheirs => true,
                    KeepBoth => {
                        let presets = t.presets.iter().map(Preset::with_new_id).collect();
                        out.materials.push(Material { id: MaterialId::new(), info: t.info.clone(), presets });
                        false
                    }
                };
            if take && let Ok(o) = out.material_mut(m.id) {
                o.info = t.info.clone();
            }
            continue;
        }
        // Not in mine: new, or deleted here.
        let restore = match b {
            None => true,
            Some(b) if b == t => false,
            Some(_) => decide(ConflictItem::Material { mine: None, theirs: Some(t.info.clone()) }) != KeepMine,
        };
        if restore {
            let presets = t.presets.iter().filter(|p| mine.preset(p.id).is_none()).cloned().collect();
            out.materials.push(Material { presets, ..t.clone() });
        }
    }

    let mut paired_presets = BTreeSet::new();
    for (tm, t) in theirs.presets() {
        let home = target.get(&tm.id).and_then(|id| mine.material(*id));
        let same_name = || {
            let mut c = home.into_iter().flat_map(|m| &m.presets);
            c.find(|p| p.name == t.name && theirs.preset(p.id).is_none() && !paired_presets.contains(&p.id))
        };
        let b = base_preset(t.id);
        if let Some(m) = mine.preset(t.id).map(|(_, p)| p).or_else(same_name) {
            paired_presets.insert(m.id);
            if m.same_content(t) || b.is_some_and(|b| b.same_content(t)) {
                continue;
            }
            let owner = mine.preset(m.id).map(|(o, _)| o);
            let ask = || ConflictItem::Preset {
                material: owner.map(|o| o.info.name.clone()).unwrap_or_default(),
                mine: Some(m.clone()),
                theirs: Some(t.clone()),
            };
            match if b.is_some_and(|b| b.same_content(m)) { TakeTheirs } else { decide(ask()) } {
                KeepMine => {}
                TakeTheirs => {
                    if let Ok(o) = out.preset_mut(m.id) {
                        *o = Preset { id: m.id, ..t.clone() };
                    }
                }
                KeepBoth => {
                    if let Some(o) = owner.and_then(|o| out.material_mut(o.id).ok()) {
                        o.presets.push(t.with_new_id());
                    }
                }
            }
            continue;
        }
        // The whole material was handled above when it has no counterpart.
        let Some(home) = home else { continue };
        let add = match b {
            None => true,
            Some(b) if b.same_content(t) => false,
            Some(_) => {
                let c = ConflictItem::Preset { material: home.info.name.clone(), mine: None, theirs: Some(t.clone()) };
                decide(c) != KeepMine
            }
        };
        if add && let Ok(o) = out.material_mut(home.id) {
            o.presets.push(t.clone());
        }
    }

    // Deleted by them.
    for (mm, m) in mine.presets() {
        let Some(b) = base_preset(m.id) else { continue };
        if theirs.preset(m.id).is_some() || paired_presets.contains(&m.id) {
            continue;
        }
        let ask = || ConflictItem::Preset { material: mm.info.name.clone(), mine: Some(m.clone()), theirs: None };
        if b.same_content(m) || decide(ask()) == TakeTheirs {
            let _ = out.remove_preset(m.id);
        }
    }
    for m in &mine.materials {
        let Some(b) = base_material(m.id) else { continue };
        if theirs.material(m.id).is_some() || paired.contains(&m.id) {
            continue;
        }
        let delete = b.info == m.info || decide(ConflictItem::Material { mine: Some(m.info.clone()), theirs: None }) == TakeTheirs;
        // Presets added or kept here protect their material.
        if delete && out.material(m.id).is_some_and(|m| m.presets.is_empty()) {
            let _ = out.remove_material(m.id);
        }
    }
    unique_names(&mut out);
    out
}
fn unique_names(lib: &mut MaterialLibrary) {
    let mut keys = BTreeSet::new();
    for m in &mut lib.materials {
        let t = m.info.key().1;
        m.info.name = free_name(&m.info.name, |n| keys.contains(&(n.to_owned(), t)));
        keys.insert(m.info.key());
        let mut names = BTreeSet::new();
        for p in &mut m.presets {
            p.name = free_name(&p.name, |n| names.contains(n));
            names.insert(p.name.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use taglio_document::ProcessMode;

    fn layers(power: f64) -> Vec<ProcessSettings> {
        let mut s = ProcessSettings::with_mode(ProcessMode::Line);
        s.max_power.0 = power;
        vec![s]
    }
    fn sample() -> (MaterialLibrary, MaterialId, PresetId) {
        let mut l = MaterialLibrary::default();
        let m = l.add_material(MaterialInfo::new("Birch plywood", Some(3.0))).unwrap();
        let p = l.add_preset(m, Preset::new("Cut", layers(80.0))).unwrap();
        (l, m, p)
    }
    #[test]
    fn crud() {
        let (mut l, m, p) = sample();
        assert!(matches!(l.add_material(MaterialInfo::new("Birch plywood", Some(3.0))), Err(LibraryError::Duplicate(_))));
        let m2 = l.add_material(MaterialInfo::new("Birch plywood", Some(4.0))).unwrap();
        assert!(l.add_material(MaterialInfo::new(" ", None)).is_err());
        assert!(l.add_material(MaterialInfo::new("x", Some(-1.0))).is_err());
        assert!(l.add_preset(m, Preset::new("Cut", layers(1.0))).is_err());
        assert!(l.add_preset(m, Preset::new("Bad", layers(150.0))).is_err());
        assert!(l.add_preset(m, Preset::new("Empty", vec![])).is_err());
        let c = l.duplicate_preset(p).unwrap();
        assert_eq!(l.preset(c).unwrap().1.name, "Cut (2)");
        l.move_preset(p, m2).unwrap();
        assert_eq!(l.preset(p).unwrap().0.id, m2);
        l.remove_preset(p).unwrap();
        assert!(l.remove_preset(p).is_err());
        assert_eq!(l.remove_material(m).unwrap().presets.len(), 1);
        assert!(l.update_material(m, MaterialInfo::new("y", None)).is_err());
    }
    #[test]
    fn search_words() {
        let (l, ..) = sample();
        assert_eq!(l.search("3mm BIRCH").len(), 2);
        assert_eq!(l.search("birch cut").len(), 1);
        assert!(l.search("acrylic").is_empty());
        assert_eq!(l.search("").len(), 2);
    }
    #[test]
    fn links() {
        let (mut l, _, p) = sample();
        let mut op = Operation::new(0, ProcessMode::Fill);
        assert_eq!(l.link_state(&op), LinkState::Unlinked);
        assert!(l.update_from_library(&mut op).is_err());
        l.link(&mut op, p).unwrap();
        assert_eq!((l.link_state(&op), op.layers.clone()), (LinkState::InSync, layers(80.0)));
        op.layers = layers(70.0);
        assert_eq!(l.link_state(&op), LinkState::OperationChanged);
        l.update_preset(Preset { id: p, ..Preset::new("Cut", layers(60.0)) }).unwrap();
        assert_eq!(l.link_state(&op), LinkState::BothChanged);
        let mut other = op.clone();
        l.update_library_from_operation(&mut op).unwrap();
        assert_eq!((l.link_state(&op), &l.preset(p).unwrap().1.layers), (LinkState::InSync, &op.layers));
        other.layers = layers(80.0);
        assert_eq!(l.link_state(&other), LinkState::LibraryChanged);
        let mut proj = Project::new(10.0, 10.0);
        proj.operations = vec![op.clone(), other.clone()];
        assert_eq!(l.stale_links(&proj), vec![(other.id, LinkState::LibraryChanged)]);
        l.update_from_library(&mut other).unwrap();
        assert_eq!(other.layers, op.layers);
        l.remove_preset(p).unwrap();
        assert_eq!(l.link_state(&op), LinkState::PresetMissing);
        MaterialLibrary::unlink(&mut op);
        assert_eq!((op.preset.is_none(), op.layers), (true, layers(70.0)));
    }
    #[test]
    fn link_survives_the_file() {
        let (mut l, m, _) = sample();
        // A value whose shortest text form needs exact parsing.
        let id = l.add_preset(m, Preset::new("odd", layers(33.300000000000004))).unwrap();
        let mut op = Operation::new(0, ProcessMode::Line);
        l.link(&mut op, id).unwrap();
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a.taglio-materials");
        l.save(&f).unwrap();
        let r = MaterialLibrary::load(&f).unwrap().unwrap();
        assert_eq!((&r.value, r.warnings.len()), (&l, 0));
        assert_eq!(r.value.link_state(&op), LinkState::InSync);
    }
    #[test]
    fn duplicate_ids_in_files_are_repaired() {
        let (mut l, ..) = sample();
        l.materials.push(Material { info: MaterialInfo::new("Other", None), ..l.materials[0].clone() });
        let r = store::decode::<MaterialLibrary>(&store::encode(&l).unwrap(), "t").unwrap();
        assert_eq!(r.warnings.len(), 2);
        assert_ne!(r.value.materials[0].id, r.value.materials[1].id);
        assert_ne!(r.value.materials[0].presets[0].id, r.value.materials[1].presets[0].id);
    }
    #[test]
    fn preset_conflict_resolutions() {
        let (base, m, p) = sample();
        let (mut mine, mut theirs) = (base.clone(), base.clone());
        mine.preset_mut(p).unwrap().layers = layers(70.0);
        theirs.preset_mut(p).unwrap().layers = layers(90.0);
        let g = Merge::new(Some(base), mine.clone(), theirs);
        assert_eq!(g.conflicts.len(), 1);
        assert!(matches!(g.apply(&BTreeMap::new()), Err(LibraryError::Unresolved(1))));
        assert_eq!(g.apply_all(Resolution::KeepMine).unwrap(), mine);
        assert_eq!(g.apply_all(Resolution::TakeTheirs).unwrap().preset(p).unwrap().1.layers, layers(90.0));
        let both = g.apply_all(Resolution::KeepBoth).unwrap();
        let names: Vec<_> = both.material(m).unwrap().presets.iter().map(|p| (p.name.as_str(), p.layers.clone())).collect();
        assert_eq!(names, vec![("Cut", layers(70.0)), ("Cut (2)", layers(90.0))]);
    }
    #[test]
    fn deletions() {
        let (base, m, p) = sample();
        let empty = MaterialLibrary::default();
        let run = |b: Option<&MaterialLibrary>, x: &MaterialLibrary, y: &MaterialLibrary| Merge::new(b.cloned(), x.clone(), y.clone());
        assert_eq!(run(Some(&base), &base, &empty).apply_all(Resolution::KeepMine).unwrap(), empty);
        assert_eq!(run(Some(&base), &empty, &base).apply_all(Resolution::KeepMine).unwrap(), empty);
        assert_eq!(run(None, &base, &empty).apply_all(Resolution::TakeTheirs).unwrap(), base);
        assert_eq!(run(None, &empty, &base).apply_all(Resolution::KeepMine).unwrap(), base);
        // Deleted there, edited here.
        let mut edited = base.clone();
        edited.preset_mut(p).unwrap().layers = layers(5.0);
        let g = run(Some(&base), &edited, &empty);
        assert_eq!(g.conflicts.len(), 1);
        assert_eq!(g.apply_all(Resolution::KeepBoth).unwrap(), edited);
        assert_eq!(g.apply_all(Resolution::TakeTheirs).unwrap(), empty);
        // Deleted here, edited there.
        let g = run(Some(&base), &empty, &edited);
        assert_eq!((g.conflicts.len(), g.apply_all(Resolution::KeepMine).unwrap()), (1, empty.clone()));
        assert_eq!(g.apply_all(Resolution::TakeTheirs).unwrap(), edited);
        // Only the preset is deleted here.
        let mut no_preset = base.clone();
        no_preset.remove_preset(p).unwrap();
        let g = run(Some(&base), &no_preset, &edited);
        assert_eq!(g.conflicts.len(), 1);
        assert_eq!(g.apply_all(Resolution::TakeTheirs).unwrap().material(m).unwrap().presets.len(), 1);
    }
    #[test]
    fn libraries_made_independently_match_by_name() {
        let (a, ..) = sample();
        let (b, ..) = sample();
        let g = Merge::new(None, a.clone(), b);
        assert!(g.conflicts.is_empty());
        assert_eq!(g.apply_all(Resolution::KeepMine).unwrap(), a);
    }

    /// Small universe of ids and names so that collisions of every kind are frequent.
    fn library() -> impl Strategy<Value = MaterialLibrary> {
        let preset = (0u8..6, 0u8..4, 1u8..4);
        let material = (0u8..4, 0u8..3, 0u8..2, prop::collection::vec(preset, 0..4));
        prop::collection::vec(material, 0..4).prop_map(|ms| {
            let mut l = MaterialLibrary::default();
            let (mut mi, mut pi) = (BTreeSet::new(), BTreeSet::new());
            for (id, name, desc, ps) in ms {
                let info = MaterialInfo { name: format!("M{name}"), thickness: None, description: format!("{desc}") };
                if !mi.insert(id) || l.check_free(&info, None).is_err() {
                    continue;
                }
                let mut m = Material { id: MaterialId(uuid::Uuid::from_u128(id.into())), info, presets: vec![] };
                for (id, name, power) in ps {
                    let p =
                        Preset { id: PresetId(uuid::Uuid::from_u128(id.into())), ..Preset::new(format!("P{name}"), layers(power.into())) };
                    if check_preset_name(&m, &p.name, None).is_ok() && pi.insert(id) {
                        m.presets.push(p);
                    }
                }
                l.materials.push(m);
            }
            l
        })
    }
    fn assert_sound(l: &MaterialLibrary) {
        let ids: BTreeSet<_> = l.presets().map(|(_, p)| p.id).collect();
        assert_eq!(ids.len(), l.presets().count());
        assert_eq!(l.materials.iter().map(|m| m.id).collect::<BTreeSet<_>>().len(), l.materials.len());
        assert_eq!(l.materials.iter().map(|m| m.info.key()).collect::<BTreeSet<_>>().len(), l.materials.len());
        for m in &l.materials {
            assert_eq!(m.presets.iter().map(|p| &p.name).collect::<BTreeSet<_>>().len(), m.presets.len());
        }
    }
    fn powers(l: &MaterialLibrary) -> BTreeSet<(PresetId, String)> {
        l.presets().map(|(_, p)| (p.id, format!("{:?}", p.layers))).collect()
    }
    proptest! {
        #[test]
        fn merging_the_same_changes_nothing(b in library(), m in library()) {
            for base in [None, Some(b)] {
                let g = Merge::new(base, m.clone(), m.clone());
                prop_assert!(g.conflicts.is_empty());
                prop_assert_eq!(g.apply_all(Resolution::TakeTheirs).unwrap(), m.clone());
            }
        }
        #[test]
        fn unchanged_theirs_keeps_mine(b in library(), m in library()) {
            let g = Merge::new(Some(b.clone()), m.clone(), b);
            prop_assert!(g.conflicts.is_empty());
            prop_assert_eq!(g.apply_all(Resolution::TakeTheirs).unwrap(), m);
        }
        #[test]
        fn unchanged_mine_takes_their_presets(b in library(), t in library()) {
            let g = Merge::new(Some(b.clone()), b, t.clone());
            let r = g.apply_all(Resolution::TakeTheirs).unwrap();
            assert_sound(&r);
            let have: BTreeSet<_> = powers(&r).into_iter().map(|p| p.1).collect();
            prop_assert!(powers(&t).iter().all(|p| have.contains(&p.1)));
        }
        #[test]
        fn nothing_is_lost_without_base(m in library(), t in library()) {
            for r in [Resolution::KeepMine, Resolution::KeepBoth] {
                let g = Merge::new(None, m.clone(), t.clone());
                let out = g.apply_all(r).unwrap();
                assert_sound(&out);
                prop_assert!(powers(&m).is_subset(&powers(&out)));
                if r == Resolution::KeepBoth {
                    let have: BTreeSet<_> = powers(&out).into_iter().map(|p| p.1).collect();
                    prop_assert!(powers(&t).iter().all(|p| have.contains(&p.1)));
                }
            }
        }
        #[test]
        fn every_mix_of_answers_is_sound(b in library(), m in library(), t in library(), picks in prop::collection::vec(0u8..3, 32)) {
            let g = Merge::new(Some(b), m, t);
            let all = [Resolution::KeepMine, Resolution::TakeTheirs, Resolution::KeepBoth];
            let answers = g.conflicts.iter().map(|c| (c.index, all[picks[c.index % 32] as usize])).collect();
            assert_sound(&g.apply(&answers).unwrap());
        }
    }
}
