use std::collections::BTreeSet;

use rustgrid_diagram::graphml::{self, MAX_FILE_BYTES, ReadWarning};
use rustgrid_diagram::{
    Cardinality, Diagram, DiagramColumn, DiagramTable, Endpoint, Error, Origin, Point, Relation,
    Routes,
};

fn column(name: &str, data_type: &str, primary_key: bool, not_null: bool) -> DiagramColumn {
    DiagramColumn {
        name: name.into(),
        data_type: data_type.into(),
        primary_key,
        not_null,
    }
}

fn relation(
    id: u64,
    from: (u64, &[&str]),
    to: (u64, &[&str]),
    cardinality: Cardinality,
) -> Relation {
    let endpoint = |(table, columns): (u64, &[&str])| Endpoint {
        table,
        columns: columns.iter().map(|c| c.to_string()).collect(),
    };
    Relation {
        id,
        from: endpoint(from),
        to: endpoint(to),
        cardinality,
        name: format!("fk_{id}"),
    }
}

fn sample(origin: Origin) -> Diagram {
    let mut diagram = Diagram::new("Sales <model> & \"more\"", origin);
    diagram.tables = vec![
        DiagramTable {
            id: 1,
            name: "customers".into(),
            schema: Some("sales".into()),
            columns: vec![
                column("id", "integer", true, true),
                column("region", "int", true, true),
                column("na me", "varchar(80)", false, false),
                column("spaced \\ name", "text <&>", false, true),
            ],
            pos: Point { x: 12.25, y: -40.5 },
        },
        DiagramTable {
            id: 2,
            name: "orders".into(),
            schema: None,
            columns: vec![
                column("id", "bigint", true, true),
                column("customer_id", "integer", false, true),
                column("customer_region", "int", false, true),
            ],
            pos: Point {
                x: 300.123_46,
                y: 7.0,
            },
        },
        DiagramTable {
            id: 5,
            name: "tags".into(),
            schema: None,
            columns: Vec::new(),
            pos: Point { x: 0.0, y: 0.0 },
        },
    ];
    diagram.relations = vec![
        relation(
            3,
            (2, &["customer_id", "customer_region"]),
            (1, &["id", "region"]),
            Cardinality::OneToMany,
        ),
        relation(4, (2, &["id"]), (5, &["id"]), Cardinality::OneToOne),
        relation(9, (5, &[]), (1, &[]), Cardinality::ManyToMany),
    ];
    diagram
}

#[test]
fn free_diagram_round_trips_without_loss() {
    let diagram = sample(Origin::Free);
    let xml = graphml::write(&diagram, None);
    let read = graphml::read(&xml).expect("own output re-parses");
    assert_eq!(read.diagram, diagram);
    assert!(read.warnings.is_empty());
    assert!(!read.needs_layout);
}

#[test]
fn database_origin_round_trips_and_carries_no_credentials() {
    let diagram = sample(Origin::Database {
        profile_id: "profile-42".into(),
        database: "shop".into(),
        schema: Some("sales".into()),
    });
    let xml = graphml::write(&diagram, None);
    let read = graphml::read(&xml).unwrap();
    assert_eq!(read.diagram, diagram);

    let lower = xml.to_lowercase();
    for word in ["password", "host", "user", "port="] {
        assert!(!lower.contains(word), "{word} must not appear in the file");
    }
    let origin_keys: BTreeSet<&str> = xml
        .split("id=\"rg.origin.")
        .skip(1)
        .map(|rest| &rest[..rest.find('"').unwrap()])
        .collect();
    assert_eq!(
        origin_keys,
        BTreeSet::from(["database", "kind", "profile_id", "schema"])
    );

    let without_schema = sample(Origin::Database {
        profile_id: "p".into(),
        database: "db".into(),
        schema: None,
    });
    let read = graphml::read(&graphml::write(&without_schema, None)).unwrap();
    assert_eq!(read.diagram, without_schema);
}

#[test]
fn output_declares_yfiles_namespaces_and_graphics() {
    let xml = graphml::write(&sample(Origin::Free), None);
    assert!(xml.contains("xmlns=\"http://graphml.graphdrawing.org/xmlns\""));
    assert!(xml.contains("xmlns:y=\"http://www.yworks.com/xml/graphml\""));
    assert!(xml.contains("xmlns:yed=\"http://www.yworks.com/xml/yed/3\""));
    assert!(xml.contains("yfiles.type=\"nodegraphics\""));
    assert!(xml.contains("yfiles.type=\"edgegraphics\""));
    assert_eq!(
        xml.matches("configuration=\"com.yworks.entityRelationship.big_entity\"")
            .count(),
        3
    );
    assert!(xml.contains("configuration=\"com.yworks.entityRelationship.label.name\""));
    assert!(xml.contains("configuration=\"com.yworks.entityRelationship.label.attributes\""));
    assert!(xml.contains("id: integer [PK]"));
    assert!(xml.contains("customer_id: integer"));
    assert_eq!(xml.matches("<y:PolyLineEdge>").count(), 3);
    assert!(xml.contains("<y:Arrows source=\"crows_foot_many\" target=\"crows_foot_one\"/>"));
    assert!(xml.contains("<y:Arrows source=\"crows_foot_one\" target=\"crows_foot_one\"/>"));
    assert!(xml.contains("<y:Arrows source=\"crows_foot_many\" target=\"crows_foot_many\"/>"));
    assert!(!xml.contains("<y:Point"));
}

