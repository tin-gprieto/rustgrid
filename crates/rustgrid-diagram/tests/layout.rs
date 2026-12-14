//! T3: layered auto-layout.

use std::collections::{BTreeSet, HashMap};

use rustgrid_diagram::{
    Diagram, DiagramColumn, DiagramNote, DiagramTable, Endpoint, LayoutOptions, Origin, Point,
    Rect, Relation, Size, layout, place_right_of,
};

fn table(id: u64, name: &str, columns: usize) -> DiagramTable {
    DiagramTable {
        id,
        name: name.into(),
        columns: (0..columns)
            .map(|i| DiagramColumn {
                name: format!("c{i}"),
                data_type: "int".into(),
                primary_key: i == 0,
                not_null: true,
                hidden: false,
            })
            .collect(),
        ..DiagramTable::default()
    }
}

/// `from` references `to` (an FK on `from`).
fn relation(id: u64, from: u64, to: u64) -> Relation {
    Relation {
        id,
        from: Endpoint {
            table: from,
            columns: vec!["c1".into()],
        },
        to: Endpoint {
            table: to,
            columns: vec!["c0".into()],
        },
        ..Relation::default()
    }
}

fn sizes(diagram: &Diagram) -> HashMap<u64, Size> {
    diagram
        .tables
        .iter()
        .map(|t| {
            let size = Size {
                width: 100.0 + 10.0 * (t.id % 3) as f32,
                height: 30.0 + 18.0 * t.columns.len() as f32,
            };
            (t.id, size)
        })
        .collect()
}

fn rect(diagram: &Diagram, sizes: &HashMap<u64, Size>, id: u64) -> Rect {
    Rect {
        origin: diagram.table(id).unwrap().pos,
        size: sizes[&id],
    }
}

fn assert_no_overlap(diagram: &Diagram, sizes: &HashMap<u64, Size>) {
    for (i, a) in diagram.tables.iter().enumerate() {
        for b in &diagram.tables[i + 1..] {
            let (ra, rb) = (rect(diagram, sizes, a.id), rect(diagram, sizes, b.id));
            let apart = ra.origin.x + ra.size.width <= rb.origin.x
                || rb.origin.x + rb.size.width <= ra.origin.x
                || ra.origin.y + ra.size.height <= rb.origin.y
                || rb.origin.y + rb.size.height <= ra.origin.y;
            assert!(apart, "{} overlaps {}", a.name, b.name);
        }
    }
}

fn positions(diagram: &Diagram) -> Vec<(u64, Point)> {
    let mut positions: Vec<_> = diagram.tables.iter().map(|t| (t.id, t.pos)).collect();
    positions.sort_by_key(|(id, _)| *id);
    positions
}

fn sample() -> Diagram {
    let mut diagram = Diagram::new("d", Origin::Free);
    diagram.tables = vec![
        table(1, "customers", 3),
        table(2, "orders", 5),
        table(3, "order_items", 4),
        table(4, "products", 6),
        table(5, "categories", 2),
        table(6, "suppliers", 3),
        table(7, "audit", 2),
        table(8, "settings", 4),
        table(9, "tags", 2),
        table(10, "post_tags", 2),
    ];
    diagram.relations = vec![
        relation(20, 2, 1),
        relation(21, 3, 2),
        relation(22, 3, 4),
        relation(23, 4, 5),
        relation(24, 4, 6),
        relation(25, 10, 9),
    ];
    diagram
}

#[test]
fn boxes_do_not_overlap_and_layers_follow_fk_direction() {
    let mut diagram = sample();
    let sizes = sizes(&diagram);
    layout(&mut diagram, &sizes, &LayoutOptions::default());
    assert_no_overlap(&diagram, &sizes);
    for relation in &diagram.relations {
        let from = rect(&diagram, &sizes, relation.from.table);
        let to = rect(&diagram, &sizes, relation.to.table);
        // The referenced table sits in an earlier (left) layer than the referencing one.
        assert!(
            to.origin.x + to.size.width < from.origin.x,
            "relation {} is not left-to-right",
            relation.id
        );
    }
}

