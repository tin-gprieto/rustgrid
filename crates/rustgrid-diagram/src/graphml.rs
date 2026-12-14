//! GraphML files: a lossless RustGrid layer (`rg.*` keys) plus yFiles graphics, so yEd renders
//! the same file. Reading prefers the `rg.*` data and falls back to yEd's entity labels.

use std::collections::{HashMap, HashSet};
use std::io;

use quick_xml::events::{BytesDecl, BytesStart, BytesText, Event};
use quick_xml::{Reader, Writer, XmlVersion};

use crate::error::{Error, Result};
use crate::model::{
    Cardinality, DEFAULT_NOTE_SIZE, Diagram, DiagramColumn, DiagramNote, DiagramTable, Endpoint,
    Origin, Point, Relation, Size, clean_note_text,
};
use crate::route::Routes;

/// Files larger than this are refused before reading.
pub const MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;

const NS_GRAPHML: &str = "http://graphml.graphdrawing.org/xmlns";
const NS_XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";
const NS_Y: &str = "http://www.yworks.com/xml/graphml";
const NS_YED: &str = "http://www.yworks.com/xml/yed/3";
const SCHEMA_LOCATION: &str = "http://graphml.graphdrawing.org/xmlns \
     http://www.yworks.com/xml/schema/graphml/1.1/ygraphml.xsd";

const BIG_ENTITY: &str = "com.yworks.entityRelationship.big_entity";
const LABEL_NAME: &str = "com.yworks.entityRelationship.label.name";
const LABEL_ATTRIBUTES: &str = "com.yworks.entityRelationship.label.attributes";

const K_DIAGRAM_NAME: &str = "rg.diagram.name";
const K_ORIGIN_KIND: &str = "rg.origin.kind";
const K_ORIGIN_PROFILE: &str = "rg.origin.profile_id";
const K_ORIGIN_DATABASE: &str = "rg.origin.database";
const K_ORIGIN_SCHEMA: &str = "rg.origin.schema";
const K_TABLE_NAME: &str = "rg.table.name";
const K_TABLE_SCHEMA: &str = "rg.table.schema";
const K_TABLE_COLUMNS: &str = "rg.table.columns";
const K_TABLE_X: &str = "rg.table.x";
const K_TABLE_Y: &str = "rg.table.y";
const K_NODE_KIND: &str = "rg.node.kind";
const K_NOTE_TEXT: &str = "rg.note.text";
const K_NOTE_X: &str = "rg.note.x";
const K_NOTE_Y: &str = "rg.note.y";
const K_NOTE_WIDTH: &str = "rg.note.width";
const K_NOTE_HEIGHT: &str = "rg.note.height";
const K_RELATION_FROM: &str = "rg.relation.from_columns";
const K_RELATION_TO: &str = "rg.relation.to_columns";
const K_RELATION_CARDINALITY: &str = "rg.relation.cardinality";
const K_RELATION_NAME: &str = "rg.relation.name";
const K_NODE_GRAPHICS: &str = "yed.nodegraphics";
const K_EDGE_GRAPHICS: &str = "yed.edgegraphics";

/// The RustGrid keys: id (also its `attr.name`), domain and type.
const RG_KEYS: [(&str, &str, &str); 20] = [
    (K_DIAGRAM_NAME, "graph", "string"),
    (K_ORIGIN_KIND, "graph", "string"),
    (K_ORIGIN_PROFILE, "graph", "string"),
    (K_ORIGIN_DATABASE, "graph", "string"),
    (K_ORIGIN_SCHEMA, "graph", "string"),
    (K_TABLE_NAME, "node", "string"),
    (K_TABLE_SCHEMA, "node", "string"),
    (K_TABLE_COLUMNS, "node", "string"),
    (K_TABLE_X, "node", "double"),
    (K_TABLE_Y, "node", "double"),
    (K_NODE_KIND, "node", "string"),
    (K_NOTE_TEXT, "node", "string"),
    (K_NOTE_X, "node", "double"),
    (K_NOTE_Y, "node", "double"),
    (K_NOTE_WIDTH, "node", "double"),
    (K_NOTE_HEIGHT, "node", "double"),
    (K_RELATION_FROM, "edge", "string"),
    (K_RELATION_TO, "edge", "string"),
    (K_RELATION_CARDINALITY, "edge", "string"),
    (K_RELATION_NAME, "edge", "string"),
];

/// The box size written to `y:Geometry`, estimated from the text since the app measures the
/// real one. yEd re-sizes the box to its labels anyway.
const CHAR_WIDTH: f32 = 7.0;
const BOX_PADDING: f32 = 20.0;
const BOX_MIN_WIDTH: f32 = 80.0;
const HEADER_HEIGHT: f32 = 30.0;
const ROW_HEIGHT: f32 = 18.0;

/// Something the reader skipped that the user should hear about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadWarning {
    /// An edge whose source or target node is not in the file was dropped.
    MissingEndpoint {
        edge: String,
        source: String,
        target: String,
    },
    /// An edge to or from a note was dropped: notes never take part in relationships.
    NoteEdge { edge: String },
}

/// A diagram read from GraphML.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadResult {
    pub diagram: Diagram,
    pub warnings: Vec<ReadWarning>,
    /// Some table had no position in the file, so the diagram needs an auto-layout.
    pub needs_layout: bool,
}

