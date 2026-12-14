//! SVG rendering of a diagram (R19): table boxes with a header and column rows (PK marked),
//! relationship polylines and crow's-foot ends, and notes (one `<text>` per line). Colours come from the caller (the app's theme).

use std::collections::{HashMap, HashSet};
use std::io;

use quick_xml::Writer;
use quick_xml::events::BytesText;

use crate::model::{Cardinality, Diagram, DiagramNote, DiagramTable, Point, Relation, Size};
use crate::route::{RouteOptions, Routes, straight};

/// Colours, as any SVG colour string (`#rrggbb`).
#[derive(Debug, Clone, PartialEq)]
pub struct SvgColors {
    pub table_fill: String,
    pub header_fill: String,
    pub header_text: String,
    pub border: String,
    pub text: String,
    pub muted_text: String,
    pub primary_key: String,
    pub edge: String,
    /// A note's background (its text and border use `text` / `border`).
    pub note_fill: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SvgFont {
    pub family: String,
    pub size: f32,
}

/// How [`to_svg`] draws. `header_height` / `row_height` must match the routing options so the
/// edges meet the column rows.
#[derive(Debug, Clone, PartialEq)]
pub struct SvgStyle {
    pub colors: SvgColors,
    /// The backdrop colour; `None` leaves it transparent.
    pub background: Option<String>,
    pub font: SvgFont,
    pub header_height: f32,
    pub row_height: f32,
}

impl Default for SvgStyle {
    fn default() -> Self {
        let routing = RouteOptions::default();
        Self {
            colors: SvgColors {
                table_fill: "#ffffff".into(),
                header_fill: "#f4f4f5".into(),
                header_text: "#18181b".into(),
                border: "#d4d4d8".into(),
                text: "#18181b".into(),
                muted_text: "#71717a".into(),
                primary_key: "#d97706".into(),
                edge: "#71717a".into(),
                note_fill: "#fef9c3".into(),
            },
            background: Some("#ffffff".into()),
            font: SvgFont {
                family: "sans-serif".into(),
                size: 12.0,
            },
            header_height: routing.header_height,
            row_height: routing.row_height,
        }
    }
}

const PADDING: f32 = 20.0;
const TEXT_INSET: f32 = 8.0;
const PK_WIDTH: f32 = 22.0;
const CORNER: f32 = 4.0;
/// Crow's-foot geometry: how far from the box the foot reaches, and its half spread.
const FOOT_LENGTH: f32 = 12.0;
const FOOT_SPREAD: f32 = 6.0;
/// A note's text inset and line height, as multiples of the font size.
const NOTE_LINE: f32 = 1.4;

/// Renders the diagram as a standalone SVG document. With `only`, just those tables and notes and
/// the relationships between two of the tables are drawn (Export → selection). A relationship missing
/// from `routes` is drawn straight between its ports.
pub fn to_svg(
    diagram: &Diagram,
    routes: &Routes,
    sizes: &HashMap<u64, Size>,
    style: &SvgStyle,
    only: Option<&HashSet<u64>>,
) -> String {
    let included = |id: u64| only.is_none_or(|only| only.contains(&id));
    let tables: Vec<&DiagramTable> = diagram.tables.iter().filter(|t| included(t.id)).collect();
    let notes: Vec<&DiagramNote> = diagram.notes.iter().filter(|n| included(n.id)).collect();
    let routing = RouteOptions {
        header_height: style.header_height,
        row_height: style.row_height,
        ..RouteOptions::default()
    };
    let edges: Vec<(&Relation, Vec<Point>)> = diagram
        .relations
        .iter()
        .filter(|r| included(r.from.table) && included(r.to.table))
        .filter_map(|relation| {
            let points = match routes.get(&relation.id) {
                Some(points) if points.len() >= 2 => points.clone(),
                _ => straight(diagram, sizes, &routing, relation)?,
            };
            Some((relation, points))
        })
        .collect();

    // The drawing's bounds: every box and every route point, plus padding.
    let size = |id: u64| sizes.get(&id).copied().unwrap_or_default();
    let mut corners: Vec<Point> = Vec::new();
    for table in &tables {
        let s = size(table.id);
        corners.push(table.pos);
        corners.push(Point {
            x: table.pos.x + s.width,
            y: table.pos.y + s.height,
        });
    }
    for note in &notes {
        corners.push(note.pos);
        corners.push(Point {
            x: note.pos.x + note.size.width,
            y: note.pos.y + note.size.height,
        });
    }
    corners.extend(edges.iter().flat_map(|(_, points)| points.iter().copied()));
    let (mut left, mut top, mut right, mut bottom) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    if let Some(first) = corners.first() {
        (left, top, right, bottom) = (first.x, first.y, first.x, first.y);
        for p in &corners {
            left = left.min(p.x);
            top = top.min(p.y);
            right = right.max(p.x);
            bottom = bottom.max(p.y);
        }
    }
    let (x, y) = (left - PADDING, top - PADDING);
    let (width, height) = (right - left + 2.0 * PADDING, bottom - top + 2.0 * PADDING);

    let mut writer = Writer::new_with_indent(Vec::new(), b' ', 2);
    let document = (|| -> io::Result<()> {
        writer
            .create_element("svg")
            .with_attributes([
                ("xmlns", "http://www.w3.org/2000/svg"),
                ("width", num(width).as_str()),
                ("height", num(height).as_str()),
                (
                    "viewBox",
                    format!("{} {} {} {}", num(x), num(y), num(width), num(height)).as_str(),
                ),
                ("font-family", style.font.family.as_str()),
                ("font-size", num(style.font.size).as_str()),
            ])
            .write_inner_content(|w| {
                if let Some(background) = &style.background {
                    w.create_element("rect")
                        .with_attributes([
                            ("class", "background"),
                            ("x", num(x).as_str()),
                            ("y", num(y).as_str()),
                            ("width", num(width).as_str()),
                            ("height", num(height).as_str()),
                            ("fill", background.as_str()),
                        ])
                        .write_empty()?;
                }
                for table in &tables {
                    write_table(w, table, size(table.id), style)?;
                }
                for (relation, points) in &edges {
                    write_edge(w, relation, points, style)?;
                }
                // Notes are drawn above the tables and edges, as on the canvas.
                for note in &notes {
                    write_note(w, note, style)?;
                }
                Ok(())
            })?;
        Ok(())
    })();
    document.expect("writing to a Vec cannot fail");
    String::from_utf8(writer.into_inner()).expect("quick-xml writes UTF-8")
}

type XmlWriter = Writer<Vec<u8>>;

/// A coordinate rounded to two decimals, without a trailing `.0`.
fn num(value: f32) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    if rounded == 0.0 {
        "0".into()
    } else {
        rounded.to_string()
    }
}

