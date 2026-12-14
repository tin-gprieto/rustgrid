//! T4: orthogonal, obstacle-avoiding routing.

use std::collections::HashMap;
use std::time::Instant;

use rustgrid_diagram::{
    Diagram, DiagramColumn, DiagramNote, DiagramTable, Endpoint, LayoutOptions, Origin, Point,
    Relation, RouteOptions, Routes, Size, layout, route_all, straight,
};

const EPS: f32 = 0.01;

fn table(id: u64, x: f32, y: f32, columns: usize) -> DiagramTable {
    DiagramTable {
        id,
        name: format!("t{id}"),
        columns: (0..columns)
            .map(|i| DiagramColumn {
                name: format!("c{i}"),
                data_type: "int".into(),
                primary_key: i == 0,
                not_null: true,
                hidden: false,
            })
            .collect(),
        pos: Point { x, y },
        ..DiagramTable::default()
    }
}

fn relation(id: u64, from: (u64, &str), to: (u64, &str)) -> Relation {
    Relation {
        id,
        from: Endpoint {
            table: from.0,
            columns: vec![from.1.into()],
        },
        to: Endpoint {
            table: to.0,
            columns: vec![to.1.into()],
        },
        ..Relation::default()
    }
}

fn sizes(diagram: &Diagram, options: &RouteOptions) -> HashMap<u64, Size> {
    diagram
        .tables
        .iter()
        .map(|t| {
            let size = Size {
                width: 120.0,
                height: options.header_height + options.row_height * t.columns.len() as f32,
            };
            (t.id, size)
        })
        .collect()
}

/// Whether a segment runs through the open interior of a table box inflated by `margin`.
fn crosses(a: Point, b: Point, pos: Point, size: Size, margin: f32) -> bool {
    let (left, right) = (pos.x - margin, pos.x + size.width + margin);
    let (top, bottom) = (pos.y - margin, pos.y + size.height + margin);
    let (x1, x2) = (a.x.min(b.x), a.x.max(b.x));
    let (y1, y2) = (a.y.min(b.y), a.y.max(b.y));
    let inside_x = left + EPS < x1 && x2 < right - EPS;
    let inside_y = top + EPS < y1 && y2 < bottom - EPS;
    let spans_x = x1.max(left) < x2.min(right) - EPS;
    let spans_y = y1.max(top) < y2.min(bottom) - EPS;
    // A vertical segment inside the box's columns, or a horizontal one inside its rows.
    inside_x && spans_y || inside_y && spans_x
}

fn assert_valid(diagram: &Diagram, sizes: &HashMap<u64, Size>, routes: &Routes, margin: f32) {
    for relation in &diagram.relations {
        let route = &routes[&relation.id];
        assert!(route.len() >= 2, "relation {} has no route", relation.id);
        for pair in route.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            assert!(
                (a.x - b.x).abs() < EPS || (a.y - b.y).abs() < EPS,
                "relation {} has a diagonal segment {a:?} -> {b:?}",
                relation.id
            );
            for table in &diagram.tables {
                if table.id == relation.from.table || table.id == relation.to.table {
                    continue;
                }
                assert!(
                    !crosses(a, b, table.pos, sizes[&table.id], margin),
                    "relation {} crosses table {} with {a:?} -> {b:?}",
                    relation.id,
                    table.id
                );
            }
        }
    }
}

/// Collinear segments of two routes that overlap over a positive length.
fn shared_segments(a: &[Point], b: &[Point]) -> usize {
    let mut shared = 0;
    for sa in a.windows(2) {
        for sb in b.windows(2) {
            let vertical = |s: &[Point]| (s[0].x - s[1].x).abs() < EPS;
            let horizontal = |s: &[Point]| (s[0].y - s[1].y).abs() < EPS;
            let overlap = |a1: f32, a2: f32, b1: f32, b2: f32| {
                a1.min(a2).max(b1.min(b2)) < a1.max(a2).min(b1.max(b2)) - EPS
            };
            if vertical(sa)
                && vertical(sb)
                && (sa[0].x - sb[0].x).abs() < EPS
                && overlap(sa[0].y, sa[1].y, sb[0].y, sb[1].y)
                || horizontal(sa)
                    && horizontal(sb)
                    && (sa[0].y - sb[0].y).abs() < EPS
                    && overlap(sa[0].x, sa[1].x, sb[0].x, sb[1].x)
            {
                shared += 1;
            }
        }
    }
    shared
}

