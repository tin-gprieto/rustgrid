//! Relationships from a Database: the two-step wizard (a `Root` dialog) that picks a source and
//! its tables, used both to create a database diagram and to Add/Remove Tables of one.
//!
//! Step 1 (Source) lists the open connections whose driver has relational tables, with database
//! and — on schema-qualified engines — schema combos fed by what the connection tree has loaded
//! (loading it on demand). Step 2 (Tables) is a searchable checklist with All/None and Include
//! related tables, which follows the checked tables' foreign keys one hop when the schemas load.
//!
//! Table names are kept in the tree's form: `schema.table` on schema-qualified engines, the bare
//! name otherwise.

use rustgrid_core::{ObjectKind, TableInfo, TableSchema};
use rustgrid_diagram::{Diagram, LayoutOptions, Origin, SchemaEntry};

use super::diagram_view::{DiagramView, table_sizes};
use super::dialogs::DIALOG_ENTRANCE;
use super::*;
use gpui_kit::component::WindowExt;
use gpui_kit::component::dialog::DialogButtonProps;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WizardStep {
    Source,
    Tables,
}

/// The open wizard.
pub(super) struct DiagramWizard {
    pub(super) step: WizardStep,
    /// The connection-tree index of the source connection.
    pub(super) connection: Option<usize>,
    pub(super) database: Option<String>,
    /// The schema on a schema-qualified engine; `None` lists every schema (and is the only value
    /// on other engines).
    pub(super) schema: Option<String>,
    /// The checked tables, by tree name.
    pub(super) checked: BTreeSet<String>,
    pub(super) search: String,
    pub(super) include_related: bool,
    /// Add/Remove Tables: the diagram tab being edited. Its source is fixed, so there is no Back.
    pub(super) target: Option<u64>,
    connection_combo: Entity<ComboBox>,
    database_combo: Entity<ComboBox>,
    schema_combo: Entity<ComboBox>,
    search_input: Entity<TextInput>,
}

/// What a database diagram loads: kept on the tab so a failed load can be retried.
#[derive(Clone, Debug)]
pub(super) struct DiagramLoadRequest {
    pub(super) profile_id: String,
    pub(super) database: String,
    pub(super) schema: Option<String>,
    /// Table names are `schema.table` (see the module doc).
    pub(super) schema_engine: bool,
    /// The chosen tables, by tree name.
    pub(super) tables: Vec<String>,
    /// Every table the wizard listed: Include related tables only adds tables from here.
    pub(super) available: Vec<String>,
    pub(super) include_related: bool,
}

// ---------------------------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------------------------

/// The tables (not views) the wizard lists, by tree name and sorted: on a schema-qualified
/// engine with a chosen schema, only that schema's.
pub(super) fn scope_tables(
    tables: &[TableInfo],
    schema_engine: bool,
    schema: Option<&str>,
) -> Vec<String> {
    let mut names: Vec<String> = tables
        .iter()
        .filter(|table| table.kind == ObjectKind::Table)
        .filter(|table| match (schema_engine, schema) {
            (true, Some(schema)) => split_table(&table.name, true).0.as_deref() == Some(schema),
            _ => true,
        })
        .map(|table| table.name.clone())
        .collect();
    names.sort();
    names
}

/// The tables whose name contains `search` (case-insensitive); all of them for an empty search.
pub(super) fn filter_tables(names: &[String], search: &str) -> Vec<String> {
    let needle = search.trim().to_lowercase();
    names
        .iter()
        .filter(|name| needle.is_empty() || name.to_lowercase().contains(&needle))
        .cloned()
        .collect()
}

/// All / None: check or uncheck every visible table, leaving the hidden ones as they are.
pub(super) fn set_checked(checked: &mut BTreeSet<String>, visible: &[String], on: bool) {
    for name in visible {
        if on {
            checked.insert(name.clone());
        } else {
            checked.remove(name);
        }
    }
}

/// A tree name as `(schema, table)`.
pub(super) fn split_table(full: &str, schema_engine: bool) -> (Option<String>, String) {
    if schema_engine
        && let Some((schema, name)) = full
            .split_once('.')
            .filter(|(schema, name)| !schema.is_empty() && !name.is_empty())
    {
        return (Some(schema.to_string()), name.to_string());
    }
    (None, full.to_string())
}

/// `(schema, table)` as a tree name.
pub(super) fn join_table(schema: Option<&str>, name: &str) -> String {
    match schema {
        Some(schema) => format!("{schema}.{name}"),
        None => name.to_string(),
    }
}

