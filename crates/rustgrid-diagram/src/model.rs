/// A point in world coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

/// A size in world coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Size {
    pub width: f32,
    pub height: f32,
}

/// An axis-aligned rectangle in world coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub origin: Point,
    pub size: Size,
}

/// Where a diagram's tables come from.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Origin {
    /// Planned from scratch; tables, columns and relationships are edited freely.
    #[default]
    Free,
    /// Built from a connected database. Only the layout and the table membership are edited.
    /// Holds the connection's profile id, never its host, user or password.
    Database {
        profile_id: String,
        database: String,
        schema: Option<String>,
    },
}

/// One column of a diagram table.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DiagramColumn {
    pub name: String,
    pub data_type: String,
    pub primary_key: bool,
    pub not_null: bool,
    /// Left out of the table box (and of the exports). The column stays in the model, so a
    /// relationship that uses it keeps working and the column can be shown again.
    pub hidden: bool,
}

/// One table box of a diagram.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DiagramTable {
    pub id: u64,
    pub name: String,
    pub schema: Option<String>,
    pub columns: Vec<DiagramColumn>,
    /// The box's top-left corner.
    pub pos: Point,
}

impl DiagramTable {
    /// The columns drawn in the box, with their index in `columns`.
    pub fn shown_columns(&self) -> impl Iterator<Item = (usize, &DiagramColumn)> {
        self.columns
            .iter()
            .enumerate()
            .filter(|(_, column)| !column.hidden)
    }

    /// How many rows the box has.
    pub fn shown_count(&self) -> usize {
        self.shown_columns().count()
    }

    /// The box row of the column at `index`; `None` when it is hidden or does not exist.
    pub fn row_of(&self, index: usize) -> Option<usize> {
        let column = self.columns.get(index).filter(|column| !column.hidden)?;
        let _ = column;
        Some(self.columns[..index].iter().filter(|c| !c.hidden).count())
    }

    /// The index in `columns` of the column drawn at box row `row`.
    pub fn column_at_row(&self, row: usize) -> Option<usize> {
        self.shown_columns().nth(row).map(|(index, _)| index)
    }
}

/// The size a new note gets, and a note read without a size.
pub const DEFAULT_NOTE_SIZE: Size = Size {
    width: 200.0,
    height: 100.0,
};

/// A free-text note: a box with multi-line text. Notes never take part in relationships.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DiagramNote {
    pub id: u64,
    /// The text, lines separated by `\n` (see [`clean_note_text`]).
    pub text: String,
    /// The box's top-left corner.
    pub pos: Point,
    pub size: Size,
}

/// A note's text as the model keeps it: CRLF and a lone CR become `\n`, every other control
/// character a space, and each line loses its trailing whitespace. The lines are kept.
pub fn clean_note_text(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
        .map(|line| {
            line.chars()
                .map(|ch| if ch.is_control() { ' ' } else { ch })
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// How many rows on each side of a relationship take part in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Cardinality {
    OneToOne,
    #[default]
    OneToMany,
    ManyToMany,
}

/// One side of a relationship: a table (by id) and the columns that take part.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Endpoint {
    pub table: u64,
    pub columns: Vec<String>,
}

/// A relationship between two tables. For a foreign key, `from` is the referencing (many) side
/// and `to` the referenced (one) side.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Relation {
    pub id: u64,
    pub from: Endpoint,
    pub to: Endpoint,
    pub cardinality: Cardinality,
    pub name: String,
}

/// An entity-relationship diagram.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Diagram {
    pub name: String,
    pub origin: Origin,
    pub tables: Vec<DiagramTable>,
    pub relations: Vec<Relation>,
    pub notes: Vec<DiagramNote>,
}

impl Diagram {
    /// An empty diagram.
    pub fn new(name: impl Into<String>, origin: Origin) -> Self {
        Self {
            name: name.into(),
            origin,
            tables: Vec::new(),
            relations: Vec::new(),
            notes: Vec::new(),
        }
    }

    /// An id no table, relation or note of this diagram uses. They share one id space, so an
    /// id names exactly one item.
    pub fn next_id(&self) -> u64 {
        let tables = self.tables.iter().map(|table| table.id);
        let relations = self.relations.iter().map(|relation| relation.id);
        let notes = self.notes.iter().map(|note| note.id);
        tables
            .chain(relations)
            .chain(notes)
            .max()
            .map_or(1, |max| max + 1)
    }

    /// Whether tables, columns and relationships may be edited. A database diagram mirrors the
    /// database's schema, so only its layout and membership change.
    pub fn is_editable(&self) -> bool {
        matches!(self.origin, Origin::Free)
    }

    pub fn table(&self, id: u64) -> Option<&DiagramTable> {
        self.tables.iter().find(|table| table.id == id)
    }

    pub fn note(&self, id: u64) -> Option<&DiagramNote> {
        self.notes.iter().find(|note| note.id == id)
    }

    /// Removes a table and every relationship that touches it.
    pub fn remove_table(&mut self, id: u64) -> Option<DiagramTable> {
        let index = self.tables.iter().position(|table| table.id == id)?;
        self.relations
            .retain(|relation| relation.from.table != id && relation.to.table != id);
        Some(self.tables.remove(index))
    }

