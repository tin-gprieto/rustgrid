//! T6: SVG rendering.

use std::collections::{HashMap, HashSet};

use quick_xml::Reader;
use quick_xml::events::Event;
use rustgrid_diagram::{
    Cardinality, Diagram, DiagramColumn, DiagramNote, DiagramTable, Endpoint, Origin, Point,
    Relation, RouteOptions, Size, SvgStyle, route_all, to_svg,
};

fn column(name: &str, data_type: &str, primary_key: bool) -> DiagramColumn {
    DiagramColumn {
        name: name.into(),
        data_type: data_type.into(),
        primary_key,
        not_null: primary_key,
        hidden: false,
    }
}

fn sample() -> Diagram {
    let mut diagram = Diagram::new("d", Origin::Free);
    diagram.tables = vec![
        DiagramTable {
            id: 1,
            name: "customers".into(),
            schema: Some("sales".into()),
            columns: vec![
                column("id", "integer", true),
                column("name & <title>", "varchar(80)", false),
            ],
            pos: Point { x: 0.0, y: 0.0 },
        },
        DiagramTable {
            id: 2,
            name: "orders".into(),
            schema: None,
            columns: vec![
                column("id", "bigint", true),
                column("customer_id", "integer", false),
            ],
            pos: Point { x: 300.0, y: 20.0 },
        },
        DiagramTable {
            id: 3,
            name: "notes".into(),
            schema: None,
            columns: vec![column("order_id", "bigint", false)],
            pos: Point { x: 600.0, y: 0.0 },
        },
    ];
    let relation = |id, from: (u64, &str), to: (u64, &str), cardinality| Relation {
        id,
        from: Endpoint {
            table: from.0,
            columns: vec![from.1.into()],
        },
        to: Endpoint {
            table: to.0,
            columns: vec![to.1.into()],
        },
        cardinality,
        name: String::new(),
    };
    diagram.relations = vec![
        relation(10, (2, "customer_id"), (1, "id"), Cardinality::OneToMany),
        relation(11, (3, "order_id"), (2, "id"), Cardinality::OneToOne),
    ];
    diagram.notes = vec![DiagramNote {
        id: 20,
        text: "Remember & <check>\n  second line\n\nfourth".into(),
        pos: Point { x: 0.0, y: 300.0 },
        size: Size {
            width: 200.0,
            height: 100.0,
        },
    }];
    diagram
}

#[derive(Default)]
struct Parsed {
    table_rects: usize,
    note_rects: usize,
    /// The texts of class `note-text`, in order.
    note_texts: Vec<String>,
    rects: usize,
    relation_lines: usize,
    texts: Vec<String>,
}

