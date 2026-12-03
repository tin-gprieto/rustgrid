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
}

impl Diagram {
    /// An empty diagram.
    pub fn new(name: impl Into<String>, origin: Origin) -> Self {
        Self {
            name: name.into(),
            origin,
            tables: Vec::new(),
            relations: Vec::new(),
        }
    }

    /// An id no table or relation of this diagram uses. Tables and relations share one id
    /// space, so an id names exactly one item.
    pub fn next_id(&self) -> u64 {
        let tables = self.tables.iter().map(|table| table.id);
        let relations = self.relations.iter().map(|relation| relation.id);
        tables.chain(relations).max().map_or(1, |max| max + 1)
    }

    /// Whether tables, columns and relationships may be edited. A database diagram mirrors the
    /// database's schema, so only its layout and membership change.
    pub fn is_editable(&self) -> bool {
        matches!(self.origin, Origin::Free)
    }

    pub fn table(&self, id: u64) -> Option<&DiagramTable> {
        self.tables.iter().find(|table| table.id == id)
    }

    /// Removes a table and every relationship that touches it.
    pub fn remove_table(&mut self, id: u64) -> Option<DiagramTable> {
        let index = self.tables.iter().position(|table| table.id == id)?;
        self.relations
            .retain(|relation| relation.from.table != id && relation.to.table != id);
        Some(self.tables.remove(index))
    }

    /// The rectangle enclosing every table box, given each box's size (the app measures it).
    /// `None` for a diagram without tables.
    pub fn bounds(&self, size_of: impl Fn(&DiagramTable) -> Size) -> Option<Rect> {
        let mut tables = self.tables.iter();
        let first = tables.next()?;
        let size = size_of(first);
        let (mut left, mut top) = (first.pos.x, first.pos.y);
        let (mut right, mut bottom) = (left + size.width, top + size.height);
        for table in tables {
            let size = size_of(table);
            left = left.min(table.pos.x);
            top = top.min(table.pos.y);
            right = right.max(table.pos.x + size.width);
            bottom = bottom.max(table.pos.y + size.height);
        }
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