/// A source on the left, a target on the right and a tall wall between them.
fn walled() -> Diagram {
    let mut diagram = Diagram::new("d", Origin::Free);
    diagram.tables = vec![
        table(1, 0.0, 0.0, 6),
        table(2, 600.0, 40.0, 4),
        table(3, 280.0, -150.0, 20),
    ];
    diagram.relations = vec![relation(10, (1, "c2"), (2, "c0"))];
    diagram
}

#[test]
fn routes_avoid_notes() {
    let options = RouteOptions::default();
    let mut diagram = walled();
    // The wall is a note instead of a table: the edge still goes around it.
    let wall = diagram.tables.pop().unwrap();
    let wall_size = Size {
        width: 120.0,
        height: options.header_height + options.row_height * 20.0,
    };
    diagram.notes.push(DiagramNote {
        id: 3,
        text: "wall".into(),
        pos: wall.pos,
        size: wall_size,
    });
    let sizes = sizes(&diagram, &options);
    let routes = route_all(&diagram, &sizes, &options);
    let route = &routes[&10];
    assert!(route.len() > 2, "the route bends around the note");
    for pair in route.windows(2) {
        assert!(
            !crosses(pair[0], pair[1], wall.pos, wall_size, options.margin),
            "the route crosses the note with {:?} -> {:?}",
            pair[0],
            pair[1]
        );
    }
}

#[test]
fn routes_are_orthogonal_and_avoid_boxes() {
    let options = RouteOptions::default();
    let diagram = walled();
    let sizes = sizes(&diagram, &options);
    let routes = route_all(&diagram, &sizes, &options);
    assert_valid(&diagram, &sizes, &routes, options.margin);
    assert!(routes[&10].len() > 4, "the wall forces a detour");
}

#[test]
fn ports_sit_on_the_column_rows() {
    let options = RouteOptions::default();
    let diagram = walled();
    let sizes = sizes(&diagram, &options);
    let route = &route_all(&diagram, &sizes, &options)[&10];
    let row = |index: f32| options.header_height + options.row_height * (index + 0.5);
    // `c2` on the source's right side, `c0` on the target's left side.
    assert_eq!(
        route[0],
        Point {
            x: 120.0,
            y: row(2.0)
        }
    );
    assert_eq!(
        *route.last().unwrap(),
        Point {
            x: 600.0,
            y: 40.0 + row(0.0)
        }
    );
    assert_eq!(
        straight(&diagram, &sizes, &options, &diagram.relations[0]),
        Some(vec![route[0], *route.last().unwrap()])
    );
}

#[test]
fn laid_out_graph_routes_cleanly() {
    let options = RouteOptions::default();
    let mut diagram = Diagram::new("d", Origin::Free);
    diagram.tables = (1..=12)
        .map(|id| table(id, 0.0, 0.0, 3 + id as usize % 4))
        .collect();
    diagram.relations = (2..=12)
        .map(|id| relation(100 + id, (id, "c1"), (id / 2, "c0")))
        .chain([relation(200, (12, "c2"), (3, "c0"))])
        .collect();
    let sizes = sizes(&diagram, &options);
    layout(&mut diagram, &sizes, &LayoutOptions::default());
    let routes = route_all(&diagram, &sizes, &options);
    assert_valid(&diagram, &sizes, &routes, options.margin);
    assert_eq!(
        routes,
        route_all(&diagram, &sizes, &options),
        "deterministic"
    );
}