#[test]
fn routes_become_path_points() {
    let diagram = sample(Origin::Free);
    let mut routes = Routes::new();
    routes.insert(
        3,
        vec![
            Point { x: 300.0, y: 30.0 },
            Point { x: 200.0, y: 30.0 },
            Point { x: 200.0, y: -10.0 },
            Point { x: 120.0, y: -10.0 },
        ],
    );
    let xml = graphml::write(&diagram, Some(&routes));
    // The first and last route points are the ports (`sx`/`sy`, `tx`/`ty`); the rest are bends.
    assert_eq!(xml.matches("<y:Point ").count(), 2);
    assert!(xml.contains("<y:Point x=\"200\" y=\"30\"/>"));
    assert!(xml.contains("<y:Point x=\"200\" y=\"-10\"/>"));
    // Routes are derived data: the model still round-trips.
    assert_eq!(graphml::read(&xml).unwrap().diagram, diagram);
}

#[test]
fn yed_file_reads_through_the_label_fallback() {
    let read = graphml::read(include_str!("fixtures/yed_entity.graphml")).unwrap();
    assert!(read.warnings.is_empty());
    assert!(!read.needs_layout);
    let diagram = read.diagram;
    assert_eq!(diagram.origin, Origin::Free);
    assert_eq!(diagram.tables.len(), 2);

    let customers = &diagram.tables[0];
    assert_eq!(customers.name, "customers");
    assert_eq!(customers.schema, None);
    assert_eq!(customers.pos, Point { x: 120.5, y: 80.0 });
    assert_eq!(
        customers.columns,
        vec![
            column("id", "integer", true, false),
            column("name", "varchar(80)", false, false),
            column("email", "varchar(255)", false, false),
        ]
    );

    let orders = &diagram.tables[1];
    assert_eq!(orders.name, "orders");
    assert_eq!(
        orders.pos,
        Point {
            x: 420.0,
            y: 260.25
        }
    );
    assert_eq!(
        orders.columns,
        vec![
            column("id", "bigint", true, false),
            column("customer_id", "integer", false, false),
            column("total", "decimal(10,2)", false, false),
        ]
    );

    assert_eq!(diagram.relations.len(), 1);
    let fk = &diagram.relations[0];
    assert_eq!(fk.from.table, orders.id);
    assert_eq!(fk.to.table, customers.id);
    assert_eq!(fk.cardinality, Cardinality::OneToMany);

    // Ids are unique across tables and relations.
    let ids: BTreeSet<u64> = [customers.id, orders.id, fk.id].into();
    assert_eq!(ids.len(), 3);
}

const NO_GEOMETRY: &str = r#"<?xml version="1.0"?>
<graphml xmlns="http://graphml.graphdrawing.org/xmlns" xmlns:y="http://www.yworks.com/xml/graphml">
  <key for="node" id="d6" yfiles.type="nodegraphics"/>
  <graph id="G" edgedefault="directed">
    <node id="a"><data key="d6"><y:GenericNode configuration="com.yworks.entityRelationship.big_entity">
      <y:NodeLabel configuration="com.yworks.entityRelationship.label.name">alpha</y:NodeLabel>
      <y:NodeLabel configuration="com.yworks.entityRelationship.label.attributes">x</y:NodeLabel>
    </y:GenericNode></data></node>
    <node id="b"><unknown-element foo="bar"><nested/></unknown-element></node>
    <edge id="e1" source="a" target="b"/>
    <edge id="e2" source="a" target="missing"/>
  </graph>
</graphml>"#;

#[test]
fn missing_positions_need_layout_and_dangling_edges_are_reported() {
    let read = graphml::read(NO_GEOMETRY).unwrap();
    assert!(read.needs_layout);
    assert_eq!(read.diagram.tables.len(), 2);
    assert_eq!(read.diagram.tables[0].name, "alpha");
    assert_eq!(
        read.diagram.tables[0].columns,
        vec![column("x", "", false, false)]
    );
    // A node without any label keeps its GraphML id as its name.
    assert_eq!(read.diagram.tables[1].name, "b");
    assert_eq!(read.diagram.relations.len(), 1);
    assert_eq!(
        read.warnings,
        vec![ReadWarning::MissingEndpoint {
            edge: "e2".into(),
            source: "a".into(),
            target: "missing".into(),
        }]
    );
}

#[test]
fn malformed_input_reports_its_position() {
    let error = graphml::read("<graphml>\n  <graph>\n    <node id=\"n0\">\n  </graph>\n</graphml>")
        .unwrap_err();
    match error {
        Error::Xml { position, .. } => assert!(position > 0),
        other => panic!("expected an XML error, got {other:?}"),
    }
}

