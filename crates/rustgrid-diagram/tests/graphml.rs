use std::collections::BTreeSet;

use rustgrid_diagram::graphml::{self, MAX_FILE_BYTES, ReadWarning};
use rustgrid_diagram::{
    Cardinality, Diagram, DiagramColumn, DiagramNote, DiagramTable, Endpoint, Error, Origin, Point,
    Relation, Routes, Size,
};

fn column(name: &str, data_type: &str, primary_key: bool, not_null: bool) -> DiagramColumn {
    DiagramColumn {
        name: name.into(),
        data_type: data_type.into(),
        primary_key,
        not_null,
        hidden: false,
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
fn a_hidden_column_survives_the_round_trip() {
    let mut diagram = sample(Origin::Free);
    diagram.tables[0].columns[1].hidden = true;
    let text = rustgrid_diagram::graphml::write(&diagram, None);
    let back = rustgrid_diagram::graphml::read(&text)
        .expect("reads")
        .diagram;
    assert!(back.tables[0].columns[1].hidden);
    assert!(!back.tables[0].columns[0].hidden);
    assert_eq!(
        back.tables[0].shown_count(),
        diagram.tables[0].columns.len() - 1
    );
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

    // The yEd note reads as a note, keeping its lines (a tab becomes a space).
    assert_eq!(diagram.tables.len(), 2);
    assert_eq!(diagram.notes.len(), 1);
    let note = &diagram.notes[0];
    assert_eq!(
        note.text,
        "Open questions:\n- Who approves a step?\n - Reminder cadence\n\nExport to the API"
    );
    assert_eq!(note.pos, Point { x: 700.0, y: 60.0 });
    assert_eq!(
        note.size,
        Size {
            width: 220.0,
            height: 140.0
        }
    );

    assert_eq!(diagram.relations.len(), 1);
    assert_eq!(diagram.relations[0].from.table, step.id);
    assert_eq!(diagram.relations[0].to.table, process.id);
}

fn with_notes() -> Diagram {
    let mut diagram = sample(Origin::Free);
    diagram.notes = vec![
        DiagramNote {
            id: 7,
            text: "First line & <more>\n  indented\n\nafter a blank line".into(),
            pos: Point { x: -20.5, y: 300.0 },
            size: Size {
                width: 240.0,
                height: 120.5,
            },
        },
        DiagramNote {
            id: 8,
            text: String::new(),
            pos: Point { x: 0.0, y: 0.0 },
            size: Size {
                width: 200.0,
                height: 100.0,
            },
        },
    ];
    diagram
}

#[test]
fn notes_round_trip_with_their_multi_line_text() {
    let diagram = with_notes();
    let xml = graphml::write(&diagram, None);
    let read = graphml::read(&xml).unwrap();
    assert!(read.warnings.is_empty());
    assert_eq!(read.diagram, diagram);
    assert_eq!(read.diagram.notes[0].text, diagram.notes[0].text);
}

#[test]
fn notes_are_written_as_yed_uml_notes() {
    let xml = graphml::write(&with_notes(), None);
    assert_eq!(xml.matches("<y:UMLNoteNode>").count(), 2);
    assert!(xml.contains("<data key=\"rg.node.kind\">note</data>"));
    assert!(xml.contains("First line &amp; &lt;more&gt;\n  indented"));
    // Tables stay entity boxes.
    assert_eq!(
        xml.matches("configuration=\"com.yworks.entityRelationship.big_entity\"")
            .count(),
        3
    );

    // Without the RustGrid note keys (another tool re-saved the file), the yEd note still reads
    // as a note, with its label text.
    let stripped = xml
        .replace("rg.node.", "other.node.")
        .replace("rg.note.", "other.note.");
    let read = graphml::read(&stripped).unwrap();
    assert_eq!(read.diagram.notes[0].text, with_notes().notes[0].text);
    assert_eq!(read.diagram.notes.len(), 2);
    assert_eq!(read.diagram.tables.len(), 3);
    assert_eq!(read.diagram.notes[1].size.width, 200.0);
}

const NOTE_EDGE: &str = r#"<?xml version="1.0"?>
<graphml xmlns="http://graphml.graphdrawing.org/xmlns" xmlns:y="http://www.yworks.com/xml/graphml">
  <key for="node" id="d6" yfiles.type="nodegraphics"/>
  <graph id="G" edgedefault="directed">
    <node id="a"><data key="d6"><y:GenericNode configuration="com.yworks.entityRelationship.big_entity">
      <y:Geometry height="60" width="100" x="0" y="0"/>
      <y:NodeLabel configuration="com.yworks.entityRelationship.label.name">alpha</y:NodeLabel>
    </y:GenericNode></data></node>
    <node id="b"><data key="d6"><y:UMLNoteNode>
      <y:Geometry height="50" width="90" x="300" y="0"/>
      <y:NodeLabel xml:space="preserve">remember
this</y:NodeLabel>
    </y:UMLNoteNode></data></node>
    <edge id="e1" source="a" target="b"/>
  </graph>
</graphml>"#;

#[test]
fn edges_touching_a_note_are_dropped_with_a_warning() {
    let read = graphml::read(NOTE_EDGE).unwrap();
    assert_eq!(read.diagram.tables.len(), 1);
    assert_eq!(read.diagram.notes.len(), 1);
    assert_eq!(read.diagram.notes[0].text, "remember\nthis");
    assert!(read.diagram.relations.is_empty());
    assert_eq!(
        read.warnings,
        vec![ReadWarning::NoteEdge { edge: "e1".into() }]
    );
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
        "{} tables, {} notes, {} columns, {} relations, {} warnings",
        read.diagram.tables.len(),
        read.diagram.notes.len(),
        columns,
        read.diagram.relations.len(),
        read.warnings.len()
    );
    // Optional expectations for the sample, so the file's contents never enter the repository.
    let expect = |name: &str, actual: usize| {
        if let Some(expected) = std::env::var(name)
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
        {
            assert_eq!(actual, expected, "{name}");
        }
    };
    expect("RUSTGRID_YED_SAMPLE_TABLES", read.diagram.tables.len());
    expect("RUSTGRID_YED_SAMPLE_NOTES", read.diagram.notes.len());
    expect(
        "RUSTGRID_YED_SAMPLE_RELATIONS",
        read.diagram.relations.len(),
    );
    // A round trip keeps every note's text.
    let again = graphml::read(&graphml::write(&read.diagram, None)).unwrap();
    assert_eq!(again.diagram.notes, read.diagram.notes);
    for note in &read.diagram.notes {
        eprintln!("note: {} line(s)", note.text.lines().count());
    }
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