/// Refuses a file of `size` bytes when it is over [`MAX_FILE_BYTES`]. The app checks this before
/// reading the file.
pub fn check_file_size(size: u64) -> Result<()> {
    if size > MAX_FILE_BYTES {
        return Err(Error::TooLarge {
            size,
            max: MAX_FILE_BYTES,
        });
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------------------------

/// Writes the diagram as GraphML. With `routes`, each routed relationship's polyline becomes its
/// `y:Path` (the first and last points are the ports, the rest are bends).
pub fn write(diagram: &Diagram, routes: Option<&Routes>) -> String {
    let mut writer = Writer::new_with_indent(Vec::new(), b' ', 2);
    write_document(&mut writer, diagram, routes).expect("writing to a Vec cannot fail");
    String::from_utf8(writer.into_inner()).expect("quick-xml writes UTF-8")
}

type XmlWriter = Writer<Vec<u8>>;

fn write_document(w: &mut XmlWriter, diagram: &Diagram, routes: Option<&Routes>) -> io::Result<()> {
    w.write_event(Event::Decl(BytesDecl::new(
        "1.0",
        Some("UTF-8"),
        Some("no"),
    )))?;
    let boxes: HashMap<u64, Size> = diagram
        .tables
        .iter()
        .map(|table| (table.id, estimated_size(table)))
        .collect();
    w.create_element("graphml")
        .with_attributes([
            ("xmlns", NS_GRAPHML),
            ("xmlns:xsi", NS_XSI),
            ("xmlns:y", NS_Y),
            ("xmlns:yed", NS_YED),
            ("xsi:schemaLocation", SCHEMA_LOCATION),
        ])
        .write_inner_content(|w| {
            for (id, domain, kind) in RG_KEYS {
                w.create_element("key")
                    .with_attributes([
                        ("attr.name", id),
                        ("attr.type", kind),
                        ("for", domain),
                        ("id", id),
                    ])
                    .write_empty()?;
            }
            w.create_element("key")
                .with_attributes([
                    ("for", "node"),
                    ("id", K_NODE_GRAPHICS),
                    ("yfiles.type", "nodegraphics"),
                ])
                .write_empty()?;
            w.create_element("key")
                .with_attributes([
                    ("for", "edge"),
                    ("id", K_EDGE_GRAPHICS),
                    ("yfiles.type", "edgegraphics"),
                ])
                .write_empty()?;
            w.create_element("graph")
                .with_attributes([("edgedefault", "directed"), ("id", "G")])
                .write_inner_content(|w| {
                    data(w, K_DIAGRAM_NAME, &diagram.name)?;
                    write_origin(w, &diagram.origin)?;
                    for table in &diagram.tables {
                        write_node(w, table, boxes[&table.id])?;
                    }
                    for note in &diagram.notes {
                        write_note(w, note)?;
                    }
                    for relation in &diagram.relations {
                        let route = routes.and_then(|routes| routes.get(&relation.id));
                        write_edge(w, diagram, &boxes, relation, route)?;
                    }
                    Ok(())
                })?;
            Ok(())
        })?;
    Ok(())
}

fn data(w: &mut XmlWriter, key: &str, value: &str) -> io::Result<()> {
    w.create_element("data")
        .with_attribute(("key", key))
        .write_text_content(BytesText::new(value))?;
    Ok(())
}

/// The origin keeps only the profile id, database and schema: never a host, user or password.
fn write_origin(w: &mut XmlWriter, origin: &Origin) -> io::Result<()> {
    match origin {
        Origin::Free => data(w, K_ORIGIN_KIND, "free"),
        Origin::Database {
            profile_id,
            database,
            schema,
        } => {
            data(w, K_ORIGIN_KIND, "database")?;
            data(w, K_ORIGIN_PROFILE, profile_id)?;
            data(w, K_ORIGIN_DATABASE, database)?;
            if let Some(schema) = schema {
                data(w, K_ORIGIN_SCHEMA, schema)?;
            }
            Ok(())
        }
    }
}

fn write_node(w: &mut XmlWriter, table: &DiagramTable, size: Size) -> io::Result<()> {
    w.create_element("node")
        .with_attribute(("id", node_id(table.id).as_str()))
        .write_inner_content(|w| {
            data(w, K_TABLE_NAME, &table.name)?;
            if let Some(schema) = &table.schema {
                data(w, K_TABLE_SCHEMA, schema)?;
            }
            data(w, K_TABLE_COLUMNS, &encode_columns(&table.columns))?;
            data(w, K_TABLE_X, &table.pos.x.to_string())?;
            data(w, K_TABLE_Y, &table.pos.y.to_string())?;
            w.create_element("data")
                .with_attribute(("key", K_NODE_GRAPHICS))
                .write_inner_content(|w| write_entity(w, table, size))?;
            Ok(())
        })?;
    Ok(())
}

/// A note: its `rg.*` data plus a yEd `y:UMLNoteNode` whose label is the text.
fn write_note(w: &mut XmlWriter, note: &DiagramNote) -> io::Result<()> {
    w.create_element("node")
        .with_attribute(("id", node_id(note.id).as_str()))
        .write_inner_content(|w| {
            data(w, K_NODE_KIND, "note")?;
            data(w, K_NOTE_TEXT, &note.text)?;
            data(w, K_NOTE_X, &note.pos.x.to_string())?;
            data(w, K_NOTE_Y, &note.pos.y.to_string())?;
            data(w, K_NOTE_WIDTH, &note.size.width.to_string())?;
            data(w, K_NOTE_HEIGHT, &note.size.height.to_string())?;
            w.create_element("data")
                .with_attribute(("key", K_NODE_GRAPHICS))
                .write_inner_content(|w| {
                    w.create_element("y:UMLNoteNode").write_inner_content(|w| {
                        w.create_element("y:Geometry")
                            .with_attributes([
                                ("height", note.size.height.to_string().as_str()),
                                ("width", note.size.width.to_string().as_str()),
                                ("x", note.pos.x.to_string().as_str()),
                                ("y", note.pos.y.to_string().as_str()),
                            ])
                            .write_empty()?;
                        w.create_element("y:Fill")
                            .with_attributes([("color", "#FFF2CC"), ("transparent", "false")])
                            .write_empty()?;
                        w.create_element("y:BorderStyle")
                            .with_attributes([
                                ("color", "#000000"),
                                ("type", "line"),
                                ("width", "1.0"),
                            ])
                            .write_empty()?;
                        w.create_element("y:NodeLabel")
                            .with_attributes([
                                ("alignment", "left"),
                                ("autoSizePolicy", "content"),
                                ("modelName", "internal"),
                                ("modelPosition", "tl"),
                                ("xml:space", "preserve"),
                            ])
                            .write_text_content(BytesText::new(&note.text))?;
                        Ok(())
                    })?;
                    Ok(())
                })?;
            Ok(())
        })?;
    Ok(())
}

/// The table as yEd's entity-relationship "big entity": a name label and an attributes label.
fn write_entity(w: &mut XmlWriter, table: &DiagramTable, size: Size) -> io::Result<()> {
    w.create_element("y:GenericNode")
        .with_attribute(("configuration", BIG_ENTITY))
        .write_inner_content(|w| {
            w.create_element("y:Geometry")
                .with_attributes([
                    ("height", size.height.to_string().as_str()),
                    ("width", size.width.to_string().as_str()),
                    ("x", table.pos.x.to_string().as_str()),
                    ("y", table.pos.y.to_string().as_str()),
                ])
                .write_empty()?;
            w.create_element("y:Fill")
                .with_attributes([
                    ("color", "#E8EEF7"),
                    ("color2", "#B7C9E3"),
                    ("transparent", "false"),
                ])
                .write_empty()?;
            w.create_element("y:BorderStyle")
                .with_attributes([("color", "#000000"), ("type", "line"), ("width", "1.0")])
                .write_empty()?;
            w.create_element("y:NodeLabel")
                .with_attributes([
                    ("alignment", "center"),
                    ("autoSizePolicy", "content"),
                    ("backgroundColor", "#B7C9E3"),
                    ("configuration", LABEL_NAME),
                    ("modelName", "internal"),
                    ("modelPosition", "t"),
                    ("xml:space", "preserve"),
                ])
                .write_text_content(BytesText::new(&table.name))?;
            let lines: Vec<String> = table
                .shown_columns()
                .map(|(_, column)| column_label(column))
                .collect();
            w.create_element("y:NodeLabel")
                .with_attributes([
                    ("alignment", "left"),
                    ("autoSizePolicy", "content"),
                    ("configuration", LABEL_ATTRIBUTES),
                    ("modelName", "custom"),
                    ("xml:space", "preserve"),
                ])
                .write_inner_content(|w| {
                    w.write_event(Event::Text(BytesText::new(&lines.join("\n"))))?;
                    w.create_element("y:LabelModel").write_inner_content(|w| {
                        w.create_element("y:ErdAttributesNodeLabelModel")
                            .write_empty()?;
                        Ok(())
                    })?;
                    w.create_element("y:ModelParameter")
                        .write_inner_content(|w| {
                            w.create_element("y:ErdAttributesNodeLabelModelParameter")
                                .write_empty()?;
                            Ok(())
                        })?;
                    Ok(())
                })?;
            Ok(())
        })?;
    Ok(())
}

fn write_edge(
    w: &mut XmlWriter,
    diagram: &Diagram,
    boxes: &HashMap<u64, Size>,
    relation: &Relation,
    route: Option<&Vec<Point>>,
) -> io::Result<()> {
    let center = |id: u64| {
        let table = diagram.table(id)?;
        let size = boxes.get(&id)?;
        Some(Point {
            x: table.pos.x + size.width / 2.0,
            y: table.pos.y + size.height / 2.0,
        })
    };
    // `sx`/`sy` and `tx`/`ty` are the ports relative to the box centres; the rest are bends.
    let mut ports = (Point::default(), Point::default());
    let mut bends: &[Point] = &[];
    if let (Some(route), Some(from), Some(to)) = (
        route,
        center(relation.from.table),
        center(relation.to.table),
    ) && let [first, inner @ .., last] = route.as_slice()
    {
        ports = (
            Point {
                x: first.x - from.x,
                y: first.y - from.y,
            },
            Point {
                x: last.x - to.x,
                y: last.y - to.y,
            },
        );
        bends = inner;
    }
    let (source_arrow, target_arrow) = arrows(relation.cardinality);
    w.create_element("edge")
        .with_attributes([
            ("id", format!("e{}", relation.id).as_str()),
            ("source", node_id(relation.from.table).as_str()),
            ("target", node_id(relation.to.table).as_str()),
        ])
        .write_inner_content(|w| {
            data(w, K_RELATION_FROM, &encode_list(&relation.from.columns))?;
            data(w, K_RELATION_TO, &encode_list(&relation.to.columns))?;
            data(
                w,
                K_RELATION_CARDINALITY,
                cardinality_name(relation.cardinality),
            )?;
            data(w, K_RELATION_NAME, &relation.name)?;
            w.create_element("data")
                .with_attribute(("key", K_EDGE_GRAPHICS))
                .write_inner_content(|w| {
                    w.create_element("y:PolyLineEdge")
                        .write_inner_content(|w| {
                            let path = w.create_element("y:Path").with_attributes([
                                ("sx", ports.0.x.to_string().as_str()),
                                ("sy", ports.0.y.to_string().as_str()),
                                ("tx", ports.1.x.to_string().as_str()),
                                ("ty", ports.1.y.to_string().as_str()),
                            ]);
                            if bends.is_empty() {
                                path.write_empty()?;
                            } else {
                                path.write_inner_content(|w| {
                                    for bend in bends {
                                        w.create_element("y:Point")
                                            .with_attributes([
                                                ("x", bend.x.to_string().as_str()),
                                                ("y", bend.y.to_string().as_str()),
                                            ])
                                            .write_empty()?;
                                    }
                                    Ok(())
                                })?;
                            }
                            w.create_element("y:LineStyle")
                                .with_attributes([
                                    ("color", "#000000"),
                                    ("type", "line"),
                                    ("width", "1.0"),
                                ])
                                .write_empty()?;
                            w.create_element("y:Arrows")
                                .with_attributes([
                                    ("source", source_arrow),
                                    ("target", target_arrow),
                                ])
                                .write_empty()?;
                            w.create_element("y:BendStyle")
                                .with_attribute(("smoothed", "false"))
                                .write_empty()?;
                            Ok(())
                        })?;
                    Ok(())
                })?;
            Ok(())
        })?;
    Ok(())
}

fn node_id(id: u64) -> String {
    format!("n{id}")
}

/// One line of the yEd attributes label: `name: type`, with ` [PK]` on a key column.
fn column_label(column: &DiagramColumn) -> String {
    let key = if column.primary_key { " [PK]" } else { "" };
    format!("{}: {}{key}", column.name, column.data_type)
}

fn estimated_size(table: &DiagramTable) -> Size {
    let longest = table
        .shown_columns()
        .map(|(_, column)| column_label(column).chars().count())
        .chain(std::iter::once(table.name.chars().count()))
        .max()
        .unwrap_or(0);
    Size {
        width: (longest as f32 * CHAR_WIDTH + BOX_PADDING).max(BOX_MIN_WIDTH),
        height: HEADER_HEIGHT + ROW_HEIGHT * table.shown_count().max(1) as f32,
    }
}

/// yEd's crow's-foot ends: `source` sits at `from`, `target` at `to`.
fn arrows(cardinality: Cardinality) -> (&'static str, &'static str) {
    match cardinality {
        Cardinality::OneToOne => ("crows_foot_one", "crows_foot_one"),
        Cardinality::OneToMany => ("crows_foot_many", "crows_foot_one"),
        Cardinality::ManyToMany => ("crows_foot_many", "crows_foot_many"),
    }
}

fn cardinality_name(cardinality: Cardinality) -> &'static str {
    match cardinality {
        Cardinality::OneToOne => "one_to_one",
        Cardinality::OneToMany => "one_to_many",
        Cardinality::ManyToMany => "many_to_many",
    }
}

fn parse_cardinality(name: &str) -> Cardinality {
    match name {
        "one_to_one" => Cardinality::OneToOne,
        "many_to_many" => Cardinality::ManyToMany,
        _ => Cardinality::OneToMany,
    }
}

// Column and column-list encoding: one item per line, fields separated by tabs, and `\`, tab,
// newline and carriage return backslash-escaped so any name round-trips. A column line is
// `name<TAB>type<TAB>flags`, where flags is a comma-separated subset of `pk`, `nn`.

fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            ch => out.push(ch),
        }
    }
    out
}

fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

fn encode_columns(columns: &[DiagramColumn]) -> String {
    let lines: Vec<String> = columns
        .iter()
        .map(|column| {
            let mut flags = Vec::new();
            if column.primary_key {
                flags.push("pk");
            }
            if column.not_null {
                flags.push("nn");
            }
            if column.hidden {
                flags.push("hidden");
            }
            format!(
                "{}\t{}\t{}",
                escape(&column.name),
                escape(&column.data_type),
                flags.join(",")
            )
        })
        .collect();
    lines.join("\n")
}

fn decode_columns(text: &str) -> Vec<DiagramColumn> {
    text.split('\n')
        .filter(|line| !line.is_empty())
        .map(|line| {
            let mut fields = line.split('\t');
            let name = unescape(fields.next().unwrap_or_default());
            let data_type = unescape(fields.next().unwrap_or_default());
            let flags: Vec<&str> = fields.next().unwrap_or_default().split(',').collect();
            DiagramColumn {
                name,
                data_type,
                primary_key: flags.contains(&"pk"),
                not_null: flags.contains(&"nn"),
                hidden: flags.contains(&"hidden"),
            }
        })
        .collect()
}

/// An empty list is an empty string (so a single empty name does not survive the trip).
fn encode_list(items: &[String]) -> String {
    let escaped: Vec<String> = items.iter().map(|item| escape(item)).collect();
    escaped.join("\n")
}