    /// The rectangle enclosing every table box, given each box's size (the app measures it),
    /// and every note. `None` for a diagram without tables and notes.
    pub fn bounds(&self, size_of: impl Fn(&DiagramTable) -> Size) -> Option<Rect> {
        let boxes = self
            .tables
            .iter()
            .map(|table| (table.pos, size_of(table)))
            .chain(self.notes.iter().map(|note| (note.pos, note.size)));
        let mut bounds: Option<(f32, f32, f32, f32)> = None;
        for (pos, size) in boxes {
            let (right, bottom) = (pos.x + size.width, pos.y + size.height);
            bounds = Some(match bounds {
                None => (pos.x, pos.y, right, bottom),
                Some((l, t, r, b)) => (l.min(pos.x), t.min(pos.y), r.max(right), b.max(bottom)),
            });
        }
        let (left, top, right, bottom) = bounds?;
        Some(Rect {
            origin: Point { x: left, y: top },
            size: Size {
                width: right - left,
                height: bottom - top,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(id: u64, x: f32, y: f32) -> DiagramTable {
        DiagramTable {
            id,
            name: format!("t{id}"),
            pos: Point { x, y },
            ..DiagramTable::default()
        }
    }

    fn relation(id: u64, from: u64, to: u64) -> Relation {
        Relation {
            id,
            from: Endpoint {
                table: from,
                columns: vec!["a".into()],
            },
            to: Endpoint {
                table: to,
                columns: vec!["b".into()],
            },
            ..Relation::default()
        }
    }

    #[test]
    fn next_id_is_past_every_table_and_relation() {
        let mut diagram = Diagram::new("d", Origin::Free);
        assert_eq!(diagram.next_id(), 1);
        diagram.tables.push(table(3, 0.0, 0.0));
        diagram.relations.push(relation(7, 3, 3));
        assert_eq!(diagram.next_id(), 8);
    }

    #[test]
    fn next_id_is_past_every_note_too() {
        let mut diagram = Diagram::new("d", Origin::Free);
        diagram.tables.push(table(3, 0.0, 0.0));
        diagram.notes.push(DiagramNote {
            id: 12,
            ..DiagramNote::default()
        });
        assert_eq!(diagram.next_id(), 13);
        assert!(diagram.note(12).is_some());
        assert!(diagram.table(12).is_none());
    }

    #[test]
    fn bounds_includes_notes() {
        let mut diagram = Diagram::new("d", Origin::Free);
        diagram.notes.push(DiagramNote {
            id: 1,
            text: "n".into(),
            pos: Point { x: -50.0, y: 10.0 },
            size: Size {
                width: 20.0,
                height: 200.0,
            },
        });
        let only_note = diagram.bounds(|_| Size::default()).unwrap();
        assert_eq!(only_note.origin, Point { x: -50.0, y: 10.0 });
        diagram.tables.push(table(2, 100.0, 0.0));
        let bounds = diagram
            .bounds(|_| Size {
                width: 50.0,
                height: 30.0,
            })
            .unwrap();
        assert_eq!(bounds.origin, Point { x: -50.0, y: 0.0 });
        assert_eq!(
            bounds.size,
            Size {
                width: 200.0,
                height: 210.0
            }
        );
    }

    #[test]
    fn note_text_keeps_its_lines() {
        assert_eq!(
            clean_note_text("a  \r\n\tb\u{7}c\rd\n\nlast "),
            "a\n b c\nd\n\nlast"
        );
        assert_eq!(clean_note_text("plain"), "plain");
    }

    #[test]
    fn only_free_diagrams_are_editable() {
        assert!(Diagram::new("d", Origin::Free).is_editable());
        let origin = Origin::Database {
            profile_id: "p".into(),
            database: "db".into(),
            schema: None,
        };
        assert!(!Diagram::new("d", origin).is_editable());
    }

    #[test]
    fn remove_table_cascades_to_its_relations() {
        let mut diagram = Diagram::new("d", Origin::Free);
        diagram.tables = vec![table(1, 0.0, 0.0), table(2, 0.0, 0.0), table(3, 0.0, 0.0)];
        diagram.relations = vec![relation(10, 1, 2), relation(11, 3, 1), relation(12, 2, 3)];
        let removed = diagram.remove_table(1).expect("table 1 exists");
        assert_eq!(removed.id, 1);
        assert_eq!(diagram.tables.len(), 2);
        assert_eq!(
            diagram.relations.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![12]
        );
        assert!(diagram.remove_table(1).is_none());
    }

    #[test]
    fn bounds_encloses_every_box() {
        let mut diagram = Diagram::new("d", Origin::Free);
        assert!(diagram.bounds(|_| Size::default()).is_none());
        diagram.tables = vec![table(1, 10.0, 20.0), table(2, -5.0, 100.0)];
        let bounds = diagram
            .bounds(|_| Size {
                width: 50.0,
                height: 30.0,
            })
            .unwrap();
        assert_eq!(bounds.origin, Point { x: -5.0, y: 20.0 });
        assert_eq!(
            bounds.size,
            Size {
                width: 65.0,
                height: 110.0
            }
        );
    }
}
