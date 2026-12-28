//! Editing session: current project, selection and undo history.
use crate::*;
use std::collections::BTreeSet;
use std::sync::Arc;

pub type Selection = BTreeSet<ShapeId>;

#[derive(Debug, Clone)]
struct Snapshot {
    project: Arc<Project>,
    selection: Selection,
    label: String,
}
/// Holds immutable snapshots that share unchanged shapes, so undo is exact and cheap.
#[derive(Debug, Clone)]
pub struct Editor {
    project: Arc<Project>,
    selection: Selection,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    coalesce: Option<String>,
    revision: u64,
    saved: Option<Arc<Project>>,
    pub limit: usize,
}
impl Default for Editor {
    fn default() -> Self {
        Self::new(Project::default())
    }
}
impl Editor {
    pub fn new(p: Project) -> Self {
        let project = Arc::new(p);
        Self {
            saved: Some(project.clone()),
            project,
            selection: Selection::new(),
            undo: vec![],
            redo: vec![],
            coalesce: None,
            revision: 0,
            limit: 500,
        }
    }
    pub fn project(&self) -> &Arc<Project> {
        &self.project
    }
    pub fn selection(&self) -> &Selection {
        &self.selection
    }
    /// Increases with every change of the project; used to invalidate caches and plans.
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn is_dirty(&self) -> bool {
        self.saved.as_ref().is_none_or(|s| !Arc::ptr_eq(s, &self.project) && **s != *self.project)
    }
    pub fn mark_saved(&mut self) {
        self.saved = Some(self.project.clone());
        self.coalesce = None;
    }
    /// Used after crash recovery: the content exists only in memory.
    pub fn mark_unsaved(&mut self) {
        self.saved = None;
    }
    pub fn edit<T>(&mut self, label: &str, f: impl FnOnce(&mut Project, &mut Selection) -> Result<T>) -> Result<T> {
        self.edit_with(label, None, f)
    }
    /// Consecutive edits with the same `key` become one undo step (interactive drags).
    /// On error nothing changes.
    pub fn edit_with<T>(&mut self, label: &str, key: Option<&str>, f: impl FnOnce(&mut Project, &mut Selection) -> Result<T>) -> Result<T> {
        let mut p = self.project.clone();
        let mut sel = self.selection.clone();
        let out = f(Arc::make_mut(&mut p), &mut sel)?;
        if *p == *self.project && sel == self.selection {
            return Ok(out);
        }
        if !sel.is_empty() {
            let mut known = std::collections::HashSet::new();
            p.shapes.iter().for_each(|s| {
                s.walk(&mut |x| {
                    known.insert(x.id);
                })
            });
            sel.retain(|id| known.contains(id));
        }
        let merge = key.is_some() && self.coalesce.as_deref() == key && !self.undo.is_empty();
        if !merge {
            self.undo.push(Snapshot { project: self.project.clone(), selection: self.selection.clone(), label: label.into() });
            if self.undo.len() > self.limit {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.coalesce = key.map(Into::into);
        self.project = p;
        self.selection = sel;
        self.revision += 1;
        Ok(out)
    }
    /// End a coalesced interaction.
    pub fn commit(&mut self) {
        self.coalesce = None;
    }
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|s| s.label.as_str())
    }
    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|s| s.label.as_str())
    }
    pub fn undo(&mut self) -> bool {
        let Some(s) = self.undo.pop() else { return false };
        self.redo.push(Snapshot {
            project: std::mem::replace(&mut self.project, s.project),
            selection: std::mem::replace(&mut self.selection, s.selection),
            label: s.label,
        });
        self.coalesce = None;
        self.revision += 1;
        true
    }
    pub fn redo(&mut self) -> bool {
        let Some(s) = self.redo.pop() else { return false };
        self.undo.push(Snapshot {
            project: std::mem::replace(&mut self.project, s.project),
            selection: std::mem::replace(&mut self.selection, s.selection),
            label: s.label,
        });
        self.coalesce = None;
        self.revision += 1;
        true
    }
    /// Selection changes are part of history but do not touch the project.
    pub fn select(&mut self, sel: Selection) {
        if sel != self.selection {
            let _ = self.edit_with("Select", Some("select"), |_, s| {
                *s = sel;
                Ok(())
            });
        }
    }
    pub fn select_all(&mut self) {
        let s = self.project.shapes.iter().filter(|s| s.visible && !s.locked).map(|s| s.id).collect();
        self.select(s);
    }
    pub fn invert_selection(&mut self) {
        let s = self.project.shapes.iter().filter(|s| s.visible && !s.locked && !self.selection.contains(&s.id)).map(|s| s.id).collect();
        self.select(s);
    }
    pub fn selected(&self) -> Vec<&Shape> {
        self.project.shapes.iter().filter(|s| self.selection.contains(&s.id)).map(|s| &**s).collect()
    }
    /// Shapes for the clipboard, with the resources and operations they use.
    pub fn copy(&self) -> Clip {
        let shapes: Vec<Arc<Shape>> = self.project.shapes.iter().filter(|s| self.selection.contains(&s.id)).cloned().collect();
        let tmp = Project { shapes: shapes.clone(), ..(*self.project).clone() };
        let used = tmp.used_resources();
        let mut ops = BTreeSet::new();
        shapes.iter().for_each(|s| s.walk(&mut |s| ops.extend(s.operation)));
        Clip {
            shapes,
            operations: self.project.operations.iter().filter(|o| ops.contains(&o.id)).cloned().collect(),
            resources: self.project.resources.iter().filter(|r| used.contains(r.0)).map(|(k, v)| (*k, v.clone())).collect(),
        }
    }
    pub fn paste(&mut self, clip: &Clip, dx: f64, dy: f64) -> Result<()> {
        if clip.shapes.is_empty() {
            return Err(DocumentError::NothingSelected);
        }
        self.edit("Paste", |p, sel| {
            for (k, r) in &clip.resources {
                p.resources.entry(*k).or_insert_with(|| r.clone());
            }
            let mut map = std::collections::BTreeMap::new();
            for o in &clip.operations {
                if p.operation(o.id).is_none() {
                    let to = p.operations.iter().find(|x| x.color == o.color).map(|x| x.id);
                    if to.is_none() {
                        p.operations.push(o.clone());
                    }
                    map.insert(o.id, to.unwrap_or(o.id));
                }
            }
            sel.clear();
            for s in &clip.shapes {
                let mut d = s.duplicate().at(dx, dy);
                remap(&mut d, &map);
                sel.insert(d.id);
                p.shapes.push(Arc::new(d));
            }
            Ok(())
        })
    }
    pub fn duplicate(&mut self) -> Result<()> {
        let c = self.copy();
        self.paste(&c, 0.0, 0.0)
    }
    pub fn delete_selected(&mut self) -> Result<usize> {
        if self.selection.is_empty() {
            return Err(DocumentError::NothingSelected);
        }
        self.edit("Delete", |p, sel| {
            let n = p.shapes.len();
            p.shapes.retain(|s| !sel.contains(&s.id) || s.locked);
            sel.clear();
            Ok(n - p.shapes.len())
        })
    }
    pub fn add(&mut self, s: Shape) -> Result<ShapeId> {
        self.edit(&format!("Add {}", s.kind_name().to_lowercase()), |p, sel| {
            let id = s.id;
            p.shapes.push(Arc::new(s));
            *sel = [id].into();
            Ok(id)
        })
    }
}
fn remap(s: &mut Shape, map: &std::collections::BTreeMap<OperationId, OperationId>) {
    if let Some(o) = s.operation.and_then(|o| map.get(&o)) {
        s.operation = Some(*o);
    }
    if let Some(c) = s.children_mut() {
        c.iter_mut().for_each(|c| remap(Arc::make_mut(c), map));
    }
}
#[derive(Debug, Clone, Default)]
pub struct Clip {
    pub shapes: Vec<Arc<Shape>>,
    pub operations: Vec<Operation>,
    pub resources: Vec<(ResourceId, Resource)>,
}
/// What happens to the artwork of a deleted operation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OrphanPolicy {
    DeleteShapes,
    MoveTo(OperationId),
    Unassign,
}
impl Editor {
    pub fn shapes_using(&self, op: OperationId) -> usize {
        let mut n = 0;
        self.project.shapes.iter().for_each(|s| s.walk(&mut |s| n += usize::from(s.operation == Some(op))));
        n
    }
    pub fn delete_operation(&mut self, op: OperationId, policy: OrphanPolicy) -> Result<()> {
        self.edit("Delete operation", |p, _| {
            let i = p.operations.iter().position(|o| o.id == op).ok_or(DocumentError::NoSuchOperation)?;
            if let OrphanPolicy::MoveTo(t) = policy
                && (t == op || p.operation(t).is_none())
            {
                return Err(DocumentError::NoSuchOperation);
            }
            p.operations.remove(i);
            fn go(v: &mut Vec<Arc<Shape>>, op: OperationId, policy: OrphanPolicy) {
                v.retain_mut(|s| {
                    let mut uses = false;
                    s.walk(&mut |x| uses |= x.operation == Some(op));
                    if !uses {
                        return true;
                    }
                    let s = Arc::make_mut(s);
                    if let Some(c) = s.children_mut() {
                        go(c, op, policy);
                        return !s.children().is_empty();
                    }
                    match policy {
                        OrphanPolicy::DeleteShapes => return false,
                        OrphanPolicy::MoveTo(t) => s.operation = Some(t),
                        OrphanPolicy::Unassign => s.operation = None,
                    }
                    true
                });
            }
            go(&mut p.shapes, op, policy);
            Ok(())
        })
    }
}