fn parse(svg: &str) -> Parsed {
    let mut reader = Reader::from_str(svg);
    let mut parsed = Parsed::default();
    let mut in_text = false;
    let mut note_text = false;
    loop {
        match reader.read_event().expect("the SVG parses") {
            Event::Start(e) | Event::Empty(e) => {
                let class = e
                    .try_get_attribute("class")
                    .unwrap()
                    .map(|a| String::from_utf8(a.value.to_vec()).unwrap());
                match e.name().as_ref() {
                    b"rect" => {
                        parsed.rects += 1;
                        if class.as_deref() == Some("table") {
                            parsed.table_rects += 1;
                        }
                        if class.as_deref() == Some("note") {
                            parsed.note_rects += 1;
                        }
                    }
                    b"polyline" if class.as_deref() == Some("relation") => {
                        parsed.relation_lines += 1;
                    }
                    b"text" => {
                        in_text = true;
                        parsed.texts.push(String::new());
                        note_text = class.as_deref() == Some("note-text");
                    }
                    _ => {}
                }
            }
            Event::Text(t) if in_text => {
                let text = t.decode().unwrap();
                parsed.texts.last_mut().unwrap().push_str(&text);
            }
            Event::GeneralRef(r) if in_text => {
                let entity = r.decode().unwrap();
                let resolved = quick_xml::escape::resolve_predefined_entity(&entity).unwrap();
                parsed.texts.last_mut().unwrap().push_str(resolved);
            }
            Event::End(e) if e.name().as_ref() == b"text" => {
                in_text = false;
                if note_text {
                    let text = parsed.texts.last().unwrap().clone();
                    parsed.note_texts.push(text);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    parsed
}

fn render(only: Option<&HashSet<u64>>, style: &SvgStyle) -> String {
    let diagram = sample();
    let options = RouteOptions {
        header_height: style.header_height,
        row_height: style.row_height,
        ..RouteOptions::default()
    };
    let sizes: HashMap<u64, Size> = diagram
        .tables
        .iter()
        .map(|t| {
            let size = Size {
                width: 180.0,
                height: style.header_height + style.row_height * t.columns.len() as f32,
            };
            (t.id, size)
        })
        .collect();
    let routes = route_all(&diagram, &sizes, &options);
    to_svg(&diagram, &routes, &sizes, style, only)
}

#[test]
fn svg_has_tables_columns_and_relations() {
    let svg = render(None, &SvgStyle::default());
    assert!(svg.contains("xmlns=\"http://www.w3.org/2000/svg\""));
    let parsed = parse(&svg);
    assert_eq!(parsed.table_rects, 3);
    assert_eq!(parsed.relation_lines, 2);
    for text in [
        "sales.customers",
        "orders",
        "notes",
        "id",
        "name & <title>",
        "varchar(80)",
        "customer_id",
        "order_id",
        "PK",
    ] {
        assert!(
            parsed.texts.iter().any(|t| t == text),
            "missing text {text:?} in {:?}",
            parsed.texts
        );
    }
}

#[test]
fn svg_can_export_only_the_selection() {
    let only: HashSet<u64> = [1, 2].into_iter().collect();
    let parsed = parse(&render(Some(&only), &SvgStyle::default()));
    assert_eq!(parsed.table_rects, 2);
    assert_eq!(parsed.relation_lines, 1);
    assert!(!parsed.texts.iter().any(|t| t == "notes"));
    // A note is exported with the selection only when it is selected.
    assert!(!parsed.texts.iter().any(|t| t.contains("Remember")));
    let only: HashSet<u64> = [20].into_iter().collect();
    let parsed = parse(&render(Some(&only), &SvgStyle::default()));
    assert_eq!(parsed.table_rects, 0);
    assert_eq!(parsed.note_rects, 1);
    assert!(parsed.texts.iter().any(|t| t == "Remember & <check>"));
}

#[test]
fn svg_draws_notes_one_text_per_line() {
    let svg = render(None, &SvgStyle::default());
    let parsed = parse(&svg);
    assert_eq!(parsed.note_rects, 1);
    let lines: Vec<&str> = parsed.note_texts.iter().map(String::as_str).collect();
    assert_eq!(lines, ["Remember & <check>", "  second line", "fourth"]);
    assert!(svg.contains(&SvgStyle::default().colors.note_fill));
}

#[test]
fn transparent_background_draws_no_backdrop() {
    let opaque = parse(&render(None, &SvgStyle::default()));
    let style = SvgStyle {
        background: None,
        ..SvgStyle::default()
    };
    let transparent = parse(&render(None, &style));
    assert_eq!(opaque.rects, transparent.rects + 1);
}

#[test]
fn same_column_self_reference_draws_both_ends() {
    let mut diagram = Diagram::new("d", Origin::Free);
    diagram.tables = vec![DiagramTable {
        id: 1,
        name: "nodes".into(),
        schema: None,
        columns: vec![
            column("id", "integer", true),
            column("next", "integer", false),
        ],
        pos: Point { x: 0.0, y: 0.0 },
    }];
    diagram.relations = vec![Relation {
        id: 10,
        from: Endpoint {
            table: 1,
            columns: vec!["id".into()],
        },
        to: Endpoint {
            table: 1,
            columns: vec!["id".into()],
        },
        cardinality: Cardinality::ManyToMany,
        name: String::new(),
    }];
    let style = SvgStyle::default();
    let options = RouteOptions {
        header_height: style.header_height,
        row_height: style.row_height,
        ..RouteOptions::default()
    };
    let sizes: HashMap<u64, Size> = [(
        1,
        Size {
            width: 180.0,
            height: style.header_height + style.row_height * 2.0,
        },
    )]
    .into_iter()
    .collect();
    let routes = route_all(&diagram, &sizes, &options);
    let svg = to_svg(&diagram, &routes, &sizes, &style, None);
    let end = svg
        .split("class=\"end\"")
        .nth(1)
        .expect("the self reference draws its end markers");
    let d = end.split("d=\"").nth(1).unwrap().split('"').next().unwrap();
    // Two many-ends: three prongs each.
    assert_eq!(d.matches('M').count(), 6, "{d}");
}