#[test]
fn blocked_route_falls_back_to_a_single_bend() {
    let options = RouteOptions::default();
    let mut diagram = Diagram::new("d", Origin::Free);
    // The wall sits 2 px left of the target, so the target's port stub is inside it.
    diagram.tables = vec![
        table(1, 0.0, 0.0, 3),
        table(2, 600.0, 0.0, 3),
        table(3, 478.0, -300.0, 40),
    ];
    diagram.relations = vec![relation(10, (1, "c1"), (2, "c2"))];
    let sizes = sizes(&diagram, &options);
    let routes = route_all(&diagram, &sizes, &options);
    let from = Point { x: 120.0, y: 57.0 };
    let to = Point { x: 600.0, y: 75.0 };
    assert_eq!(routes[&10], vec![from, Point { x: to.x, y: from.y }, to]);
}

#[test]
fn parallel_edges_are_offset() {
    let options = RouteOptions::default();
    let mut diagram = walled();
    diagram.relations = vec![
        relation(10, (1, "c2"), (2, "c0")),
        relation(11, (1, "c3"), (2, "c1")),
        relation(12, (1, "c4"), (2, "c2")),
    ];
    let sizes = sizes(&diagram, &options);
    let routes = route_all(&diagram, &sizes, &options);
    assert_valid(&diagram, &sizes, &routes, options.margin);
    let ids = [10, 11, 12];
    for (i, a) in ids.iter().enumerate() {
        for b in &ids[i + 1..] {
            assert_eq!(
                shared_segments(&routes[a], &routes[b]),
                0,
                "{a} and {b} share a segment: {:?} / {:?}",
                routes[a],
                routes[b]
            );
        }
    }
}

/// 200 tables with ~250 relationships lay out and route in under a second (release build).
#[test]
#[ignore = "timing check; run with `cargo test --release -- --ignored`"]
fn two_hundred_tables_in_under_a_second() {
    let options = RouteOptions::default();
    let mut diagram = Diagram::new("d", Origin::Free);
    diagram.tables = (1..=200)
        .map(|id| table(id, 0.0, 0.0, 4 + (id as usize * 7) % 9))
        .collect();
    let mut next = 1000;
    for id in 2..=200u64 {
        let parent = 1 + (id * 37) % (id - 1);
        diagram
            .relations
            .push(relation(next, (id, "c1"), (parent, "c0")));
        next += 1;
        if id % 4 == 0 {
            let other = 1 + (id * 13) % 200;
            diagram
                .relations
                .push(relation(next, (id, "c2"), (other, "c0")));
            next += 1;
        }
    }
    let sizes = sizes(&diagram, &options);
    let started = Instant::now();
    layout(&mut diagram, &sizes, &LayoutOptions::default());
    let routes = route_all(&diagram, &sizes, &options);
    let elapsed = started.elapsed();
    eprintln!(
        "200 tables / {} relations: {elapsed:?}",
        diagram.relations.len()
    );
    assert_eq!(routes.len(), diagram.relations.len());
    assert!(elapsed.as_secs_f32() < 1.0, "took {elapsed:?}");
}

/// Asserts a same-column self reference loops out and back instead of collapsing to a point.
fn assert_self_loop(route: &[Point]) {
    let mut distinct: Vec<Point> = Vec::new();
    for p in route {
        if !distinct
            .iter()
            .any(|q| (q.x - p.x).abs() < EPS && (q.y - p.y).abs() < EPS)
        {
            distinct.push(*p);
        }
    }
    assert!(distinct.len() >= 3, "self loop collapsed: {route:?}");
    for pair in route.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        assert!(
            (a.x - b.x).abs() < EPS || (a.y - b.y).abs() < EPS,
            "diagonal segment {a:?} -> {b:?}"
        );
    }
    let (first, last) = (route[0], route[route.len() - 1]);
    assert!(
        (first.x - last.x).abs() > EPS || (first.y - last.y).abs() > EPS,
        "self loop ends coincide: {route:?}"
    );
}

