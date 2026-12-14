use rustgrid_core::TableSchema;

use crate::model::{
    Cardinality, Diagram, DiagramColumn, DiagramTable, Endpoint, Origin, Point, Relation,
};

/// One table to import: its schema (`None` on engines without one), its name and its definition.
pub type SchemaEntry = (Option<String>, String, TableSchema);

/// Builds a diagram from table definitions. Every foreign key whose target is among `tables`
/// becomes a 1:N relationship (multi-column and cross-schema included); one pointing outside the
/// selection is skipped. Tables are left at the origin for the layout to place.
pub fn from_schemas(origin: Origin, tables: Vec<SchemaEntry>) -> Diagram {
    let mut diagram = Diagram::new(String::new(), origin);
    add_schemas(&mut diagram, tables);
    diagram
}

/// Merges table definitions into a diagram and returns the ids of the tables it added, which
/// start at the origin.
///
/// An entry for a table the diagram already has adds no table but still contributes its foreign
/// keys, so passing the existing tables' definitions alongside the new ones connects foreign keys
/// in both directions. A relationship the diagram already has is not added twice.
pub fn add_schemas(diagram: &mut Diagram, tables: Vec<SchemaEntry>) -> Vec<u64> {
    let mut added = Vec::new();
    for (schema, name, definition) in &tables {
        if find_table(diagram, schema.as_deref(), name).is_some() {
            continue;
        }
        let id = diagram.next_id();
        diagram.tables.push(DiagramTable {
            id,
            name: name.clone(),
            schema: schema.clone(),
            columns: definition
                .columns
                .iter()
                .map(|column| DiagramColumn {
                    name: column.name.clone(),
                    data_type: column.data_type.clone(),
                    primary_key: column.primary_key,
                    not_null: !column.nullable,
                    hidden: false,
                })
                .collect(),
            pos: Point::default(),
        });
        added.push(id);
    }

    for (schema, name, definition) in &tables {
        let Some(from) = find_table(diagram, schema.as_deref(), name) else {
            continue;
        };
        for foreign_key in &definition.foreign_keys {
            // An empty referenced schema is the referencing table's own schema.
            let target_schema = match foreign_key.referenced_schema.trim() {
                "" => schema.as_deref(),
                other => Some(other),
            };
            let Some(to) = find_table(diagram, target_schema, &foreign_key.referenced_table) else {
                continue;
            };
            let relation = Relation {
                id: 0,
                from: Endpoint {
                    table: from,
                    columns: foreign_key.columns.clone(),
                },
                to: Endpoint {
                    table: to,
                    columns: foreign_key.referenced_columns.clone(),
                },
                cardinality: Cardinality::OneToMany,
                name: foreign_key.name.clone(),
            };
            let exists = diagram.relations.iter().any(|existing| {
                existing.from == relation.from
                    && existing.to == relation.to
                    && existing.name == relation.name
            });
            if !exists {
                let id = diagram.next_id();
                diagram.relations.push(Relation { id, ..relation });
            }
        }
    }
    added
}

fn find_table(diagram: &Diagram, schema: Option<&str>, name: &str) -> Option<u64> {
    diagram
        .tables
        .iter()
        .find(|table| table.name == name && table.schema.as_deref() == schema)
        .map(|table| table.id)
}

#[cfg(test)]
mod tests {
    use rustgrid_core::{ColumnDef, ForeignKeyDef, TableSchema};

    use super::*;

    fn column(name: &str, primary_key: bool, nullable: bool) -> ColumnDef {
        ColumnDef {
            name: name.into(),
            data_type: "int".into(),
            primary_key,
            nullable,
            ..ColumnDef::default()
        }
    }

    fn fk(name: &str, columns: &[&str], schema: &str, table: &str, to: &[&str]) -> ForeignKeyDef {
        ForeignKeyDef {
            name: name.into(),
            columns: columns.iter().map(|c| c.to_string()).collect(),
            referenced_schema: schema.into(),
            referenced_table: table.into(),
            referenced_columns: to.iter().map(|c| c.to_string()).collect(),
            ..ForeignKeyDef::default()
        }
    }

    fn entry(
        schema: Option<&str>,
        name: &str,
        columns: Vec<ColumnDef>,
        foreign_keys: Vec<ForeignKeyDef>,
    ) -> SchemaEntry {
        (
            schema.map(str::to_string),
            name.to_string(),
            TableSchema {
                columns,
                foreign_keys,
                ..TableSchema::default()
            },
        )
    }

    fn id_of(diagram: &Diagram, schema: Option<&str>, name: &str) -> u64 {
        diagram
            .tables
            .iter()
            .find(|t| t.name == name && t.schema.as_deref() == schema)
            .unwrap_or_else(|| panic!("table {name} missing"))
            .id
    }