#[test]
fn deeply_nested_elements_are_refused() {
    let depth = 100_000;
    let input = format!(
        r#"<graphml xmlns="http://graphml.graphdrawing.org/xmlns"><graph id="G"><node id="n0">{}{}</node></graph></graphml>"#,
        "<a>".repeat(depth),
        "</a>".repeat(depth),
    );
    assert!(matches!(graphml::read(&input), Err(Error::Xml { .. })));
}

#[test]
fn a_file_without_nodes_is_an_error() {
    let error = graphml::read(
        r#"<graphml xmlns="http://graphml.graphdrawing.org/xmlns"><graph id="G"/></graphml>"#,
    )
    .unwrap_err();
    assert!(matches!(error, Error::NoTables));
}

#[test]
fn files_over_the_limit_are_refused() {
    assert_eq!(MAX_FILE_BYTES, 20 * 1024 * 1024);
    assert!(graphml::check_file_size(MAX_FILE_BYTES).is_ok());
    assert!(matches!(
        graphml::check_file_size(MAX_FILE_BYTES + 1),
        Err(Error::TooLarge { .. })
    ));
}

fn assert_single_line(diagram: &Diagram) {
    let clean = |text: &str| {
        !text.chars().any(char::is_control) && text.trim() == text && !text.contains("  ")
    };
    for table in &diagram.tables {
        assert!(clean(&table.name), "table name {:?}", table.name);
        for column in &table.columns {
            assert!(clean(&column.name), "column name {:?}", column.name);
            assert!(
                clean(&column.data_type),
                "column type {:?}",
                column.data_type
            );
        }
    }
}

#[test]
fn yed_sql_style_attribute_lines_parse_into_columns() {
    let read = graphml::read(include_str!("fixtures/yed_sql_attributes.graphml")).unwrap();
    assert!(read.warnings.is_empty());
    let diagram = read.diagram;
    assert_single_line(&diagram);

    let process = &diagram.tables[0];
    assert_eq!(process.name, "enrolment_process");
    assert_eq!(
        process.columns,
        vec![
            column("enrolment_process_id", "INT AI", true, true),
            column("title", "VARCHAR( 120 )", false, false),
            column("kind", "INT [ Open | Closed ]", false, false),
            column("is_active", "SMALL INT DEFAULT 1", false, true),
            column("owner_id", "bigint AI", false, true),
            column("summary", "varchar(200) NULL", false, false),
            column("REVIEW", "", false, false),
        ]
    );

    let step = &diagram.tables[1];
    assert_eq!(step.name, "enrolment_step");
    assert_eq!(
        step.columns,
        vec![
            column("enrolment_step_id", "AI", true, true),
            column(
                "enrolment_process_id",
                "INT ( enrolment_process )",
                false,
                true
            ),
            column("step_order", "int null", false, false),
            column("audit_ref", "PL", false, false),
        ]
    );

    // Until notes are modelled, a yEd note reads as a table whose name is one line.
    assert_eq!(diagram.tables.len(), 3);
    assert!(
        diagram.tables[2]
            .name
            .starts_with("Open questions: - Who approves")
    );

    assert_eq!(diagram.relations.len(), 1);
    assert_eq!(diagram.relations[0].from.table, step.id);
    assert_eq!(diagram.relations[0].to.table, process.id);
}

#[test]
fn control_characters_in_rustgrid_data_are_sanitised() {
    let mut diagram = sample(Origin::Free);
    diagram.tables[0].name = "multi\nline\r\n  name ".into();
    diagram.tables[0].columns[0].name = "\tid\r".into();
    diagram.tables[0].columns[0].data_type = "big\nint".into();
    let read = graphml::read(&graphml::write(&diagram, None)).unwrap();
    assert_single_line(&read.diagram);
    let table = &read.diagram.tables[0];
    assert_eq!(table.name, "multi line name");
    assert_eq!(table.columns[0].name, "id");
    assert_eq!(table.columns[0].data_type, "big int");
}

/// Reads a real yEd file named by `RUSTGRID_YED_SAMPLE` (not part of the repository).
#[test]
#[ignore]
fn yed_sample_from_env_reads_cleanly() {
    let Ok(path) = std::env::var("RUSTGRID_YED_SAMPLE") else {
        eprintln!("RUSTGRID_YED_SAMPLE is not set; skipping");
        return;
    };
    let text = std::fs::read_to_string(&path).unwrap();
    let read = graphml::read(&text).unwrap();
    assert_single_line(&read.diagram);
    assert!(!read.diagram.relations.is_empty());
    let columns: usize = read.diagram.tables.iter().map(|t| t.columns.len()).sum();
    eprintln!(
        "{} tables, {} columns, {} relations, {} warnings",
        read.diagram.tables.len(),
        columns,
        read.diagram.relations.len(),
        read.warnings.len()
    );
    for table in &read.diagram.tables {
        eprintln!("table {:?}", table.name);
        for column in table.columns.iter().take(4) {
            eprintln!(
                "  {:?} {:?} pk={} nn={}",
                column.name, column.data_type, column.primary_key, column.not_null
            );
        }
    }
}