fn decode_list(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    text.split('\n').map(unescape).collect()
}

/// The yEd fallback for an attributes label, one column per line. A line is either
/// `name: type [PK]` or SQL-style free text (`id INT PK AI`, `flag SMALL INT NOT NULL DEFAULT 0`):
/// the first token is the name, a standalone `PK` makes it a primary key (and NOT NULL), `NOT
/// NULL` sets NOT NULL, and every other token stays in the type text, in order. Surrounding
/// whitespace and a trailing comma are dropped; empty lines are skipped.
fn parse_label_columns(text: &str) -> Vec<DiagramColumn> {
    text.lines().filter_map(parse_label_column).collect()
}

fn parse_label_column(line: &str) -> Option<DiagramColumn> {
    let line = line.trim();
    let line = line.strip_suffix(',').unwrap_or(line).trim_end();
    if line.is_empty() {
        return None;
    }
    // `name: type`: a colon ends the first token (a colon further on, e.g. in a default, does not).
    let colon_form = line
        .split_once(':')
        .is_some_and(|(name, _)| !name.trim().contains(char::is_whitespace));
    if colon_form {
        let (rest, primary_key) = match line.strip_suffix("[PK]") {
            Some(rest) => (rest.trim_end(), true),
            None => (line, false),
        };
        let (name, data_type) = rest
            .split_once(':')
            .map_or((rest, ""), |(name, data_type)| {
                (name.trim(), data_type.trim())
            });
        return Some(DiagramColumn {
            name: name.to_string(),
            data_type: data_type.to_string(),
            primary_key,
            not_null: false,
            hidden: false,
        });
    }

    let mut tokens = line.split_whitespace().peekable();
    let name = tokens.next()?.to_string();
    let (mut primary_key, mut not_null) = (false, false);
    let mut kept = Vec::new();
    while let Some(token) = tokens.next() {
        if token.eq_ignore_ascii_case("PK") {
            primary_key = true;
        } else if token.eq_ignore_ascii_case("NOT")
            && tokens
                .peek()
                .is_some_and(|next| next.eq_ignore_ascii_case("NULL"))
        {
            tokens.next();
            not_null = true;
        } else {
            kept.push(token);
        }
    }
    Some(DiagramColumn {
        name,
        data_type: kept.join(" "),
        primary_key,
        not_null: not_null || primary_key,
        hidden: false,
    })
}