    #[test]
    fn maps_tables_columns_and_foreign_keys() {
        let diagram = from_schemas(
            Origin::Free,
            vec![
                entry(None, "users", vec![column("id", true, false)], vec![]),
                entry(
                    None,
                    "orders",
                    vec![column("id", true, false), column("user_id", false, true)],
                    vec![fk("fk_user", &["user_id"], "", "users", &["id"])],
                ),
            ],
        );
        assert_eq!(diagram.tables.len(), 2);
        let orders = &diagram.tables[1];
        assert_eq!(orders.name, "orders");
        assert_eq!(orders.schema, None);
        assert_eq!(orders.columns.len(), 2);
        assert!(orders.columns[0].primary_key && orders.columns[0].not_null);
        assert!(!orders.columns[1].primary_key && !orders.columns[1].not_null);
        assert_eq!(orders.columns[1].data_type, "int");

        assert_eq!(diagram.relations.len(), 1);
        let relation = &diagram.relations[0];
        assert_eq!(relation.name, "fk_user");
        assert_eq!(relation.cardinality, Cardinality::OneToMany);
        assert_eq!(relation.from.table, id_of(&diagram, None, "orders"));
        assert_eq!(relation.from.columns, vec!["user_id".to_string()]);
        assert_eq!(relation.to.table, id_of(&diagram, None, "users"));
        assert_eq!(relation.to.columns, vec!["id".to_string()]);

        let mut ids: Vec<u64> = diagram.tables.iter().map(|t| t.id).collect();
        ids.push(relation.id);
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 3, "ids are unique across tables and relations");
    }

    #[test]
    fn skips_foreign_keys_to_tables_outside_the_selection() {
        let diagram = from_schemas(
            Origin::Free,
            vec![entry(
                None,
                "orders",
                vec![column("user_id", false, true)],
                vec![fk("fk_user", &["user_id"], "", "users", &["id"])],
            )],
        );
        assert_eq!(diagram.tables.len(), 1);
        assert!(diagram.relations.is_empty());
    }

    #[test]
    fn maps_multi_column_foreign_keys() {
        let diagram = from_schemas(
            Origin::Free,
            vec![
                entry(
                    None,
                    "lines",
                    vec![column("order_id", true, false), column("line", true, false)],
                    vec![],
                ),
                entry(
                    None,
                    "notes",
                    vec![column("o", false, false), column("l", false, false)],
                    vec![fk(
                        "fk_line",
                        &["o", "l"],
                        "",
                        "lines",
                        &["order_id", "line"],
                    )],
                ),
            ],
        );
        assert_eq!(diagram.relations.len(), 1);
        let relation = &diagram.relations[0];
        assert_eq!(
            relation.from.columns,
            vec!["o".to_string(), "l".to_string()]
        );
        assert_eq!(
            relation.to.columns,
            vec!["order_id".to_string(), "line".to_string()]
        );
    }

    #[test]
    fn matches_targets_by_schema_and_table() {
        let diagram = from_schemas(
            Origin::Free,
            vec![
                entry(
                    Some("public"),
                    "users",
                    vec![column("id", true, false)],
                    vec![],
                ),
                entry(
                    Some("audit"),
                    "users",
                    vec![column("id", true, false)],
                    vec![],
                ),
                entry(
                    Some("public"),
                    "log",
                    vec![column("a", false, true), column("b", false, true)],
                    vec![
                        // Cross-schema reference.
                        fk("fk_audit", &["a"], "audit", "users", &["id"]),
                        // An empty referenced schema means the table's own schema.
                        fk("fk_local", &["b"], "", "users", &["id"]),
                        // A schema that is not selected.
                        fk("fk_other", &["b"], "other", "users", &["id"]),
                    ],
                ),
            ],
        );
        assert_eq!(diagram.relations.len(), 2);
        let by_name = |name: &str| diagram.relations.iter().find(|r| r.name == name).unwrap();
        assert_eq!(
            by_name("fk_audit").to.table,
            id_of(&diagram, Some("audit"), "users")
        );
        assert_eq!(
            by_name("fk_local").to.table,
            id_of(&diagram, Some("public"), "users")
        );
    }

    #[test]
    fn keeps_self_references() {
        let diagram = from_schemas(
            Origin::Free,
            vec![entry(
                None,
                "employees",
                vec![column("id", true, false), column("boss", false, true)],
                vec![fk("fk_boss", &["boss"], "", "employees", &["id"])],
            )],
        );
        assert_eq!(diagram.relations.len(), 1);
        assert_eq!(
            diagram.relations[0].from.table,
            diagram.relations[0].to.table
        );
    }

    #[test]
    fn add_schemas_reconnects_both_directions_without_duplicates() {
        let users = entry(None, "users", vec![column("id", true, false)], vec![]);
        let orders = entry(
            None,
            "orders",
            vec![column("user_id", false, true)],
            vec![fk("fk_user", &["user_id"], "", "users", &["id"])],
        );
        let items = entry(
            None,
            "items",
            vec![column("order_id", false, true)],
            vec![fk("fk_order", &["order_id"], "", "orders", &["user_id"])],
        );

        // orders -> users was skipped: users was not selected.
        let mut diagram = from_schemas(Origin::Free, vec![orders.clone()]);
        assert!(diagram.relations.is_empty());
        let orders_id = id_of(&diagram, None, "orders");

        // Adding users (with orders passed again for its foreign keys) connects existing -> new,
        // and items connects new -> existing.
        let added = add_schemas(&mut diagram, vec![orders.clone(), users, items]);
        assert_eq!(added.len(), 2);
        assert_eq!(diagram.tables.len(), 3);
        assert_eq!(
            id_of(&diagram, None, "orders"),
            orders_id,
            "existing table kept"
        );
        assert_eq!(diagram.relations.len(), 2);
        assert!(added.contains(&id_of(&diagram, None, "users")));
        assert!(added.contains(&id_of(&diagram, None, "items")));

        // Re-adding the same tables changes nothing.
        let before = diagram.clone();
        assert!(add_schemas(&mut diagram, vec![orders]).is_empty());
        assert_eq!(diagram, before);
    }
}
