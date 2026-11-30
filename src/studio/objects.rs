//! The Map tab's object edits shown at once. A canvas edit of a `[[object]]` table (a place, a
//! removal, a move) changes the compiled scenario's objects here, as a new compile of the edited text
//! would: the same objects in the same order (`pack::compile::ObjectOrder` says where each row is).
//! Anything else (a key edit, another kind of table, a move that could land among equal cells of a
//! sorted package) is left to the build, which then replaces the scenario.

use crate::dt::dtm::MapObject;
use crate::pack::compile::{objects_of_fragment, ObjectOrder};
use crate::studio::edit::{Edit, Kind};

/// Applies `edits` (all of them `[[object]]` inserts, removals or cell moves, in the order of the
/// text) to `objects` and `order`. Nothing changes and `false` comes back when one of them is not
/// one of those, or when it cannot be placed as a compile would place it.
pub fn apply(objects: &mut Vec<MapObject>, order: &mut ObjectOrder, edits: &[Edit]) -> bool {
    let mut objs = objects.clone();
    let mut rows = order.rows.clone();
    for edit in edits {
        if !apply_one(&mut objs, &mut rows, order.sorted, edit) {
            return false;
        }
    }
    *objects = objs;
    order.rows = rows;
    true
}

fn apply_one(objs: &mut Vec<MapObject>, rows: &mut Vec<usize>, sorted: bool, edit: &Edit) -> bool {
    match edit {
        Edit::Insert { at, fragment } if at.kind == Kind::Object => {
            let Ok(new) = objects_of_fragment(&at.file, fragment) else { return false };
            // The new rows come last in the file, so after the equal cells of a sorted list.
            for o in new {
                let pos = if sorted { objs.partition_point(|p| key(p) <= key(&o)) } else { objs.len() };
                shift_in(objs, rows, pos, o);
                rows.push(pos);
            }
            true
        }
        Edit::Remove { at } if at.kind == Kind::Object => {
            let Some(&idx) = rows.get(at.index) else { return false };
            objs.remove(idx);
            rows.remove(at.index);
            for r in rows.iter_mut().filter(|r| **r > idx) {
                *r -= 1;
            }
            true
        }
        Edit::SetCell { at, cell: (x, y) } if at.kind == Kind::Object => {
            let (Ok(x), Ok(y)) = (u16::try_from(*x), u16::try_from(*y)) else { return false };
            let Some(&idx) = rows.get(at.index) else { return false };
            let mut o = objs[idx];
            o.x = x;
            o.y = y;
            if !sorted {
                objs[idx] = o;
                return true;
            }
            // The moved object leaves its place, then takes the sorted place of its new cell. With
            // another object on that cell, the file order would decide: left to the build.
            objs.remove(idx);
            for r in rows.iter_mut().filter(|r| **r > idx) {
                *r -= 1;
            }
            let pos = objs.partition_point(|p| key(p) < key(&o));
            if objs.get(pos).is_some_and(|p| key(p) == key(&o)) {
                return false;
            }
            shift_in(objs, rows, pos, o);
            rows[at.index] = pos;
            true
        }
        _ => false,
    }
}

/// Puts `o` at `pos` of `objs`, and makes each row that stood at or after `pos` point one further
/// on. The caller sets the row of the object (a new row is pushed, a moved one is set).
fn shift_in(objs: &mut Vec<MapObject>, rows: &mut [usize], pos: usize, o: MapObject) {
    objs.insert(pos, o);
    for r in rows.iter_mut().filter(|r| **r >= pos) {
        *r += 1;
    }
}

/// The sort key of an object: its row, then its column (the compile's order).
fn key(o: &MapObject) -> (u16, u16) {
    (o.y, o.x)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dt::dtm::MapObject;
    use crate::studio::edit::Locator;

    fn obj(x: u16, y: u16) -> MapObject {
        MapObject { x, y, sprite: 10, class: 9 }
    }

    fn at(index: usize) -> Locator {
        Locator { file: "maps/x/map.toml".into(), kind: Kind::Object, id: None, index }
    }

    fn insert(cell: (u32, u32)) -> Edit {
        let fragment = format!("[[object]]\nkind = \"trees\"\ncell = [{}, {}]\nsprite = 10\n", cell.0, cell.1);
        Edit::Insert { at: at(0), fragment }
    }

    #[test]
    fn a_file_ordered_list_takes_inserts_removals_and_moves_in_place() {
        let mut objects = vec![obj(5, 5), obj(1, 1)];
        let mut order = ObjectOrder { text: String::new(), rows: vec![0, 1], sorted: false };
        assert!(apply(&mut objects, &mut order, &[insert((0, 0))]));
        assert_eq!(objects, vec![obj(5, 5), obj(1, 1), obj(0, 0)]);
        assert_eq!(order.rows, vec![0, 1, 2]);
        assert!(apply(&mut objects, &mut order, &[Edit::Remove { at: at(0) }]));
        assert_eq!(objects, vec![obj(1, 1), obj(0, 0)]);
        assert_eq!(order.rows, vec![0, 1]);
        assert!(apply(&mut objects, &mut order, &[Edit::SetCell { at: at(1), cell: (9, 9) }]));
        assert_eq!(objects, vec![obj(1, 1), obj(9, 9)]);
    }

    #[test]
    fn a_sorted_list_keeps_the_compile_order_and_refuses_a_tie_on_a_move() {
        let mut objects = vec![obj(1, 1), obj(4, 1), obj(0, 3)];
        let mut order = ObjectOrder { text: String::new(), rows: vec![0, 1, 2], sorted: true };
        // A new object on the cell of (1, 1) comes after it (the file's last row).
        assert!(apply(&mut objects, &mut order, &[insert((1, 1))]));
        assert_eq!(objects, vec![obj(1, 1), obj(1, 1), obj(4, 1), obj(0, 3)]);
        assert_eq!(order.rows, vec![0, 2, 3, 1]);
        // The row 0 moves to (0, 3): a tie with the object there, so it is left to the build.
        let (kept, rows) = (objects.clone(), order.rows.clone());
        assert!(!apply(&mut objects, &mut order, &[Edit::SetCell { at: at(0), cell: (0, 3) }]));
        assert_eq!((objects.clone(), order.rows.clone()), (kept, rows));
        // A move to a free cell takes its sorted place.
        assert!(apply(&mut objects, &mut order, &[Edit::SetCell { at: at(0), cell: (7, 7) }]));
        assert_eq!(objects, vec![obj(1, 1), obj(4, 1), obj(0, 3), obj(7, 7)]);
    }

    #[test]
    fn a_key_edit_or_another_table_is_not_applied() {
        let mut objects = vec![obj(1, 1)];
        let mut order = ObjectOrder { text: String::new(), rows: vec![0], sorted: true };
        let key = Edit::SetValue { at: at(0), key: "sprite".into(), value: toml_edit::Value::from(3_i64) };
        assert!(!apply(&mut objects, &mut order, &[key]));
        let army = Edit::Remove { at: Locator { file: "maps/x/map.toml".into(), kind: Kind::Army, id: None, index: 0 } };
        assert!(!apply(&mut objects, &mut order, &[army]));
        assert_eq!(objects, vec![obj(1, 1)]);
    }
}