/// Include related tables: the tables the loaded ones reference through a foreign key (one hop),
/// among `available` and not already `selected`. Sorted, without duplicates.
pub(super) fn related_tables(
    loaded: &[(String, TableSchema)],
    schema_engine: bool,
    available: &[String],
    selected: &BTreeSet<String>,
) -> Vec<String> {
    let available: BTreeSet<&String> = available.iter().collect();
    let mut related = BTreeSet::new();
    for (full, definition) in loaded {
        let (own_schema, _) = split_table(full, schema_engine);
        for foreign_key in &definition.foreign_keys {
            let schema = match foreign_key.referenced_schema.trim() {
                "" => own_schema.clone(),
                other => Some(other.to_string()),
            };
            let target = if schema_engine {
                join_table(schema.as_deref(), &foreign_key.referenced_table)
            } else {
                foreign_key.referenced_table.clone()
            };
            if available.contains(&target) && !selected.contains(&target) {
                related.insert(target);
            }
        }
    }
    related.into_iter().collect()
}

/// Add/Remove Tables: the diagram with exactly the `keep` tables. Tables outside it are removed
/// with their relationships; `entries` (the loaded definitions of the kept tables, existing ones
/// included so their foreign keys reach the new tables) add the missing tables, laid out right of
/// the existing block, which keeps its positions.
pub(super) fn apply_table_membership(
    diagram: &Diagram,
    keep: &BTreeSet<(Option<String>, String)>,
    entries: Vec<SchemaEntry>,
) -> Diagram {
    let mut next = diagram.clone();
    let removed: Vec<u64> = next
        .tables
        .iter()
        .filter(|table| !keep.contains(&(table.schema.clone(), table.name.clone())))
        .map(|table| table.id)
        .collect();
    for id in removed {
        next.remove_table(id);
    }
    let sizes = table_sizes(&next);
    let existing = next.bounds(|table| sizes.get(&table.id).copied().unwrap_or_default());
    let entries = entries
        .into_iter()
        .filter(|(schema, name, _)| keep.contains(&(schema.clone(), name.clone())))
        .collect();
    let added = rustgrid_diagram::add_schemas(&mut next, entries);
    if !added.is_empty() {
        let sizes = table_sizes(&next);
        rustgrid_diagram::place_right_of(
            &mut next,
            existing,
            &added,
            &sizes,
            &LayoutOptions::default(),
        );
    }
    next
}

// ---------------------------------------------------------------------------------------------
// AppView
// ---------------------------------------------------------------------------------------------

impl AppView {
    /// The open connections a database diagram can be built from (relational tables).
    pub(super) fn diagram_wizard_connections(&self) -> Vec<usize> {
        (0..self.connections.len())
            .filter(|&index| self.connection_arc(index).is_some())
            .filter(|&index| {
                !self.driver_supports(index, DriverCapability::KeyValue)
                    && !self.driver_supports(index, DriverCapability::Documents)
            })
            .collect()
    }

    /// Design → Relationships from a Database…: the wizard at step 1, on the first open
    /// relational connection.
    pub(super) fn open_diagram_wizard(&mut self, cx: &mut Context<'_, Self>) {
        self.design_menu_open = false;
        let connection = self.diagram_wizard_connections().first().copied();
        self.start_diagram_wizard(
            WizardStep::Source,
            connection,
            None,
            None,
            BTreeSet::new(),
            None,
            cx,
        );
    }

    /// The tree's Relationships… on a database (`schema` `None`) or schema row: step 2.
    pub(super) fn open_diagram_wizard_for(
        &mut self,
        connection_index: usize,
        database_index: usize,
        schema: Option<String>,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(database) = self.database_name(connection_index, database_index) else {
            return;
        };
        self.start_diagram_wizard(
            WizardStep::Tables,
            Some(connection_index),
            Some(database),
            schema,
            BTreeSet::new(),
            None,
            cx,
        );
    }