fn text(
    w: &mut XmlWriter,
    class: &str,
    at: Point,
    anchor: &str,
    fill: &str,
    bold: bool,
    content: &str,
) -> io::Result<()> {
    let mut element = w.create_element("text").with_attributes([
        ("class", class),
        ("x", num(at.x).as_str()),
        ("y", num(at.y).as_str()),
        ("text-anchor", anchor),
        ("dominant-baseline", "central"),
        ("fill", fill),
    ]);
    if bold {
        element = element.with_attribute(("font-weight", "bold"));
    }
    element.write_text_content(BytesText::new(content))?;
    Ok(())
}

fn write_table(
    w: &mut XmlWriter,
    table: &DiagramTable,
    size: Size,
    style: &SvgStyle,
) -> io::Result<()> {
    let colors = &style.colors;
    let Point { x, y } = table.pos;
    let (width, header) = (size.width, style.header_height.min(size.height));
    w.create_element("g")
        .with_attribute(("class", "entity"))
        .write_inner_content(|w| {
            w.create_element("rect")
                .with_attributes([
                    ("class", "table"),
                    ("x", num(x).as_str()),
                    ("y", num(y).as_str()),
                    ("width", num(width).as_str()),
                    ("height", num(size.height).as_str()),
                    ("rx", num(CORNER).as_str()),
                    ("fill", colors.table_fill.as_str()),
                    ("stroke", colors.border.as_str()),
                ])
                .write_empty()?;
            // The header: rounded top corners, square bottom ones.
            let r = CORNER.min(width / 2.0).min(header);
            let header_path = format!(
                "M{} {} V{} Q{} {} {} {} H{} Q{} {} {} {} V{} Z",
                num(x),
                num(y + header),
                num(y + r),
                num(x),
                num(y),
                num(x + r),
                num(y),
                num(x + width - r),
                num(x + width),
                num(y),
                num(x + width),
                num(y + r),
                num(y + header),
            );
            w.create_element("path")
                .with_attributes([
                    ("class", "header"),
                    ("d", header_path.as_str()),
                    ("fill", colors.header_fill.as_str()),
                    ("stroke", colors.border.as_str()),
                ])
                .write_empty()?;
            let name = match &table.schema {
                Some(schema) => format!("{schema}.{}", table.name),
                None => table.name.clone(),
            };
            let center_y = y + header / 2.0;
            text(
                w,
                "name",
                Point {
                    x: x + TEXT_INSET,
                    y: center_y,
                },
                "start",
                &colors.header_text,
                true,
                &name,
            )?;
            for (index, (_, column)) in table.shown_columns().enumerate() {
                let row_y = y + header + style.row_height * (index as f32 + 0.5);
                if column.primary_key {
                    text(
                        w,
                        "pk",
                        Point {
                            x: x + TEXT_INSET,
                            y: row_y,
                        },
                        "start",
                        &colors.primary_key,
                        true,
                        "PK",
                    )?;
                }
                text(
                    w,
                    "column",
                    Point {
                        x: x + TEXT_INSET + PK_WIDTH,
                        y: row_y,
                    },
                    "start",
                    &colors.text,
                    column.primary_key,
                    &column.name,
                )?;
                text(
                    w,
                    "type",
                    Point {
                        x: x + width - TEXT_INSET,
                        y: row_y,
                    },
                    "end",
                    &colors.muted_text,
                    false,
                    &column.data_type,
                )?;
            }
            Ok(())
        })?;
    Ok(())
}