#[test]
fn same_column_self_reference_is_a_visible_loop() {
    let options = RouteOptions::default();
    let mut diagram = Diagram::new("d", Origin::Free);
    diagram.tables = vec![table(1, 0.0, 0.0, 3), table(2, 400.0, 0.0, 3)];
    // One loop on a middle row, one on the last row (which must turn upwards).
    diagram.relations = vec![
        relation(10, (1, "c1"), (1, "c1")),
        relation(11, (2, "c2"), (2, "c2")),
    ];
    let sizes = sizes(&diagram, &options);
    let routes = route_all(&diagram, &sizes, &options);
    assert_valid(&diagram, &sizes, &routes, options.margin);
    for id in [10, 11] {
        assert_self_loop(&routes[&id]);
        let route = straight(
            &diagram,
            &sizes,
            &options,
            &diagram.relations[(id - 10) as usize],
        )
        .unwrap();
        assert_self_loop(&route);
    }
    // Both ends stay on the box's side, within the box's rows.
    for (id, table) in [(10u64, 0usize), (11, 1)] {
        let t = &diagram.tables[table];
        let size = sizes[&t.id];
        let route = &routes[&id];
        for p in [route[0], route[route.len() - 1]] {
            assert!((p.x - (t.pos.x + size.width)).abs() < EPS, "{route:?}");
            assert!(p.y > t.pos.y && p.y < t.pos.y + size.height, "{route:?}");
        }
    }
}

#[test]
fn stacked_tables_are_joined_through_the_facing_top_and_bottom_sides() {
    let options = RouteOptions::default();
    let mut diagram = Diagram::new("d", Origin::Free);
    diagram.tables = vec![table(1, 0.0, 0.0, 3), table(2, 20.0, 300.0, 3)];
    diagram.relations = vec![relation(10, (2, "c1"), (1, "c0"))];
    let sizes = sizes(&diagram, &options);
    let routes = route_all(&diagram, &sizes, &options);
    assert_valid(&diagram, &sizes, &routes, options.margin);
    let route = &routes[&10];
    // From the top of the lower table (id 2) to the bottom of the upper one (id 1).
    let first = route[0];
    let last = *route.last().unwrap();
    assert!(
        (first.y - 300.0).abs() < EPS,
        "starts on the top side: {first:?}"
    );
    let upper_bottom = sizes[&1].height;
    assert!(
        (last.y - upper_bottom).abs() < EPS,
        "ends on the bottom side: {last:?}"
    );
    // Both end segments run vertically.
    assert!((route[0].x - route[1].x).abs() < EPS);
    assert!((route[route.len() - 1].x - route[route.len() - 2].x).abs() < EPS);
}

#[test]
fn ports_sharing_a_side_are_spread_along_it() {
    let options = RouteOptions::default();
    let mut diagram = Diagram::new("d", Origin::Free);
    diagram.tables = vec![
        table(1, 0.0, 0.0, 3),
        table(2, 0.0, 300.0, 3),
        table(3, 300.0, 300.0, 3),
    ];
    diagram.relations = vec![
        relation(10, (2, "c1"), (1, "c0")),
        relation(11, (3, "c1"), (1, "c0")),
    ];
    let sizes = sizes(&diagram, &options);
    let routes = route_all(&diagram, &sizes, &options);
    assert_valid(&diagram, &sizes, &routes, options.margin);
    let a = *routes[&10].last().unwrap();
    let b = *routes[&11].last().unwrap();
    assert!(
        (a.x - b.x).abs() > 1.0,
        "ports must not coincide: {a:?} {b:?}"
    );
    for port in [a, b] {
        assert!(
            port.x > 0.0 && port.x < sizes[&1].width,
            "inside the side: {port:?}"
        );
    }
}