    /// A database diagram's Add/Remove Tables: step 2 on its source, with its tables checked.
    pub(super) fn open_diagram_membership(
        &mut self,
        view: &Entity<DiagramView>,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(tab) = self.diagrams.iter().find(|tab| &tab.view == view) else {
            return;
        };
        let tab_id = tab.id;
        let diagram = view.read(cx).diagram();
        let Origin::Database {
            database, schema, ..
        } = diagram.origin.clone()
        else {
            return;
        };
        let Some(connection_index) = self.diagram_source_connection(&diagram.origin) else {
            return;
        };
        let schema_engine = self.driver_supports(connection_index, DriverCapability::Schemas);
        let checked = diagram
            .tables
            .iter()
            .map(|table| {
                if schema_engine {
                    join_table(table.schema.as_deref(), &table.name)
                } else {
                    table.name.clone()
                }
            })
            .collect();
        self.start_diagram_wizard(
            WizardStep::Tables,
            Some(connection_index),
            Some(database),
            schema,
            checked,
            Some(tab_id),
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn start_diagram_wizard(
        &mut self,
        step: WizardStep,
        connection: Option<usize>,
        database: Option<String>,
        schema: Option<String>,
        checked: BTreeSet<String>,
        target: Option<u64>,
        cx: &mut Context<'_, Self>,
    ) {
        let theme = self.theme;
        let weak = cx.weak_entity();
        let combo = |on_pick: fn(&mut AppView, String, &mut Context<'_, AppView>),
                     cx: &mut Context<'_, Self>| {
            let weak = weak.clone();
            cx.new(move |cx| {
                ComboBox::new(theme, Vec::new(), String::new(), 300.0, cx)
                    .full_width()
                    .on_select(Rc::new(move |value: &str, _window, cx| {
                        let value = value.to_string();
                        let _ = weak.update(cx, |app, cx| on_pick(app, value, cx));
                    }))
            })
        };
        let connection_combo = combo(
            |app, value, cx| app.diagram_wizard_set_connection(value.parse().ok(), cx),
            cx,
        );
        let database_combo = combo(
            |app, value, cx| app.diagram_wizard_set_database(Some(value), cx),
            cx,
        );
        let schema_combo = combo(
            |app, value, cx| {
                app.diagram_wizard_set_schema((!value.is_empty()).then_some(value), cx)
            },
            cx,
        );
        let search_app = weak.clone();
        let search_input = cx.new(move |cx| {
            TextInput::new(
                theme,
                String::new(),
                TextInputOptions {
                    placeholder: t!("diagram.wizard_search").to_string().into(),
                    icon: Some("icons/search.svg"),
                    clearable: true,
                    ..TextInputOptions::default()
                },
                cx,
            )
            .on_change(Rc::new(move |text, _window, cx| {
                let text = text.to_string();
                let _ = search_app.update(cx, |app, cx| {
                    if let Some(wizard) = app.diagram_wizard.as_mut() {
                        wizard.search = text;
                    }
                    cx.notify();
                });
            }))
        });
        self.diagram_wizard = Some(DiagramWizard {
            step,
            connection,
            database,
            schema,
            checked,
            search: String::new(),
            include_related: false,
            target,
            connection_combo,
            database_combo,
            schema_combo,
            search_input,
        });
        self.ensure_diagram_wizard_source(cx);
        cx.notify();
    }

    /// Whether the wizard's connection qualifies names with a schema.
    fn diagram_wizard_schema_engine(&self) -> bool {
        self.diagram_wizard
            .as_ref()
            .and_then(|wizard| wizard.connection)
            .is_some_and(|index| self.driver_supports(index, DriverCapability::Schemas))
    }

    /// The wizard's database node, once the connection's databases are loaded.
    fn diagram_wizard_database(&self) -> Option<&DatabaseNode> {
        let wizard = self.diagram_wizard.as_ref()?;
        let database = wizard.database.as_ref()?;
        match &self.connections.get(wizard.connection?)?.databases {
            Loadable::Loaded(databases) => databases.iter().find(|node| &node.name == database),
            _ => None,
        }
    }

    /// Load what the wizard shows and the tree has not loaded yet: the databases, then the
    /// database's tables and schemas. Only an `Idle` list loads, so a failure is not retried in a
    /// loop.
    fn ensure_diagram_wizard_source(&mut self, cx: &mut Context<'_, Self>) {
        let Some(wizard) = self.diagram_wizard.as_ref() else {
            return;
        };
        let Some(connection_index) = wizard.connection else {
            return;
        };
        let database = wizard.database.clone();
        let Some(connection) = self.connection_arc(connection_index) else {
            return;
        };
        if matches!(
            self.connections
                .get(connection_index)
                .map(|node| &node.databases),
            Some(Loadable::Idle)
        ) {
            self.load_databases(connection_index, cx);
            return;
        }
        let Some(database) = database else {
            return;
        };
        let Some(database_index) = self.database_index_by_name(connection_index, &database) else {
            return;
        };
        let schema_engine = self.driver_supports(connection_index, DriverCapability::Schemas);
        let (tables_idle, schemas_idle) = match self.diagram_wizard_database() {
            Some(node) => (
                matches!(node.tables, Loadable::Idle),
                schema_engine && matches!(node.schemas, None | Some(Loadable::Idle)),
            ),
            None => (false, false),
        };
        if tables_idle {
            self.load_tables(
                connection_index,
                database_index,
                connection.clone(),
                database.clone(),
                cx,
            );
        }
        if schemas_idle {
            self.load_schemas(connection_index, database_index, connection, database, cx);
        }
    }

    pub(super) fn diagram_wizard_set_connection(
        &mut self,
        connection: Option<usize>,
        cx: &mut Context<'_, Self>,
    ) {
        if let Some(wizard) = self.diagram_wizard.as_mut()
            && wizard.connection != connection
        {
            wizard.connection = connection;
            wizard.database = None;
            wizard.schema = None;
            wizard.checked.clear();
        }
        self.ensure_diagram_wizard_source(cx);
        cx.notify();
    }

    pub(super) fn diagram_wizard_set_database(
        &mut self,
        database: Option<String>,
        cx: &mut Context<'_, Self>,
    ) {
        if let Some(wizard) = self.diagram_wizard.as_mut()
            && wizard.database != database
        {
            wizard.database = database;
            wizard.schema = None;
            wizard.checked.clear();
        }
        self.ensure_diagram_wizard_source(cx);
        cx.notify();
    }

    pub(super) fn diagram_wizard_set_schema(
        &mut self,
        schema: Option<String>,
        cx: &mut Context<'_, Self>,
    ) {
        if let Some(wizard) = self.diagram_wizard.as_mut()
            && wizard.schema != schema
        {
            wizard.schema = schema;
            wizard.checked.clear();
        }
        cx.notify();
    }

    /// The step 2 list: `None` while the tables load, `Err` when they failed.
    fn diagram_wizard_tables(&self) -> Option<Result<Vec<String>, String>> {
        let wizard = self.diagram_wizard.as_ref()?;
        let schema_engine = self.diagram_wizard_schema_engine();
        match &self.diagram_wizard_database()?.tables {
            Loadable::Loaded(tables) => Some(Ok(scope_tables(
                tables,
                schema_engine,
                wizard.schema.as_deref(),
            ))),
            Loadable::Failed(error) => Some(Err(error.clone())),
            Loadable::Idle | Loadable::Loading => None,
        }
    }

    fn diagram_wizard_visible(&self) -> Vec<String> {
        let search = self
            .diagram_wizard
            .as_ref()
            .map(|wizard| wizard.search.clone())
            .unwrap_or_default();
        match self.diagram_wizard_tables() {
            Some(Ok(tables)) => filter_tables(&tables, &search),
            _ => Vec::new(),
        }
    }

    fn diagram_wizard_check_visible(&mut self, on: bool, cx: &mut Context<'_, Self>) {
        let visible = self.diagram_wizard_visible();
        if let Some(wizard) = self.diagram_wizard.as_mut() {
            set_checked(&mut wizard.checked, &visible, on);
        }
        cx.notify();
    }

    fn diagram_wizard_toggle(&mut self, name: &str, cx: &mut Context<'_, Self>) {
        if let Some(wizard) = self.diagram_wizard.as_mut()
            && !wizard.checked.remove(name)
        {
            wizard.checked.insert(name.to_string());
        }
        cx.notify();
    }

    fn diagram_wizard_can_next(&self) -> bool {
        self.diagram_wizard.as_ref().is_some_and(|wizard| {
            wizard
                .connection
                .is_some_and(|index| self.connection_arc(index).is_some())
                && wizard.database.is_some()
        })
    }

    fn diagram_wizard_next(&mut self, cx: &mut Context<'_, Self>) {
        if !self.diagram_wizard_can_next() {
            return;
        }
        if let Some(wizard) = self.diagram_wizard.as_mut() {
            wizard.step = WizardStep::Tables;
        }
        self.ensure_diagram_wizard_source(cx);
        cx.notify();
    }

    fn diagram_wizard_back(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(wizard) = self.diagram_wizard.as_mut()
            && wizard.target.is_none()
        {
            wizard.step = WizardStep::Source;
        }
        cx.notify();
    }

    pub(super) fn cancel_diagram_wizard(&mut self, cx: &mut Context<'_, Self>) {
        self.diagram_wizard = None;
        cx.notify();
    }

    /// Create (or apply Add/Remove Tables): close the wizard and load the chosen tables.
    fn confirm_diagram_wizard(&mut self, cx: &mut Context<'_, Self>) {
        let available = match self.diagram_wizard_tables() {
            Some(Ok(tables)) => tables,
            _ => Vec::new(),
        };
        let schema_engine = self.diagram_wizard_schema_engine();
        let Some(wizard) = self.diagram_wizard.as_ref() else {
            return;
        };
        if wizard.checked.is_empty() {
            return;
        }
        let (Some(connection_index), Some(database)) = (wizard.connection, wizard.database.clone())
        else {
            return;
        };
        let Some(node) = self.connections.get(connection_index) else {
            return;
        };
        let request = DiagramLoadRequest {
            profile_id: node.profile.id.clone(),
            database,
            schema: wizard.schema.clone(),
            schema_engine,
            tables: wizard.checked.iter().cloned().collect(),
            available,
            include_related: wizard.include_related,
        };
        let target = wizard.target;
        self.diagram_wizard = None;
        match target
            .and_then(|tab_id| self.diagrams.iter().find(|tab| tab.id == tab_id))
            .map(|tab| tab.view.clone())
        {
            Some(view) => self.update_database_diagram(view, request, cx),
            None if target.is_none() => self.create_database_diagram(request, cx),
            None => {}
        }
        cx.notify();
    }

    /// Bring the combos in line with the wizard and the tree (called while the dialog renders,
    /// so a list the tree finishes loading shows up). Picks the first database / keeps "all
    /// schemas" when nothing is chosen yet.
    fn sync_diagram_wizard(&mut self, cx: &mut Context<'_, Self>) {
        let connections = self.diagram_wizard_connections();
        let connection_options: Vec<ComboOption> = connections
            .iter()
            .filter_map(|&index| {
                let node = self.connections.get(index)?;
                Some(ComboOption::new(
                    index.to_string(),
                    node.profile.name.clone(),
                ))
            })
            .collect();
        let databases: Vec<String> = self
            .diagram_wizard
            .as_ref()
            .and_then(|wizard| wizard.connection)
            .and_then(|index| match &self.connections.get(index)?.databases {
                Loadable::Loaded(databases) => {
                    Some(databases.iter().map(|node| node.name.clone()).collect())
                }
                _ => None,
            })
            .unwrap_or_default();
        if let Some(wizard) = self.diagram_wizard.as_ref()
            && wizard.database.is_none()
            && let Some(first) = databases.first().cloned()
        {
            self.diagram_wizard_set_database(Some(first), cx);
        }
        let mut schema_options = vec![ComboOption::new(
            String::new(),
            t!("diagram.wizard_all_schemas").to_string(),
        )];
        if let Some(node) = self.diagram_wizard_database() {
            schema_options.extend(
                super::sidebar::database_schemas(node)
                    .into_iter()
                    .map(ComboOption::plain),
            );
        }
        let Some(wizard) = self.diagram_wizard.as_ref() else {
            return;
        };
        let connection = wizard
            .connection
            .map(|index| index.to_string())
            .unwrap_or_default();
        let database = wizard.database.clone().unwrap_or_default();
        let schema = wizard.schema.clone().unwrap_or_default();
        let connection_combo = wizard.connection_combo.clone();
        let database_combo = wizard.database_combo.clone();
        let schema_combo = wizard.schema_combo.clone();
        connection_combo.update(cx, |combo, cx| {
            combo.set_options(connection_options, cx);
            combo.set_selected(connection, cx);
        });
        database_combo.update(cx, |combo, cx| {
            combo.set_options(databases.into_iter().map(ComboOption::plain).collect(), cx);
            combo.set_selected(database, cx);
        });
        schema_combo.update(cx, |combo, cx| {
            combo.set_placeholder(t!("diagram.wizard_all_schemas").to_string(), cx);
            combo.set_options(schema_options, cx);
            combo.set_selected(schema, cx);
        });
    }

    fn diagram_wizard_body(&mut self, cx: &mut Context<'_, Self>) -> AnyElement {
        self.sync_diagram_wizard(cx);
        let theme = self.theme;
        let Some(wizard) = self.diagram_wizard.as_ref() else {
            return div().into_any_element();
        };
        let label = |text: String| {
            div()
                .w(px(90.0))
                .flex_none()
                .text_size(px(12.0))
                .child(text)
        };
        let row = |name: String, control: AnyElement| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(label(name))
                .child(div().flex_1().min_w(px(0.0)).child(control))
        };
        let muted = |text: String| {
            div()
                .text_size(px(12.0))
                .text_color(rgb(theme.text_muted))
                .child(text)
        };

        if wizard.step == WizardStep::Source {
            let mut body = div().flex().flex_col().gap_2();
            if self.diagram_wizard_connections().is_empty() {
                return body
                    .child(muted(t!("diagram.wizard_no_connections").to_string()))
                    .into_any_element();
            }
            body = body
                .child(row(
                    t!("diagram.wizard_connection").to_string(),
                    wizard.connection_combo.clone().into_any_element(),
                ))
                .child(row(
                    t!("diagram.wizard_database").to_string(),
                    wizard.database_combo.clone().into_any_element(),
                ));
            if self.diagram_wizard_schema_engine() {
                body = body.child(row(
                    t!("diagram.wizard_schema").to_string(),
                    wizard.schema_combo.clone().into_any_element(),
                ));
            }
            return body.into_any_element();
        }

        let source = [
            wizard
                .connection
                .and_then(|index| self.connections.get(index))
                .map(|node| node.profile.name.clone()),
            wizard.database.clone(),
            wizard.schema.clone(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" / ");
        let checked = wizard.checked.clone();
        let include_related = wizard.include_related;
        let search_input = wizard.search_input.clone();
        let schema_engine = self.diagram_wizard_schema_engine();
        let schema = wizard.schema.clone();
        let tables = self.diagram_wizard_tables();
        let visible = self.diagram_wizard_visible();

        let mut list = div()
            .id("diagram-wizard-tables")
            .flex()
            .flex_col()
            .h(px(260.0))
            .overflow_y_scroll()
            .border_1()
            .border_color(rgb(theme.border))
            .rounded_md()
            .p_1();
        match &tables {
            None => list = list.child(muted(t!("common.loading").to_string())),
            Some(Err(error)) => list = list.child(muted(error.clone())),
            Some(Ok(_)) if visible.is_empty() => {
                list = list.child(muted(t!("diagram.wizard_no_tables").to_string()))
            }
            Some(Ok(_)) => {
                for (index, name) in visible.iter().enumerate() {
                    let shown = if schema_engine && schema.is_some() {
                        split_table(name, true).1
                    } else {
                        name.clone()
                    };
                    let toggle = name.clone();
                    list = list.child(
                        div()
                            .id(("diagram-wizard-table", index))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px_1()
                            .h(px(22.0))
                            .flex_none()
                            .rounded_sm()
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.diagram_wizard_toggle(&toggle, cx)
                            }))
                            .child(checkbox_box(checked.contains(name), theme))
                            .child(div().truncate().child(shown)),
                    );
                }
            }
        }
        let total = match &tables {
            Some(Ok(tables)) => tables.len(),
            _ => 0,
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(muted(source))
            .child(div().w_full().h(px(26.0)).child(search_input))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(ui::popup_button(
                        "diagram-wizard-all",
                        t!("diagram.wizard_all").to_string(),
                        false,
                        theme,
                        cx.listener(|this, _, _, cx| this.diagram_wizard_check_visible(true, cx)),
                    ))
                    .child(ui::popup_button(
                        "diagram-wizard-none",
                        t!("diagram.wizard_none").to_string(),
                        false,
                        theme,
                        cx.listener(|this, _, _, cx| this.diagram_wizard_check_visible(false, cx)),
                    ))
                    .child(div().flex_1())
                    .child(muted(
                        t!(
                            "diagram.wizard_checked",
                            checked = checked.len(),
                            total = total
                        )
                        .to_string(),
                    )),
            )
            .child(list)
            .child(
                div()
                    .id("diagram-wizard-related")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(wizard) = this.diagram_wizard.as_mut() {
                            wizard.include_related = !wizard.include_related;
                        }
                        cx.notify();
                    }))
                    .child(checkbox_box(include_related, theme))
                    .child(t!("diagram.wizard_include_related").to_string()),
            )
            .into_any_element()
    }

    fn diagram_wizard_footer(&mut self, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let Some(wizard) = self.diagram_wizard.as_ref() else {
            return div().into_any_element();
        };
        let kind = |enabled: bool, primary: bool| match (enabled, primary) {
            (false, _) => ButtonKind::Disabled,
            (true, true) => ButtonKind::Default,
            (true, false) => ButtonKind::Normal,
        };
        let mut footer = div().flex().flex_row().justify_end().gap_2().w_full();
        if wizard.step == WizardStep::Tables && wizard.target.is_none() {
            footer = footer.child(ui::button(
                "diagram-wizard-back",
                t!("diagram.wizard_back").to_string(),
                ButtonKind::Normal,
                theme,
                cx.listener(|this, _, _, cx| this.diagram_wizard_back(cx)),
            ));
        }
        footer = footer.child(ui::button(
            "diagram-wizard-cancel",
            t!("form.cancel").to_string(),
            ButtonKind::Normal,
            theme,
            cx.listener(|this, _, _, cx| this.cancel_diagram_wizard(cx)),
        ));
        footer = match wizard.step {
            WizardStep::Source => footer.child(ui::button(
                "diagram-wizard-next",
                t!("diagram.wizard_next").to_string(),
                kind(self.diagram_wizard_can_next(), true),
                theme,
                cx.listener(|this, _, _, cx| this.diagram_wizard_next(cx)),
            )),
            WizardStep::Tables => footer.child(ui::button(
                "diagram-wizard-create",
                if wizard.target.is_some() {
                    t!("form.ok").to_string()
                } else {
                    t!("diagram.wizard_create").to_string()
                },
                kind(!wizard.checked.is_empty(), true),
                theme,
                cx.listener(|this, _, _, cx| this.confirm_diagram_wizard(cx)),
            )),
        };
        footer.into_any_element()
    }

    /// The wizard (a `Root` dialog, opened by `sync_dialog`).
    pub(super) fn open_diagram_wizard_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let app = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let (step, editing) = app
                .read(cx)
                .diagram_wizard
                .as_ref()
                .map(|wizard| (wizard.step, wizard.target.is_some()))
                .unwrap_or((WizardStep::Source, false));
            let title = match (step, editing) {
                (_, true) => t!("diagram.add_remove_tables").to_string(),
                (WizardStep::Source, false) => t!("diagram.wizard_source_title").to_string(),
                (WizardStep::Tables, false) => t!("diagram.wizard_tables_title").to_string(),
            };
            let footer = app.update(cx, |app, cx| app.diagram_wizard_footer(cx));
            let content_app = app.clone();
            let ok_app = app.downgrade();
            let cancel_app = app.downgrade();
            let close_app = app.downgrade();
            dialog
                .entrance(DIALOG_ENTRANCE)
                .title(title)
                .w(px(460.0))
                .centered()
                .content(move |content, _window, cx| {
                    content.child(content_app.update(cx, |app, cx| app.diagram_wizard_body(cx)))
                })
                .footer(footer)
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t!("form.ok").to_string())
                        .cancel_text(t!("form.cancel").to_string())
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            let _ = ok_app.update(cx, |app, cx| {
                                match app.diagram_wizard.as_ref().map(|wizard| wizard.step) {
                                    Some(WizardStep::Source) => app.diagram_wizard_next(cx),
                                    Some(WizardStep::Tables) => app.confirm_diagram_wizard(cx),
                                    None => {}
                                }
                            });
                            false
                        })
                        .on_cancel(move |_, _, cx| {
                            let _ = cancel_app.update(cx, |app, cx| app.cancel_diagram_wizard(cx));
                            true
                        }),
                )
                .on_close(move |_, _, cx| {
                    let _ = close_app.update(cx, |app, cx| app.cancel_diagram_wizard(cx));
                })
        });
    }
}

