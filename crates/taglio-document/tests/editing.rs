use taglio_document::arrange::*;
use taglio_document::editor::OrphanPolicy;
use taglio_document::geometry::boolean::{BoolOp, Join};
use taglio_document::geometry::{Affine, PathData, Point, Rect};
use taglio_document::resolve::{NoOutlines, Resolver};
use taglio_document::*;

fn rect(w: f64, h: f64) -> Shape {
    Shape::new(ShapeKind::Rect { width: w, height: h, radius: 0. }, None)
}
fn setup(v: &[(f64, f64, f64)]) -> Editor {
    let mut e = Editor::default();
    let op = e.project().operations[0].id;
    for &(x, y, s) in v {
        let mut r = rect(s, s).at(x, y);
        r.operation = Some(op);
        e.add(r).unwrap();
    }
    e.select_all();
    e
}
fn res(e: &Editor) -> Resolver<'static> {
    Resolver::new(&NoOutlines, e.project(), "2026-01-01T00:00:00")
}
fn b(e: &Editor, i: usize) -> Rect {
    res(e).bounds(&e.project().shapes[i]).unwrap()
}
#[test]
fn every_edit_can_be_undone_and_redone() {
    let mut e = setup(&[(10., 10., 10.), (40., 20., 20.), (90., 5., 6.)]);
    let r = res(&e);
    let before = e.project().clone();
    type Edit = Box<dyn Fn(&mut Editor, &Resolver) -> Result<()>>;
    let edits: Vec<Edit> = vec![
        Box::new(|e, r| e.align(r, Align::Left, false)),
        Box::new(|e, r| e.distribute(r, true, false)),
        Box::new(|e, _| e.group().map(drop)),
        Box::new(|e, r| e.weld(r)),
        Box::new(|e, r| e.offset(r, 1., Join::Round, false)),
        Box::new(|e, r| e.convert_to_paths(r)),
        Box::new(|e, _| e.duplicate()),
        Box::new(|e, _| e.delete_selected().map(drop)),
        Box::new(|e, _| e.make_array(ArrayLayout::Grid(GridLayout::default()), 0).map(drop)),
        Box::new(|e, r| e.break_apart(r)),
        Box::new(|e, r| e.same_size(r, true)),
    ];
    for (i, f) in edits.iter().enumerate() {
        f(&mut e, &r).unwrap();
        let after = e.project().clone();
        assert_ne!(after, before, "edit {i} changed nothing");
        assert!(e.undo());
        assert_eq!(*e.project(), before, "edit {i}");
        assert!(e.redo());
        assert_eq!(*e.project(), after, "edit {i}");
        e.undo();
    }
}
#[test]
fn drags_coalesce_and_failures_change_nothing() {
    let mut e = setup(&[(10., 10., 10.)]);
    let start = e.project().clone();
    for _ in 0..10 {
        e.transform_selection(Affine::translate((1., 0.)), "Move", Some("drag1")).unwrap();
    }
    e.commit();
    assert!((b(&e, 0).x0 - 15.).abs() < 1e-9);
    e.undo();
    assert_eq!(*e.project(), start);
    let rev = e.revision();
    assert!(e.align(&res(&e), Align::Left, false).is_err());
    assert!(e.transform_selection(Affine::scale(0.), "Bad", None).is_err());
    assert_eq!(e.revision(), rev);
}
#[test]
fn alignment_and_distribution() {
    let mut e = setup(&[(10., 10., 10.), (40., 20., 20.), (90., 5., 6.)]);
    let r = res(&e);
    e.distribute(&r, true, false).unwrap();
    let (g1, g2) = (b(&e, 1).x0 - b(&e, 0).x1, b(&e, 2).x0 - b(&e, 1).x1);
    assert!((g1 - g2).abs() < 1e-9);
    e.move_together(&r, true).unwrap();
    assert!((b(&e, 1).x0 - b(&e, 0).x1).abs() < 1e-9 && (b(&e, 2).x0 - b(&e, 1).x1).abs() < 1e-9);
    e.align(&r, Align::Center, true).unwrap();
    assert!((0..3).all(|i| b(&e, i).center().distance(Point::new(200., 200.)) < 1e-9));
    e.move_to_page(&r, Anchor { col: 2, row: 2 }).unwrap();
    assert!((b(&e, 1).x1 - 400.).abs() < 1e-9);
}
#[test]
fn group_ungroup_keeps_positions() {
    let mut e = setup(&[(10., 10., 10.), (40., 20., 20.)]);
    let want = [b(&e, 0), b(&e, 1)];
    let id = e.group().unwrap();
    e.transform_selection(Affine::translate((5., 5.)), "Move", None).unwrap();
    assert_eq!(e.project().find(id).unwrap().children().len(), 2);
    e.ungroup().unwrap();
    for (i, w) in want.iter().enumerate() {
        assert!((b(&e, i).x0 - w.x0 - 5.).abs() < 1e-9);
    }
}
#[test]
fn auto_group_nests_by_containment() {
    let mut e = setup(&[(50., 50., 60.), (50., 50., 10.), (60., 60., 5.), (200., 200., 10.)]);
    assert_eq!(e.auto_group(&res(&e)).unwrap(), 1);
    assert_eq!(e.project().shapes.len(), 2);
    assert_eq!(e.project().shapes[0].children().len(), 3);
}
#[test]
fn boolean_and_locked() {
    let mut e = setup(&[(0., 0., 10.), (5., 0., 10.)]);
    e.boolean(&res(&e), BoolOp::Subtract).unwrap();
    assert!((b(&e, 0).width() - 5.).abs() < 1e-6);
    let id = e.project().shapes[0].id;
    e.edit("Lock", |p, _| {
        p.find_mut(id)?.locked = true;
        Ok(())
    })
    .unwrap();
    assert!(matches!(e.group(), Err(DocumentError::Locked(_))));
    assert_eq!(e.delete_selected().unwrap(), 0);
}
#[test]
fn arrays() {
    let mut e = setup(&[(5., 5., 10.)]);
    let g = GridLayout { columns: 3, rows: 2, spacing_x: 2., spacing_y: 3., random_rotation: 0., ..Default::default() };
    let id = e.make_array(ArrayLayout::Grid(g), 1).unwrap();
    let r = b(&e, 0);
    assert!((r.width() - 34.).abs() < 1e-9 && (r.height() - 23.).abs() < 1e-9);
    e.edit("Remove member", |p, _| {
        if let ShapeKind::Array(a) = &mut p.find_mut(id)?.kind {
            a.removed.push(4)
        }
        Ok(())
    })
    .unwrap();
    e.flatten_arrays(&res(&e)).unwrap();
    assert_eq!(e.project().shapes[0].children().len(), 5);
    let mut c = setup(&[(20., 0., 2.)]);
    c.make_array(ArrayLayout::Circular { count: 4, center: Point::ZERO, start_deg: 0., sweep_deg: 360., rotate: true }, 0).unwrap();
    assert!((b(&c, 0).width() - 42.).abs() < 1e-6);
    c.exit_array().unwrap();
    assert!((b(&c, 0).width() - 2.).abs() < 1e-9);
}
#[test]
fn deleting_an_operation_handles_artwork() {
    let mut e = setup(&[(0., 0., 10.), (20., 0., 10.)]);
    let op = e.project().operations[0].id;
    e.group().unwrap();
    assert_eq!(e.shapes_using(op), 2);
    e.delete_operation(op, OrphanPolicy::Unassign).unwrap();
    assert_eq!(e.shapes_using(op), 0);
    assert_eq!(e.project().shapes.len(), 1);
    e.undo();
    e.delete_operation(op, OrphanPolicy::DeleteShapes).unwrap();
    assert!(e.project().shapes.is_empty());
}
#[test]
fn duplicates_and_selection_queries() {
    let mut e = setup(&[(50., 50., 60.), (50., 50., 10.), (50., 50., 10.), (300., 300., 8.)]);
    let r = res(&e);
    assert_eq!(e.delete_duplicates(&r, 0.01).unwrap(), 1);
    let big = e.project().shapes[0].id;
    e.select([big].into());
    e.select_contained(&r);
    assert_eq!(e.selection().len(), 1);
    e.select_smaller(&r).unwrap();
    assert_eq!(e.selection().len(), 2);
    let op = e.project().operations[0].id;
    e.edit("Fill", |p, _| {
        p.operation_mut(op)?.layers[0].mode = ProcessMode::Fill;
        Ok(())
    })
    .unwrap();
    let open = Shape::path(PathData::line(Point::ZERO, Point::new(5., 5.)), Some(op));
    let id = e.add(open).unwrap();
    e.select_all();
    e.select_open_fills(&r);
    assert_eq!(e.selection(), &[id].into());
}
#[test]
fn clipboard_between_documents_and_dirty_state() {
    let a = setup(&[(0., 0., 10.)]);
    let mut t = Editor::default();
    assert!(!t.is_dirty());
    t.paste(&a.copy(), 3., 0.).unwrap();
    assert!(t.is_dirty());
    assert_eq!(t.project().shapes[0].operation, Some(t.project().operations[0].id), "same colour maps to the existing operation");
    t.undo();
    assert!(!t.is_dirty());
}
#[test]
fn json_round_trip_and_hash() {
    let mut e = setup(&[(1., 2., 3.)]);
    e.make_array(ArrayLayout::Grid(GridLayout::default()), 2).unwrap();
    let j = serde_json::to_string(&**e.project()).unwrap();
    let p: Project = serde_json::from_str(&j).unwrap();
    assert_eq!(p, **e.project());
    assert_eq!(p.plan_hash(), e.project().plan_hash());
}
#[test]
fn copies_of_converted_images_keep_the_original_picture() {
    let mut p = Project::new(100., 100.);
    let id = p.add_resource(Resource::new("photo.png", None, vec![1, 2, 3]));
    let mut s = Shape::new(ShapeKind::Rect { width: 10., height: 10., radius: 0. }, None);
    s.backup = Some(Box::new(ShapeKind::Bitmap(BitmapShape {
        image: id,
        width: 10.,
        height: 10.,
        settings: Default::default(),
        mask: None,
        crop: None,
    })));
    let mut e = Editor::new(p);
    e.add(s).unwrap();
    e.select_all();
    let clip = e.copy();
    let mut other = Editor::new(Project::new(100., 100.));
    other.paste(&clip, 0., 0.).unwrap();
    let Some(ShapeKind::Bitmap(b)) = other.project().shapes[0].backup.as_deref() else { panic!() };
    assert_eq!(other.project().resources[&b.image].bytes[..], [1, 2, 3]);
}