#[test]
fn cycles_and_self_references_terminate() {
    let mut diagram = Diagram::new("d", Origin::Free);
    diagram.tables = vec![table(1, "a", 2), table(2, "b", 2), table(3, "c", 2)];
    diagram.relations = vec![
        relation(10, 1, 2),
        relation(11, 2, 3),
        relation(12, 3, 1),
        relation(13, 2, 2),
        relation(14, 2, 1),
    ];
    let sizes = sizes(&diagram);
    layout(&mut diagram, &sizes, &LayoutOptions::default());
    assert_no_overlap(&diagram, &sizes);
    let xs: BTreeSet<i64> = diagram.tables.iter().map(|t| t.pos.x as i64).collect();
    assert!(xs.len() > 1, "a cycle still spreads over several layers");
}

#[test]
fn components_are_packed_in_a_grid() {
    let mut diagram = sample();
    let sizes = sizes(&diagram);
    layout(&mut diagram, &sizes, &LayoutOptions::default());
    let bounds = diagram.bounds(|t| sizes[&t.id]).unwrap();
    let total_width: f32 = sizes.values().map(|s| s.width).sum();
    assert!(
        bounds.size.width < total_width,
        "components are not all in one row"
    );
    let ys: BTreeSet<i64> = diagram.tables.iter().map(|t| t.pos.y as i64).collect();
    assert!(ys.len() > 1);
}

#[test]
fn no_relations_uses_a_grid() {
    let mut diagram = Diagram::new("d", Origin::Free);
    diagram.tables = (1..=9).map(|id| table(id, &format!("t{id}"), 3)).collect();
    let sizes: HashMap<u64, Size> = diagram
        .tables
        .iter()
        .map(|t| {
            let size = Size {
                width: 120.0,
                height: 84.0,
            };
            (t.id, size)
        })
        .collect();
    layout(&mut diagram, &sizes, &LayoutOptions::default());
    assert_no_overlap(&diagram, &sizes);
    let xs: BTreeSet<i64> = diagram.tables.iter().map(|t| t.pos.x as i64).collect();
    let ys: BTreeSet<i64> = diagram.tables.iter().map(|t| t.pos.y as i64).collect();
    assert_eq!((xs.len(), ys.len()), (3, 3));
}

#[test]
fn layout_is_deterministic() {
    let mut first = sample();
    let sizes = sizes(&first);
    let mut second = first.clone();
    second.tables.reverse();
    second.relations.reverse();
    layout(&mut first, &sizes, &LayoutOptions::default());
    layout(&mut second, &sizes, &LayoutOptions::default());
    assert_eq!(positions(&first), positions(&second));
    let mut third = first.clone();
    layout(&mut third, &sizes, &LayoutOptions::default());
    assert_eq!(positions(&first), positions(&third));
}

#[test]
fn place_right_of_keeps_the_existing_tables() {
    let mut diagram = sample();
    let sizes = sizes(&diagram);
    let options = LayoutOptions::default();
    layout(&mut diagram, &sizes, &options);
    let before = positions(&diagram);

    diagram.tables.push(table(30, "new_a", 2));
    diagram.tables.push(table(31, "new_b", 3));
    diagram.relations.push(relation(40, 31, 30));
    diagram.relations.push(relation(41, 31, 1));
    let sizes = self::sizes(&diagram);
    let existing = Rect {
        origin: Point { x: 0.0, y: 0.0 },
        size: Size {
            width: 500.0,
            height: 300.0,
        },
    };
    place_right_of(&mut diagram, Some(existing), &[30, 31], &sizes, &options);

    let after = positions(&diagram);
    for (id, pos) in &before {
        assert!(after.contains(&(*id, *pos)), "table {id} moved");
    }
    for id in [30, 31] {
        let pos = diagram.table(id).unwrap().pos;
        assert!(pos.x >= 500.0, "table {id} is not right of the bounds");
        assert!(pos.y >= 0.0);
    }
    let (a, b) = (rect(&diagram, &sizes, 30), rect(&diagram, &sizes, 31));
    assert!(a.origin.x + a.size.width < b.origin.x);
}

#[test]
fn layout_leaves_notes_where_they_are() {
    let mut diagram = sample();
    let note = DiagramNote {
        id: 99,
        text: "keep\nme".into(),
        pos: Point {
            x: -500.0,
            y: 777.0,
        },
        size: Size {
            width: 200.0,
            height: 100.0,
        },
    };
    diagram.notes.push(note.clone());
    let sizes = sizes(&diagram);
    let mut without = sample();
    layout(&mut diagram, &sizes, &LayoutOptions::default());
    layout(&mut without, &sizes, &LayoutOptions::default());
    assert_eq!(diagram.notes, vec![note]);
    // The tables are laid out exactly as without the note.
    assert_eq!(positions(&diagram), positions(&without));
}