/// A note: its box, then one `<text>` per non-empty line, clipped to the box.
fn write_note(w: &mut XmlWriter, note: &DiagramNote, style: &SvgStyle) -> io::Result<()> {
    let colors = &style.colors;
    let Point { x, y } = note.pos;
    let Size { width, height } = note.size;
    let clip = format!("note-clip-{}", note.id);
    w.create_element("g")
        .with_attribute(("class", "note-box"))
        .write_inner_content(|w| {
            w.create_element("clipPath")
                .with_attribute(("id", clip.as_str()))
                .write_inner_content(|w| {
                    w.create_element("rect")
                        .with_attributes([
                            ("x", num(x).as_str()),
                            ("y", num(y).as_str()),
                            ("width", num(width).as_str()),
                            ("height", num(height).as_str()),
                        ])
                        .write_empty()?;
                    Ok(())
                })?;
            w.create_element("rect")
                .with_attributes([
                    ("class", "note"),
                    ("x", num(x).as_str()),
                    ("y", num(y).as_str()),
                    ("width", num(width).as_str()),
                    ("height", num(height).as_str()),
                    ("rx", num(CORNER).as_str()),
                    ("fill", colors.note_fill.as_str()),
                    ("stroke", colors.border.as_str()),
                ])
                .write_empty()?;
            let line_height = style.font.size * NOTE_LINE;
            let clip_url = format!("url(#{clip})");
            w.create_element("g")
                .with_attribute(("clip-path", clip_url.as_str()))
                .write_inner_content(|w| {
                    for (index, line) in note.text.split('\n').enumerate() {
                        if line.is_empty() {
                            continue;
                        }
                        let line_y = y + TEXT_INSET + line_height * (index as f32 + 0.5);
                        w.create_element("text")
                            .with_attributes([
                                ("class", "note-text"),
                                ("x", num(x + TEXT_INSET).as_str()),
                                ("y", num(line_y).as_str()),
                                ("dominant-baseline", "central"),
                                ("fill", colors.text.as_str()),
                                ("xml:space", "preserve"),
                            ])
                            .write_text_content(BytesText::new(line))?;
                    }
                    Ok(())
                })?;
            Ok(())
        })?;
    Ok(())
}

fn write_edge(
    w: &mut XmlWriter,
    relation: &Relation,
    points: &[Point],
    style: &SvgStyle,
) -> io::Result<()> {
    let polyline = points
        .iter()
        .map(|p| format!("{},{}", num(p.x), num(p.y)))
        .collect::<Vec<_>>()
        .join(" ");
    w.create_element("polyline")
        .with_attributes([
            ("class", "relation"),
            ("points", polyline.as_str()),
            ("fill", "none"),
            ("stroke", style.colors.edge.as_str()),
        ])
        .write_empty()?;
    // `from` is the many side of a one-to-many relationship.
    let (from_many, to_many) = match relation.cardinality {
        Cardinality::OneToOne => (false, false),
        Cardinality::OneToMany => (true, false),
        Cardinality::ManyToMany => (true, true),
    };
    let reversed: Vec<Point> = points.iter().rev().copied().collect();
    let ends = [(points, from_many), (reversed.as_slice(), to_many)];
    let d = ends
        .iter()
        .filter_map(|(points, many)| crows_foot(points, *many))
        .collect::<Vec<_>>()
        .join(" ");
    if !d.is_empty() {
        w.create_element("path")
            .with_attributes([
                ("class", "end"),
                ("d", d.as_str()),
                ("fill", "none"),
                ("stroke", style.colors.edge.as_str()),
            ])
            .write_empty()?;
    }
    Ok(())
}

/// The path data of a crow's-foot end at `points[0]`: three prongs fanning onto the box for
/// "many", a bar across the line for "one". The foot points along the first non-empty segment.
fn crows_foot(points: &[Point], many: bool) -> Option<String> {
    let start = *points.first()?;
    let next = points
        .iter()
        .find(|p| (p.x - start.x).abs() > f32::EPSILON || (p.y - start.y).abs() > f32::EPSILON)?;
    let (dx, dy) = (next.x - start.x, next.y - start.y);
    let length = (dx * dx + dy * dy).sqrt();
    let (dx, dy) = (dx / length, dy / length);
    let (px, py) = (-dy * FOOT_SPREAD, dx * FOOT_SPREAD);
    let at = |along: f32, side: f32| {
        format!(
            "{} {}",
            num(start.x + dx * along + px * side),
            num(start.y + dy * along + py * side)
        )
    };
    Some(if many {
        let tip = at(FOOT_LENGTH, 0.0);
        format!(
            "M{tip} L{} M{tip} L{} M{tip} L{}",
            at(0.0, 1.0),
            at(0.0, 0.0),
            at(0.0, -1.0)
        )
    } else {
        format!(
            "M{} L{}",
            at(FOOT_LENGTH / 2.0, 1.0),
            at(FOOT_LENGTH / 2.0, -1.0)
        )
    })
}
