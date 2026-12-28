use crate::{Builder, PlanError, PlanInput};
use std::result::Result;
use std::sync::Arc;
use taglio_document::geometry::{Affine, PathData, Rect, union_bounds};
use taglio_document::plan::Severity;
use taglio_document::*;

/// One leaf shape ready for planning, in design space.
pub struct Item {
    pub op: usize,
    pub shape: Arc<Shape>,
    pub root: ShapeId,
    pub priority: i32,
    pub cut_last: bool,
    pub transform: Affine,
    pub path: PathData,
    pub bounds: Option<Rect>,
}
pub struct Collected {
    pub items: Vec<Item>,
    /// Bounds of everything that could be output, ignoring "selection only".
    pub whole_bounds: Option<Rect>,
}
pub fn collect(input: &PlanInput, b: &mut Builder) -> Result<Collected, PlanError> {
    let p = input.project;
    let mut items = vec![];
    let mut whole = None;
    if p.job.selection_only && input.selection.is_empty() {
        b.diag(
            Severity::Error,
            "empty_selection",
            "Only the selection is to be output, but nothing is selected".into(),
            "Select artwork or turn off \"selected only\"",
            None,
            None,
        );
    }
    let n = p.shapes.len().max(1) as f64;
    for (i, s) in p.shapes.iter().filter(|s| s.visible).enumerate() {
        b.tick("Collecting artwork", 0.1 * i as f64 / n)?;
        let wanted = !p.job.selection_only || input.selection.contains(&s.id);
        let mut leaves = vec![];
        input.resolver.visit(s, Affine::IDENTITY, &input.resolver.vars, &mut |l| leaves.push(l));
        for l in leaves {
            let sh = l.shape;
            let Some(op) = sh.operation.and_then(|o| p.operations.iter().position(|x| x.id == o)) else {
                if wanted {
                    b.diag(
                        Severity::Warning,
                        "unassigned",
                        format!("'{}' has no operation and will not be output", sh.label()),
                        "Assign it to an operation",
                        Some(sh.id),
                        None,
                    );
                }
                continue;
            };
            let o = &p.operations[op];
            if !o.output || !o.visible {
                continue;
            }
            let path = match input.resolver.outline(sh, &l.vars) {
                Ok(q) => q.transformed(l.transform),
                Err(e) => {
                    if wanted {
                        b.diag(
                            Severity::Error,
                            "unresolved",
                            format!("'{}': {e}", sh.label()),
                            "Correct the shape's properties",
                            Some(sh.id),
                            Some(o.id),
                        );
                    }
                    continue;
                }
            };
            let bounds = path.bounds();
            whole = union_bounds([whole, bounds]);
            if !wanted {
                continue;
            }
            let raster_mode = o.layers.iter().any(|l| l.enabled && l.mode == ProcessMode::Image);
            if sh.is_raster() && !raster_mode {
                b.diag(
                    Severity::Warning,
                    "image_in_vector_operation",
                    format!("Image '{}' is in '{}', which has no image layer; it will not be output", sh.label(), o.name),
                    "Set the operation to Image",
                    Some(sh.id),
                    Some(o.id),
                );
                continue;
            }
            if !sh.is_raster() && o.layers.iter().all(|l| !l.enabled || l.mode == ProcessMode::Image) {
                b.diag(
                    Severity::Warning,
                    "vector_in_image_operation",
                    format!("'{}' is in '{}', which only outputs images", sh.label(), o.name),
                    "Convert it to an image or change the operation",
                    Some(sh.id),
                    Some(o.id),
                );
                continue;
            }
            if o.fills() && path.open_count() > 0 && !sh.is_raster() {
                b.diag(
                    Severity::Warning,
                    "open_fill",
                    format!("'{}' has {} open path(s), which cannot be filled", sh.label(), path.open_count()),
                    "Close or join the paths",
                    Some(sh.id),
                    Some(o.id),
                );
            }
            // Instances share the shape, so identical arrays stay cheap.
            items.push(Item {
                op,
                shape: Arc::new(sh.clone()),
                root: l.root,
                priority: l.priority,
                cut_last: l.cut_last,
                transform: l.transform,
                path,
                bounds,
            });
        }
    }
    Ok(Collected { items, whole_bounds: whole })
}