/// One line of display text: control characters (newlines included) become spaces, runs of
/// whitespace collapse to one space, and the ends are trimmed.
fn sanitise(text: &str) -> String {
    text.split(|ch: char| ch.is_whitespace() || ch.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

// ---------------------------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------------------------

/// A minimal DOM: element local names, attributes by their qualified name, children and the
/// concatenated text directly inside the element.
#[derive(Debug, Default)]
struct Element {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<Element>,
    text: String,
}

impl Element {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    fn children_named<'a>(&'a self, name: &str) -> impl Iterator<Item = &'a Element> {
        self.children.iter().filter(move |child| child.name == name)
    }

    fn child(&self, name: &str) -> Option<&Element> {
        self.children_named(name).next()
    }

    /// Every descendant named `name`, in document order.
    fn descendants<'a>(&'a self, name: &str, out: &mut Vec<&'a Element>) {
        for child in &self.children {
            if child.name == name {
                out.push(child);
            }
            child.descendants(name, out);
        }
    }

    fn find(&self, name: &str) -> Option<&Element> {
        let mut found = Vec::new();
        self.descendants(name, &mut found);
        found.into_iter().next()
    }
}

fn xml_error(position: u64, message: impl ToString) -> Error {
    Error::Xml {
        position,
        message: message.to_string(),
    }
}

fn element(start: &BytesStart, position: u64) -> Result<Element> {
    let name = String::from_utf8_lossy(start.local_name().as_ref()).into_owned();
    let mut attrs = Vec::new();
    for attr in start.attributes() {
        let attr = attr.map_err(|error| xml_error(position, error))?;
        let value = attr
            .normalized_value(XmlVersion::Implicit1_0)
            .map_err(|error| xml_error(position, error))?;
        let key = String::from_utf8_lossy(attr.key.as_ref()).into_owned();
        attrs.push((key, value.into_owned()));
    }
    Ok(Element {
        name,
        attrs,
        ..Element::default()
    })
}

/// Deepest element nesting `parse` accepts. The tree is walked and dropped recursively, so an
/// unbounded depth would overflow the stack.
const MAX_DEPTH: usize = 256;