#[cfg(test)]
mod tests {
    use rustgrid_core::{ForeignKeyDef, TableSchema};
    use rustgrid_diagram::{
        Cardinality, DiagramColumn, DiagramTable, Endpoint, History, Origin, Point, Relation,
    };

    use super::*;

    fn info(name: &str, kind: ObjectKind) -> TableInfo {
        TableInfo {
            name: name.into(),
            kind,
            updatable: false,
        }
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| name.to_string()).collect()
    }

    fn schema_with_fks(targets: &[(&str, &str)]) -> TableSchema {
        TableSchema {
            foreign_keys: targets
                .iter()
                .map(|(schema, table)| ForeignKeyDef {
                    name: format!("fk_{table}"),
                    columns: vec![format!("{table}_id")],
                    referenced_schema: schema.to_string(),
                    referenced_table: table.to_string(),
                    referenced_columns: vec!["id".into()],
                    ..ForeignKeyDef::default()
                })
                .collect(),
            ..TableSchema::default()
        }
    }

    #[test]
    fn diagram_wizard_lists_tables_of_the_scope_only() {
        let tables = vec![
            info("public.users", ObjectKind::Table),
            info("public.active_users", ObjectKind::View),
            info("sales.orders", ObjectKind::Table),
            info("public.accounts", ObjectKind::Table),
        ];
        assert_eq!(
            scope_tables(&tables, true, Some("public")),
            names(&["public.accounts", "public.users"])
        );
        assert_eq!(
            scope_tables(&tables, true, None),
            names(&["public.accounts", "public.users", "sales.orders"])
        );
        // A schema-less engine ignores the dot.
        let flat = vec![info("a.b", ObjectKind::Table), info("c", ObjectKind::Table)];
        assert_eq!(scope_tables(&flat, false, None), names(&["a.b", "c"]));
    }

    #[test]
    fn diagram_wizard_search_filters_case_insensitively() {
        let tables = names(&["Orders", "order_items", "users"]);
        assert_eq!(
            filter_tables(&tables, " ORDER "),
            names(&["Orders", "order_items"])
        );
        assert_eq!(filter_tables(&tables, ""), tables);
        assert!(filter_tables(&tables, "zzz").is_empty());
    }

    #[test]
    fn diagram_wizard_all_and_none_touch_only_the_visible_tables() {
        let mut checked: BTreeSet<String> = names(&["hidden"]).into_iter().collect();
        let visible = names(&["a", "b"]);
        set_checked(&mut checked, &visible, true);
        assert_eq!(checked, names(&["a", "b", "hidden"]).into_iter().collect());
        set_checked(&mut checked, &visible, false);
        assert_eq!(checked, names(&["hidden"]).into_iter().collect());
    }

    #[test]
    fn diagram_wizard_names_split_and_join() {
        assert_eq!(
            split_table("public.users", true),
            (Some("public".into()), "users".into())
        );
        assert_eq!(
            split_table("public.users", false),
            (None, "public.users".into())
        );
        assert_eq!(split_table("users", true), (None, "users".into()));
        assert_eq!(join_table(Some("s"), "t"), "s.t");
        assert_eq!(join_table(None, "t"), "t");
    }

    #[test]
    fn diagram_related_tables_follow_one_fk_hop() {
        // orders -> customers -> regions; orders -> sales.products (cross-schema).
        let available = names(&[
            "public.customers",
            "public.orders",
            "public.regions",
            "sales.products",
        ]);
        let selected: BTreeSet<String> = names(&["public.orders"]).into_iter().collect();
        let loaded = vec![(
            "public.orders".to_string(),
            schema_with_fks(&[("", "customers"), ("sales", "products"), ("", "missing")]),
        )];
        // One hop only: regions (two hops away) is not added; a target outside the list is
        // skipped.
        assert_eq!(
            related_tables(&loaded, true, &available, &selected),
            names(&["public.customers", "sales.products"])
        );
        // A target already selected is not repeated.
        let selected: BTreeSet<String> = names(&["public.orders", "public.customers"])
            .into_iter()
            .collect();
        assert_eq!(
            related_tables(&loaded, true, &available, &selected),
            names(&["sales.products"])
        );
        // Schema-less engines match the bare name.
        let loaded = vec![("orders".to_string(), schema_with_fks(&[("", "customers")]))];
        assert_eq!(
            related_tables(
                &loaded,
                false,
                &names(&["customers", "orders"]),
                &BTreeSet::new()
            ),
            names(&["customers"])
        );
    }

    fn table(id: u64, name: &str, x: f32) -> DiagramTable {
        DiagramTable {
            id,
            name: name.into(),
            schema: None,
            columns: vec![DiagramColumn {
                name: "id".into(),
                data_type: "int".into(),
                primary_key: true,
                not_null: true,
                hidden: false,
            }],
            pos: Point { x, y: 0.0 },
        }
    }

    fn relation(id: u64, from: u64, to: u64) -> Relation {
        Relation {
            id,
            from: Endpoint {
                table: from,
                columns: vec!["x".into()],
            },
            to: Endpoint {
                table: to,
                columns: vec!["id".into()],
            },
            cardinality: Cardinality::OneToMany,
            name: format!("r{id}"),
        }
    }

    #[test]
    fn diagram_add_remove_is_one_history_entry_and_cascades() {
        let origin = Origin::Database {
            profile_id: "p".into(),
            database: "db".into(),
            schema: None,
        };
        let mut before = Diagram::new("d", origin);
        before.tables = vec![
            table(1, "a", 0.0),
            table(2, "b", 300.0),
            table(3, "c", 600.0),
        ];
        // a -> b, c -> a, b -> c
        before.relations = vec![relation(10, 1, 2), relation(11, 3, 1), relation(12, 2, 3)];

        // Keep a and c, drop b, add d (referenced by the kept a).
        let keep: BTreeSet<(Option<String>, String)> = ["a", "c", "d"]
            .into_iter()
            .map(|name| (None, name.to_string()))
            .collect();
        let entries: Vec<SchemaEntry> = vec![
            (None, "a".into(), schema_with_fks(&[("", "d")])),
            (None, "c".into(), schema_with_fks(&[])),
            (None, "d".into(), schema_with_fks(&[])),
        ];
        let after = apply_table_membership(&before, &keep, entries);

        let mut tables: Vec<&str> = after.tables.iter().map(|t| t.name.as_str()).collect();
        tables.sort();
        assert_eq!(tables, vec!["a", "c", "d"]);
        // b's relationships went with it; c -> a stays; the new a -> d is connected.
        let d = after.tables.iter().find(|t| t.name == "d").unwrap();
        assert!(
            after
                .relations
                .iter()
                .all(|r| r.from.table != 2 && r.to.table != 2)
        );
        assert!(after.relations.iter().any(|r| r.id == 11));
        assert!(
            after
                .relations
                .iter()
                .any(|r| r.from.table == 1 && r.to.table == d.id)
        );
        // Kept tables keep their positions; the new one sits right of them.
        assert_eq!(after.table(1).unwrap().pos, before.table(1).unwrap().pos);
        assert_eq!(after.table(3).unwrap().pos, before.table(3).unwrap().pos);
        assert!(d.pos.x > 600.0);

        // Applied as one snapshot: a single undo restores the whole previous membership.
        let mut history = History::new();
        history.record(before.clone());
        let restored = history.undo(after).unwrap();
        assert_eq!(restored, before);
        assert!(!history.can_undo());
    }
}