fn parse(input: &str) -> Result<Element> {
    let mut reader = Reader::from_str(input);
    let mut stack = vec![Element::default()];
    loop {
        let event = reader
            .read_event()
            .map_err(|error| xml_error(reader.error_position(), error))?;
        let position = reader.buffer_position();
        // The stack holds the document root plus every open element, so a new element would sit
        // at depth `stack.len()`.
        if matches!(event, Event::Start(_) | Event::Empty(_)) && stack.len() > MAX_DEPTH {
            return Err(xml_error(position, "elements nested too deeply"));
        }
        let top = stack
            .last_mut()
            .expect("the document root stays on the stack");
        match event {
            Event::Start(start) => {
                let element = element(&start, position)?;
                stack.push(element);
            }
            Event::Empty(start) => top.children.push(element(&start, position)?),
            Event::End(_) => {
                let element = stack.pop().expect("the document root stays on the stack");
                match stack.last_mut() {
                    Some(parent) => parent.children.push(element),
                    None => return Err(xml_error(position, "unexpected closing tag")),
                }
            }
            Event::Text(text) => {
                let text = text.decode().map_err(|error| xml_error(position, error))?;
                top.text.push_str(&text);
            }
            Event::CData(text) => {
                let text = text.decode().map_err(|error| xml_error(position, error))?;
                top.text.push_str(&text);
            }
            Event::GeneralRef(reference) => {
                let resolved = match reference.resolve_char_ref() {
                    Ok(Some(ch)) => ch.to_string(),
                    Ok(None) => {
                        let name = reference
                            .decode()
                            .map_err(|error| xml_error(position, error))?;
                        match quick_xml::escape::resolve_predefined_entity(&name) {
                            Some(value) => value.to_string(),
                            None => format!("&{name};"),
                        }
                    }
                    Err(error) => return Err(xml_error(position, error)),
                };
                top.text.push_str(&resolved);
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if stack.len() != 1 {
        return Err(xml_error(
            reader.buffer_position(),
            "unexpected end of file",
        ));
    }
    Ok(stack.pop().expect("the document root"))
}

/// Reads a GraphML file. RustGrid's own `rg.*` data wins; without it (a yEd file) the tables come
/// from the entity labels and `y:Geometry`. Unknown elements are ignored; an edge with a missing
/// endpoint is dropped and reported in `warnings`.
pub fn read(input: &str) -> Result<ReadResult> {
    let document = parse(input)?;
    let graphml = document
        .child("graphml")
        .ok_or_else(|| Error::Invalid("not a GraphML file".into()))?;
    // A `<data key>` names its key by id; tools that re-save the file (yEd renumbers them) keep
    // the `attr.name`, so the data is looked up by that.
    let keys: HashMap<&str, &str> = graphml
        .children_named("key")
        .filter_map(|key| {
            let id = key.attr("id")?;
            Some((id, key.attr("attr.name").unwrap_or(id)))
        })
        .collect();
    let graph = graphml.child("graph").ok_or(Error::NoTables)?;
    let nodes: Vec<&Element> = graph.children_named("node").collect();
    if nodes.is_empty() {
        return Err(Error::NoTables);
    }

    let graph_data = data_map(graph, &keys);
    let mut diagram = Diagram::new(
        graph_data
            .get(K_DIAGRAM_NAME)
            .map(|name| sanitise(name))
            .unwrap_or_default(),
        read_origin(&graph_data),
    );

    let mut ids = IdAllocator::default();
    let node_ids: Vec<Option<u64>> = nodes
        .iter()
        .map(|node| ids.claim(node.attr("id").unwrap_or_default(), 'n'))
        .collect();
    let kinds: Vec<NodeKind> = nodes.iter().map(|node| NodeKind::of(node, &keys)).collect();
    let is_note = |id: &str| {
        nodes
            .iter()
            .zip(&kinds)
            .any(|(node, kind)| node.attr("id") == Some(id) && *kind == NodeKind::Note)
    };

    let mut warnings = Vec::new();
    let mut edges = Vec::new();
    for edge in graph.children_named("edge") {
        let xml_id = |name: &str| edge.attr(name).unwrap_or_default().to_string();
        let (source, target) = (xml_id("source"), xml_id("target"));
        let known = |id: &str| nodes.iter().any(|node| node.attr("id") == Some(id));
        if known(&source) && known(&target) {
            if is_note(&source) || is_note(&target) {
                warnings.push(ReadWarning::NoteEdge { edge: xml_id("id") });
            } else {
                edges.push(edge);
            }
        } else {
            warnings.push(ReadWarning::MissingEndpoint {
                edge: xml_id("id"),
                source,
                target,
            });
        }
    }
    let edge_ids: Vec<Option<u64>> = edges
        .iter()
        .map(|edge| ids.claim(edge.attr("id").unwrap_or_default(), 'e'))
        .collect();

    let mut needs_layout = false;
    let mut table_of: HashMap<&str, u64> = HashMap::new();
    for ((node, id), kind) in nodes.iter().zip(node_ids).zip(kinds) {
        let id = id.unwrap_or_else(|| ids.next());
        match kind {
            NodeKind::Table => {
                let (table, positioned) = read_table(node, &keys, id);
                needs_layout |= !positioned;
                table_of.insert(node.attr("id").unwrap_or_default(), id);
                diagram.tables.push(table);
            }
            // A note keeps its place (auto-layout never moves notes), so it never asks for one.
            NodeKind::Note => diagram.notes.push(read_note(node, &keys, id)),
        }
    }
    for (edge, id) in edges.into_iter().zip(edge_ids) {
        let id = id.unwrap_or_else(|| ids.next());
        let source = table_of[edge.attr("source").unwrap_or_default()];
        let target = table_of[edge.attr("target").unwrap_or_default()];
        diagram
            .relations
            .push(read_relation(edge, &keys, id, source, target));
    }

    Ok(ReadResult {
        diagram,
        warnings,
        needs_layout,
    })
}

/// Keeps the numeric part of `n<id>` / `e<id>` GraphML ids (what [`write`] emits) as the model
/// id when it is free, and hands out fresh ids past every claimed one otherwise. Tables and
/// relations share one id space.
#[derive(Default)]
struct IdAllocator {
    used: HashSet<u64>,
    next: Option<u64>,
}

impl IdAllocator {
    fn claim(&mut self, xml_id: &str, prefix: char) -> Option<u64> {
        let id: u64 = xml_id.strip_prefix(prefix)?.parse().ok()?;
        self.used.insert(id).then_some(id)
    }

    fn next(&mut self) -> u64 {
        let id = self
            .next
            .unwrap_or_else(|| self.used.iter().max().map_or(1, |max| max + 1));
        self.next = Some(id + 1);
        id
    }
}

fn data_map<'a>(element: &'a Element, keys: &HashMap<&str, &'a str>) -> HashMap<&'a str, &'a str> {
    element
        .children_named("data")
        .filter_map(|data| {
            let key = data.attr("key")?;
            let name = keys.get(key).copied().unwrap_or(key);
            Some((name, data.text.as_str()))
        })
        .collect()
}

fn read_origin(data: &HashMap<&str, &str>) -> Origin {
    if data.get(K_ORIGIN_KIND).copied() != Some("database") {
        return Origin::Free;
    }
    let text = |key| data.get(key).copied().unwrap_or_default().to_string();
    Origin::Database {
        profile_id: text(K_ORIGIN_PROFILE),
        database: text(K_ORIGIN_DATABASE),
        schema: data.get(K_ORIGIN_SCHEMA).map(|schema| schema.to_string()),
    }
}

/// What a `<node>` is: `rg.node.kind` says so in RustGrid's files; otherwise yEd's
/// `y:UMLNoteNode` is a free-text note and anything else a table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NodeKind {
    Table,
    Note,
}

impl NodeKind {
    fn of(node: &Element, keys: &HashMap<&str, &str>) -> Self {
        match data_map(node, keys)
            .get(K_NODE_KIND)
            .map(|kind| kind.trim())
        {
            Some("note") => NodeKind::Note,
            Some("table") => NodeKind::Table,
            _ if node.find("UMLNoteNode").is_some() => NodeKind::Note,
            _ => NodeKind::Table,
        }
    }
}

fn parse_number(value: Option<&str>) -> Option<f32> {
    value.and_then(|value| value.trim().parse::<f32>().ok())
}

/// A note: `rg.note.*` data first, then yEd's `y:Geometry` and label text. The text keeps its
/// lines; a missing size is [`DEFAULT_NOTE_SIZE`], a missing position the origin.
fn read_note(node: &Element, keys: &HashMap<&str, &str>, id: u64) -> DiagramNote {
    let data = data_map(node, keys);
    let geometry = node.find("Geometry");
    let value = |key: &str, attr: &str| {
        parse_number(data.get(key).copied())
            .or_else(|| parse_number(geometry.and_then(|geometry| geometry.attr(attr))))
    };
    let text = data
        .get(K_NOTE_TEXT)
        .map(|text| text.to_string())
        .or_else(|| node.find("NodeLabel").map(|label| label.text.clone()))
        .unwrap_or_default();
    DiagramNote {
        id,
        text: clean_note_text(&text),
        pos: Point {
            x: value(K_NOTE_X, "x").unwrap_or_default(),
            y: value(K_NOTE_Y, "y").unwrap_or_default(),
        },
        size: Size {
            width: value(K_NOTE_WIDTH, "width")
                .filter(|width| *width > 0.0)
                .unwrap_or(DEFAULT_NOTE_SIZE.width),
            height: value(K_NOTE_HEIGHT, "height")
                .filter(|height| *height > 0.0)
                .unwrap_or(DEFAULT_NOTE_SIZE.height),
        },
    }
}

/// The table and whether the file gave it a position. Names and types are sanitised to one line.
fn read_table(node: &Element, keys: &HashMap<&str, &str>, id: u64) -> (DiagramTable, bool) {
    let data = data_map(node, keys);
    let mut labels = Vec::new();
    node.descendants("NodeLabel", &mut labels);
    let label = |configuration: &str| {
        labels
            .iter()
            .find(|label| label.attr("configuration") == Some(configuration))
            .map(|label| label.text.as_str())
    };

    let name = data
        .get(K_TABLE_NAME)
        .map(|name| name.to_string())
        .or_else(|| label(LABEL_NAME).map(|name| name.trim().to_string()))
        .or_else(|| {
            labels
                .iter()
                .find(|label| label.attr("configuration") != Some(LABEL_ATTRIBUTES))
                .map(|label| label.text.trim().to_string())
        })
        .unwrap_or_else(|| node.attr("id").unwrap_or_default().to_string());
    let name = sanitise(&name);
    let mut columns = match data.get(K_TABLE_COLUMNS) {
        Some(columns) => decode_columns(columns),
        None => label(LABEL_ATTRIBUTES)
            .map(parse_label_columns)
            .unwrap_or_default(),
    };
    for column in &mut columns {
        column.name = sanitise(&column.name);
        column.data_type = sanitise(&column.data_type);
    }

    let number = |value: Option<&str>| value.and_then(|value| value.trim().parse::<f32>().ok());
    let rg_pos = number(data.get(K_TABLE_X).copied()).zip(number(data.get(K_TABLE_Y).copied()));
    let geometry_pos = || {
        let geometry = node.find("Geometry")?;
        number(geometry.attr("x")).zip(number(geometry.attr("y")))
    };
    let pos = rg_pos.or_else(geometry_pos);

    let table = DiagramTable {
        id,
        name,
        schema: data.get(K_TABLE_SCHEMA).map(|schema| sanitise(schema)),
        columns,
        pos: pos.map_or(Point::default(), |(x, y)| Point { x, y }),
    };
    (table, pos.is_some())
}

fn read_relation(
    edge: &Element,
    keys: &HashMap<&str, &str>,
    id: u64,
    source: u64,
    target: u64,
) -> Relation {
    let data = data_map(edge, keys);
    let list = |key| {
        data.get(key)
            .map(|text| {
                decode_list(text)
                    .iter()
                    .map(|item| sanitise(item))
                    .collect()
            })
            .unwrap_or_default()
    };
    let name = data
        .get(K_RELATION_NAME)
        .map(|name| sanitise(name))
        .unwrap_or_default();
    let (cardinality, from, to) = match data.get(K_RELATION_CARDINALITY) {
        Some(cardinality) => (parse_cardinality(cardinality), source, target),
        None => cardinality_from_arrows(edge, source, target),
    };
    Relation {
        id,
        from: Endpoint {
            table: from,
            columns: list(K_RELATION_FROM),
        },
        to: Endpoint {
            table: to,
            columns: list(K_RELATION_TO),
        },
        cardinality,
        name,
    }
}

/// The yEd fallback: the crow's-foot ends say which side is "many". A one → many edge is turned
/// around so `from` is always the many side.
fn cardinality_from_arrows(edge: &Element, source: u64, target: u64) -> (Cardinality, u64, u64) {
    let arrows = edge.find("Arrows");
    let many = |end: &str| {
        let arrow = arrows?.attr(end)?;
        arrow
            .starts_with("crows_foot")
            .then(|| arrow.contains("many"))
    };
    match (many("source"), many("target")) {
        (Some(false), Some(false)) => (Cardinality::OneToOne, source, target),
        (Some(true), Some(true)) => (Cardinality::ManyToMany, source, target),
        (Some(false), Some(true)) => (Cardinality::OneToMany, target, source),
        _ => (Cardinality::OneToMany, source, target),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, data_type: &str, primary_key: bool, not_null: bool) -> DiagramColumn {
        DiagramColumn {
            name: name.into(),
            data_type: data_type.into(),
            primary_key,
            not_null,
            hidden: false,
        }
    }

    fn one(line: &str) -> Vec<DiagramColumn> {
        parse_label_columns(line)
    }

    #[test]
    fn sql_style_attribute_lines() {
        let cases = [
            ("order_id INT PK AI", col("order_id", "INT AI", true, true)),
            (
                "label VARCHAR( 90 )",
                col("label", "VARCHAR( 90 )", false, false),
            ),
            (
                "step_kind INT [ Draft | Final ]",
                col("step_kind", "INT [ Draft | Final ]", false, false),
            ),
            ("NOTES", col("NOTES", "", false, false)),
            (
                "shipment_line_id PK AI",
                col("shipment_line_id", "AI", true, true),
            ),
            (
                "is_urgent SMALL INT NOT NULL DEFAULT 0",
                col("is_urgent", "SMALL INT DEFAULT 0", false, true),
            ),
            (
                "customerRef INT NOT NULL ( customer_profile )",
                col("customerRef", "INT ( customer_profile )", false, true),
            ),
            (
                "region_id INT NULL",
                col("region_id", "INT NULL", false, false),
            ),
            (
                "batch_no bigint NOT NULL AI,",
                col("batch_no", "bigint AI", false, true),
            ),
            (
                "\tremarks varchar(150) NULL,",
                col("remarks", "varchar(150) NULL", false, false),
            ),
            (
                "invoice_history_id PL AI",
                col("invoice_history_id", "PL AI", false, false),
            ),
            (
                "payment_log_id PL",
                col("payment_log_id", "PL", false, false),
            ),
            ("warehouse_id", col("warehouse_id", "", false, false)),
            ("id int pk not null", col("id", "int", true, true)),
        ];
        for (line, expected) in cases {
            assert_eq!(one(line), vec![expected], "{line:?}");
        }
        assert!(one("").is_empty());
        assert!(one("  ,  ").is_empty());
    }

    #[test]
    fn colon_form_still_parses() {
        assert_eq!(
            parse_label_columns("id: integer [PK]\r\n\r\nname: varchar(80)\ntotal:decimal(10,2)"),
            vec![
                col("id", "integer", true, false),
                col("name", "varchar(80)", false, false),
                col("total", "decimal(10,2)", false, false),
            ]
        );
        // A colon inside a SQL-style line (a default) does not switch forms.
        assert_eq!(
            one("starts_at TIME DEFAULT '08:00'"),
            vec![col("starts_at", "TIME DEFAULT '08:00'", false, false)]
        );
    }

    #[test]
    fn sanitise_collapses_control_characters_and_whitespace() {
        assert_eq!(sanitise("  a\nb\r\n\tc\u{7}d  "), "a b c d");
        assert_eq!(sanitise("\n\n"), "");
        assert_eq!(sanitise("plain"), "plain");
    }
}
