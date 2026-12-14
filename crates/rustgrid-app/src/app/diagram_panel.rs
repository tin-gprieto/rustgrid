//! The free diagram's property panel: a right-docked column beside the canvas that edits the
//! selected table (name, columns, New Relationship), relationship (cardinality, name, columns,
//! delete) or note (its multi-line text). Every committed field is one history entry, through [`DiagramView::apply_edit`].

use std::collections::HashMap;

use rustgrid_diagram::{
    Cardinality, Diagram, DiagramColumn, DiagramTable, Endpoint, History, Relation,
};

use super::diagram_view::{DiagramView, table_title};
use super::*;

/// The type suggestions of a column's type picker.
const COMMON_TYPES: [&str; 14] = [
    "integer",
    "bigint",
    "smallint",
    "decimal(10,2)",
    "numeric",
    "real",
    "boolean",
    "char(1)",
    "varchar(255)",
    "text",
    "date",
    "time",
    "timestamp",
    "uuid",
];

/// One model edit the panel (or a relationship drag) commits.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum DiagramEdit {
    RenameTable {
        table: u64,
        name: String,
    },
    RenameColumn {
        table: u64,
        column: usize,
        name: String,
    },
    SetColumnType {
        table: u64,
        column: usize,
        data_type: String,
    },
    TogglePrimaryKey {
        table: u64,
        column: usize,
    },
    ToggleNotNull {
        table: u64,
        column: usize,
    },
    AddColumn {
        table: u64,
    },
    RemoveColumn {
        table: u64,
        column: usize,
    },
    MoveColumn {
        table: u64,
        column: usize,
        up: bool,
    },
    AddRelation {
        from: Endpoint,
        to: Endpoint,
    },
    SetCardinality {
        relation: u64,
        cardinality: Cardinality,
    },
    RenameRelation {
        relation: u64,
        name: String,
    },
    SetRelationColumns {
        relation: u64,
        /// `true` for the `from` (referencing) side.
        from_side: bool,
        columns: Vec<String>,
    },
    DeleteRelation {
        relation: u64,
    },
    SetNoteText {
        note: u64,
        text: String,
    },
    /// Show or hide a column in its table's box. The only column edit a database diagram takes.
    ToggleColumnHidden {
        table: u64,
        column: usize,
    },
}

/// Rename `old` to `new` in every relationship endpoint on `table`.
fn rename_in_relations(relations: &mut [Relation], table: u64, old: &str, new: &str) {
    for relation in relations {
        for endpoint in [&mut relation.from, &mut relation.to] {
            if endpoint.table == table {
                for column in &mut endpoint.columns {
                    if column == old {
                        *column = new.to_string();
                    }
                }
            }
        }
    }
}

fn table_mut(tables: &mut [DiagramTable], id: u64) -> Option<&mut DiagramTable> {
    tables.iter_mut().find(|table| table.id == id)
}

/// Apply `edit` to `diagram`. Returns the id of a relationship it created. An edit that does not
/// apply (an empty name, a missing table, ...) leaves the diagram unchanged.
pub(super) fn apply_edit(diagram: &mut Diagram, edit: DiagramEdit) -> Option<u64> {
    let next_id = diagram.next_id();
    let Diagram {
        tables,
        relations,
        notes,
        ..
    } = diagram;
    match edit {
        DiagramEdit::RenameTable { table, name } => {
            let name = name.trim();
            if let Some(table) = table_mut(tables, table)
                && !name.is_empty()
            {
                table.name = name.to_string();
            }
        }
        DiagramEdit::RenameColumn {
            table,
            column,
            name,
        } => {
            let name = name.trim();
            if let Some(table) = table_mut(tables, table)
                && !name.is_empty()
                && !table
                    .columns
                    .iter()
                    .enumerate()
                    .any(|(i, c)| i != column && c.name == name)
                && let Some(entry) = table.columns.get_mut(column)
            {
                let old = std::mem::replace(&mut entry.name, name.to_string());
                rename_in_relations(relations, table.id, &old, name);
            }
        }
        DiagramEdit::SetColumnType {
            table,
            column,
            data_type,
        } => {
            if let Some(entry) =
                table_mut(tables, table).and_then(|table| table.columns.get_mut(column))
            {
                entry.data_type = data_type.trim().to_string();
            }
        }
        DiagramEdit::TogglePrimaryKey { table, column } => {
            if let Some(entry) =
                table_mut(tables, table).and_then(|table| table.columns.get_mut(column))
            {
                entry.primary_key = !entry.primary_key;
                // A key column is NOT NULL.
                entry.not_null |= entry.primary_key;
            }
        }
        DiagramEdit::ToggleColumnHidden { table, column } => {
            if let Some(entry) =
                table_mut(tables, table).and_then(|table| table.columns.get_mut(column))
            {
                entry.hidden = !entry.hidden;
            }
        }
        DiagramEdit::ToggleNotNull { table, column } => {
            if let Some(entry) =
                table_mut(tables, table).and_then(|table| table.columns.get_mut(column))
                && !entry.primary_key
            {
                entry.not_null = !entry.not_null;
            }
        }
        DiagramEdit::AddColumn { table } => {
            if let Some(table) = table_mut(tables, table) {
                let name = (1..)
                    .map(|n| format!("column{n}"))
                    .find(|name| table.columns.iter().all(|column| &column.name != name))
                    .unwrap_or_default();
                table.columns.push(DiagramColumn {
                    name,
                    data_type: "varchar(255)".into(),
                    primary_key: false,
                    not_null: false,
                    hidden: false,
                });
            }
        }
        DiagramEdit::RemoveColumn { table, column } => {
            if let Some(entry) = table_mut(tables, table)
                && column < entry.columns.len()
            {
                let removed = entry.columns.remove(column);
                let id = entry.id;
                for relation in relations.iter_mut() {
                    for endpoint in [&mut relation.from, &mut relation.to] {
                        if endpoint.table == id {
                            endpoint.columns.retain(|name| name != &removed.name);
                        }
                    }
                }
                // A relationship left without a column on either side no longer joins anything.
                relations.retain(|relation| {
                    !relation.from.columns.is_empty() && !relation.to.columns.is_empty()
                });
            }
        }
        DiagramEdit::MoveColumn { table, column, up } => {
            if let Some(table) = table_mut(tables, table) {
                let target = if up {
                    column.checked_sub(1)
                } else {
                    Some(column + 1)
                };
                if let Some(target) = target
                    && column < table.columns.len()
                    && target < table.columns.len()
                {
                    table.columns.swap(column, target);
                }
            }
        }
        DiagramEdit::AddRelation { from, to } => {
            let name_of = |id: u64| {
                tables
                    .iter()
                    .find(|table| table.id == id)
                    .map(|table| table.name.clone())
            };
            let (Some(from_name), Some(to_name)) = (name_of(from.table), name_of(to.table)) else {
                return None;
            };
            if from.columns.is_empty() || to.columns.is_empty() {
                return None;
            }
            relations.push(Relation {
                id: next_id,
                from,
                to,
                cardinality: Cardinality::OneToMany,
                name: format!("fk_{from_name}_{to_name}"),
            });
            return Some(next_id);
        }
        DiagramEdit::SetCardinality {
            relation,
            cardinality,
        } => {
            if let Some(relation) = relations.iter_mut().find(|r| r.id == relation) {
                relation.cardinality = cardinality;
            }
        }
        DiagramEdit::RenameRelation { relation, name } => {
            if let Some(relation) = relations.iter_mut().find(|r| r.id == relation) {
                relation.name = name.trim().to_string();
            }
        }
        DiagramEdit::SetRelationColumns {
            relation,
            from_side,
            columns,
        } => {
            if let Some(relation) = relations.iter_mut().find(|r| r.id == relation)
                && !columns.is_empty()
            {
                let endpoint = if from_side {
                    &mut relation.from
                } else {
                    &mut relation.to
                };
                endpoint.columns = columns;
            }
        }
        DiagramEdit::DeleteRelation { relation } => {
            relations.retain(|r| r.id != relation);
        }
        DiagramEdit::SetNoteText { note, text } => {
            if let Some(note) = notes.iter_mut().find(|n| n.id == note) {
                note.text = rustgrid_diagram::clean_note_text(&text);
            }
        }
    }
    None
}

/// Apply `edit` and record it as exactly one history entry when it changed the diagram. Returns
/// whether it did, and the id of a relationship it created.
pub(super) fn commit_edit(
    diagram: &mut Diagram,
    history: &mut History,
    edit: DiagramEdit,
) -> (bool, Option<u64>) {
    let before = diagram.clone();
    let created = apply_edit(diagram, edit);
    if *diagram == before {
        return (false, None);
    }
    history.record(before);
    (true, created)
}

/// A text field of the panel, with the item it edits (so a late commit never lands on another
/// table after the selection moved).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum PanelField {
    TableName(u64),
    ColumnName(u64, usize),
    ColumnType(u64, usize),
    RelationName(u64),
    NoteText(u64),
}

impl PanelField {
    /// The edit that commits `text` into this field.
    fn edit(self, text: String) -> DiagramEdit {
        match self {
            PanelField::TableName(table) => DiagramEdit::RenameTable { table, name: text },
            PanelField::ColumnName(table, column) => DiagramEdit::RenameColumn {
                table,
                column,
                name: text,
            },
            PanelField::ColumnType(table, column) => DiagramEdit::SetColumnType {
                table,
                column,
                data_type: text,
            },
            PanelField::RelationName(relation) => DiagramEdit::RenameRelation {
                relation,
                name: text,
            },
            PanelField::NoteText(note) => DiagramEdit::SetNoteText { note, text },
        }
    }
}

/// What the panel's fields were built for. The fields are rebuilt when it changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelKey {
    Table { id: u64, columns: usize },
    Relation { id: u64 },
    Note { id: u64 },
}

/// One column row's fields.
struct ColumnFields {
    name: Entity<TextInput>,
    data_type: Entity<TextInput>,
    types: Entity<ComboBox>,
}

/// The sub-tabs of a free diagram's table panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum PanelTab {
    #[default]
    Columns,
    Relationships,
}

/// The panel's state: the field entities of the current selection and the typed text not yet
/// committed.
#[derive(Default)]
pub(super) struct DiagramPanel {
    key: Option<PanelKey>,
    synced_revision: Option<u64>,
    /// A focused field was skipped by the last sync, so the next render syncs again.
    stale: bool,
    /// Focus the table name field, or a note's text, on the next render (New Table / New Note,
    /// double-click on a table or a note).
    pub(super) focus_name: bool,
    /// The table panel's sub-tab; kept while the selection moves.
    tab: PanelTab,
    /// Typed text by field, committed on Enter/blur (or before any other edit).
    drafts: HashMap<PanelField, String>,
    /// The table's or the relationship's name.
    name: Option<Entity<TextInput>>,
    columns: Vec<ColumnFields>,
    /// New Relationship: this table's column, the referenced table and its column.
    new_source: Option<Entity<ComboBox>>,
    new_table: Option<Entity<ComboBox>>,
    new_column: Option<Entity<ComboBox>>,
    pick_source: String,
    pick_table: Option<u64>,
    pick_column: String,
    /// Relationship mode.
    cardinality: Option<Entity<ComboBox>>,
    from_columns: Option<Entity<ComboBox>>,
    to_columns: Option<Entity<ComboBox>>,
    /// Note mode: the multi-line text.
    note_text: Option<Entity<ui::TextArea>>,
}

fn cardinality_value(cardinality: Cardinality) -> &'static str {
    match cardinality {
        Cardinality::OneToOne => "1:1",
        Cardinality::OneToMany => "1:N",
        Cardinality::ManyToMany => "N:M",
    }
}

fn parse_cardinality(value: &str) -> Cardinality {
    match value {
        "1:1" => Cardinality::OneToOne,
        "N:M" => Cardinality::ManyToMany,
        _ => Cardinality::OneToMany,
    }
}

fn column_options(table: Option<&DiagramTable>) -> Vec<ComboOption> {
    table
        .map(|table| {
            table
                .columns
                .iter()
                .map(|column| ComboOption::plain(column.name.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// A referenced column to start from: the first primary-key column, else the first column.
fn default_target_column(table: &DiagramTable) -> String {
    table
        .columns
        .iter()
        .find(|column| column.primary_key)
        .or_else(|| table.columns.first())
        .map(|column| column.name.clone())
        .unwrap_or_default()
}

/// A referencing column to start from: the first non-key column, else the first column.
fn default_source_column(table: &DiagramTable) -> String {
    table
        .columns
        .iter()
        .find(|column| !column.primary_key)
        .or_else(|| table.columns.first())
        .map(|column| column.name.clone())
        .unwrap_or_default()
}

impl DiagramView {
    /// The panel's key for the current selection: one table, relationship or note of a free
    /// diagram, or one table of a database diagram.
    fn panel_key(&self) -> Option<PanelKey> {
        let diagram = self.diagram();
        if self.selection().len() != 1 {
            return None;
        }
        let id = *self.selection().first()?;
        // A database diagram's panel is only the selected table's column list.
        if !diagram.is_editable() {
            return diagram.table(id).map(|table| PanelKey::Table {
                id,
                columns: table.columns.len(),
            });
        }
        if let Some(table) = diagram.table(id) {
            return Some(PanelKey::Table {
                id,
                columns: table.columns.len(),
            });
        }
        if diagram.note(id).is_some() {
            return Some(PanelKey::Note { id });
        }
        diagram
            .relations
            .iter()
            .any(|relation| relation.id == id)
            .then_some(PanelKey::Relation { id })
    }

    /// Commit every typed but uncommitted field (each one history entry).
    pub(super) fn flush_panel_drafts(&mut self, cx: &mut Context<'_, Self>) {
        let drafts: Vec<(PanelField, String)> = self.panel.drafts.drain().collect();
        let mut refused = false;
        for (field, text) in drafts {
            if !self.commit_edit_now(field.edit(text), cx) {
                refused = true;
            }
        }
        // A refused draft (an empty or duplicate name, e.g. flushed by Ctrl+S while the field
        // still has focus) is already drained: resync the fields so they show the model's value.
        if refused {
            self.panel.stale = true;
            cx.notify();
        }
    }

    /// Enter / blur on a field: commit what was typed into it.
    fn commit_panel_field(&mut self, field: PanelField, cx: &mut Context<'_, Self>) {
        let Some(text) = self.panel.drafts.remove(&field) else {
            return;
        };
        if !self.commit_edit_now(field.edit(text), cx) {
            // Refused (an empty name): put the model's value back once the field lets go.
            self.panel.stale = true;
            cx.notify();
        }
    }

    fn panel_text_input(
        &self,
        field: PanelField,
        text: String,
        cx: &mut Context<'_, Self>,
    ) -> Entity<TextInput> {
        let theme = self.theme();
        let weak = cx.weak_entity();
        cx.new(move |cx| {
            let change = weak.clone();
            let submit = weak.clone();
            TextInput::new(theme, text, TextInputOptions::default(), cx)
                .on_change(Rc::new(move |text, _window, cx| {
                    let text = text.to_string();
                    // Staged only: no notify, so typing never re-renders the canvas.
                    let _ = change.update(cx, |view, _| {
                        view.panel.drafts.insert(field, text);
                    });
                }))
                .on_submit(Rc::new(move |_window, cx| {
                    let _ = submit.update(cx, |view, cx| view.commit_panel_field(field, cx));
                }))
                .on_blur(Rc::new(move |_window, cx| {
                    let _ = weak.update(cx, |view, cx| view.commit_panel_field(field, cx));
                }))
        })
    }

    /// A note's multi-line text: staged per keystroke, committed on blur (one history entry).
    fn panel_note_area(
        &self,
        note: u64,
        text: String,
        cx: &mut Context<'_, Self>,
    ) -> Entity<ui::TextArea> {
        let theme = self.theme();
        let field = PanelField::NoteText(note);
        let weak = cx.weak_entity();
        cx.new(move |cx| {
            let change = weak.clone();
            ui::TextArea::new(theme, text, ui::TextAreaOptions::default(), cx)
                .on_change(Rc::new(move |text, _window, cx| {
                    let text = text.to_string();
                    let _ = change.update(cx, |view, _| {
                        view.panel.drafts.insert(field, text);
                    });
                }))
                .on_blur(Rc::new(move |_window, cx| {
                    let _ = weak.update(cx, |view, cx| view.commit_panel_field(field, cx));
                }))
        })
    }

    fn panel_combo(
        &self,
        options: Vec<ComboOption>,
        selected: String,
        on_pick: impl Fn(&mut DiagramView, String, &mut Context<'_, DiagramView>) + 'static,
        cx: &mut Context<'_, Self>,
    ) -> Entity<ComboBox> {
        let theme = self.theme();
        let weak = cx.weak_entity();
        let on_pick = Rc::new(on_pick);
        cx.new(move |cx| {
            ComboBox::new(theme, options, selected, 200.0, cx)
                .full_width()
                .on_select(Rc::new(move |value: &str, _window, cx| {
                    let value = value.to_string();
                    let on_pick = on_pick.clone();
                    let _ = weak.update(cx, move |view, cx| on_pick(view, value, cx));
                }))
        })
    }

    fn panel_columns_combo(
        &self,
        relation: u64,
        from_side: bool,
        cx: &mut Context<'_, Self>,
    ) -> Entity<ComboBox> {
        let theme = self.theme();
        let weak = cx.weak_entity();
        cx.new(move |cx| {
            ComboBox::new(theme, Vec::new(), String::new(), 200.0, cx)
                .multiple(true)
                .full_width()
                .on_select_many(Rc::new(move |values: &[String], _window, cx| {
                    let columns = values.to_vec();
                    let _ = weak.update(cx, move |view, cx| {
                        view.flush_panel_drafts(cx);
                        let edit = DiagramEdit::SetRelationColumns {
                            relation,
                            from_side,
                            columns,
                        };
                        if !view.commit_edit_now(edit, cx) {
                            // Refused (emptying a side): put the model's columns back.
                            view.panel.stale = true;
                            cx.notify();
                        }
                    });
                }))
        })
    }

    /// Build the panel's fields for `key` (dropping the old ones).
    fn build_panel(&mut self, key: Option<PanelKey>, cx: &mut Context<'_, Self>) {
        let focus_name = self.panel.focus_name;
        let tab = self.panel.tab;
        self.panel = DiagramPanel {
            key,
            focus_name,
            tab,
            ..DiagramPanel::default()
        };
        match key {
            Some(PanelKey::Table { id, .. }) => {
                let Some(table) = self.diagram().table(id).cloned() else {
                    return;
                };
                // A database diagram shows plain text and check boxes: no fields to build.
                if !self.diagram().is_editable() {
                    return;
                }
                self.panel.name =
                    Some(self.panel_text_input(PanelField::TableName(id), table.name.clone(), cx));
                let type_options: Vec<ComboOption> = COMMON_TYPES
                    .iter()
                    .map(|ty| ComboOption::plain(*ty))
                    .collect();
                for (index, column) in table.columns.iter().enumerate() {
                    let name = self.panel_text_input(
                        PanelField::ColumnName(id, index),
                        column.name.clone(),
                        cx,
                    );
                    let data_type = self.panel_text_input(
                        PanelField::ColumnType(id, index),
                        column.data_type.clone(),
                        cx,
                    );
                    let types = self.panel_combo(
                        type_options.clone(),
                        column.data_type.clone(),
                        move |view, value, cx| {
                            view.apply_edit(
                                DiagramEdit::SetColumnType {
                                    table: id,
                                    column: index,
                                    data_type: value,
                                },
                                cx,
                            )
                        },
                        cx,
                    );
                    self.panel.columns.push(ColumnFields {
                        name,
                        data_type,
                        types,
                    });
                }
                self.panel.new_source = Some(self.panel_combo(
                    Vec::new(),
                    String::new(),
                    |view, value, cx| {
                        view.panel.pick_source = value;
                        cx.notify();
                    },
                    cx,
                ));
                self.panel.new_table = Some(self.panel_combo(
                    Vec::new(),
                    String::new(),
                    |view, value, cx| {
                        let table = value.parse().ok();
                        if view.panel.pick_table != table {
                            view.panel.pick_table = table;
                            view.panel.pick_column = table
                                .and_then(|table| view.diagram().table(table))
                                .map(default_target_column)
                                .unwrap_or_default();
                            view.panel.stale = true;
                        }
                        cx.notify();
                    },
                    cx,
                ));
                self.panel.new_column = Some(self.panel_combo(
                    Vec::new(),
                    String::new(),
                    |view, value, cx| {
                        view.panel.pick_column = value;
                        cx.notify();
                    },
                    cx,
                ));
            }
            Some(PanelKey::Relation { id }) => {
                let Some(relation) = self
                    .diagram()
                    .relations
                    .iter()
                    .find(|relation| relation.id == id)
                    .cloned()
                else {
                    return;
                };
                self.panel.name =
                    Some(self.panel_text_input(PanelField::RelationName(id), relation.name, cx));
                let options = ["1:1", "1:N", "N:M"]
                    .into_iter()
                    .map(ComboOption::plain)
                    .collect();
                self.panel.cardinality = Some(self.panel_combo(
                    options,
                    cardinality_value(relation.cardinality).to_string(),
                    move |view, value, cx| {
                        view.apply_edit(
                            DiagramEdit::SetCardinality {
                                relation: id,
                                cardinality: parse_cardinality(&value),
                            },
                            cx,
                        )
                    },
                    cx,
                ));
                self.panel.from_columns = Some(self.panel_columns_combo(id, true, cx));
                self.panel.to_columns = Some(self.panel_columns_combo(id, false, cx));
            }
            Some(PanelKey::Note { id }) => {
                let Some(note) = self.diagram().note(id).cloned() else {
                    return;
                };
                self.panel.note_text = Some(self.panel_note_area(id, note.text, cx));
            }
            None => {}
        }
    }

    /// Write the model's values into the fields. A focused text field is never rewritten (its
    /// pending keystrokes would be lost); `false` when one was skipped.
    fn sync_panel_values(&mut self, window: &Window, cx: &mut Context<'_, Self>) -> bool {
        let diagram = self.diagram().clone();
        let mut complete = true;
        let mut sync_text = |input: &Entity<TextInput>, value: &str, cx: &mut Context<'_, Self>| {
            if input.read(cx).current_text(cx).as_deref() == Some(value) {
                return;
            }
            if input.read(cx).is_focused(window, cx) {
                complete = false;
                return;
            }
            let value = value.to_string();
            input.update(cx, |input, cx| input.set_text(value, cx));
        };
        match self.panel.key {
            Some(PanelKey::Table { id, .. }) => {
                let Some(table) = diagram.table(id) else {
                    return true;
                };
                if let Some(name) = &self.panel.name {
                    sync_text(name, &table.name, cx);
                }
                for (fields, column) in self.panel.columns.iter().zip(&table.columns) {
                    sync_text(&fields.name, &column.name, cx);
                    sync_text(&fields.data_type, &column.data_type, cx);
                    let data_type = column.data_type.clone();
                    fields
                        .types
                        .update(cx, |combo, cx| combo.set_selected(data_type, cx));
                }
                // New Relationship: keep the picks valid for the current model.
                if !table
                    .columns
                    .iter()
                    .any(|c| c.name == self.panel.pick_source)
                {
                    self.panel.pick_source = default_source_column(table);
                }
                if self
                    .panel
                    .pick_table
                    .and_then(|t| diagram.table(t))
                    .is_none()
                {
                    let target = diagram
                        .tables
                        .iter()
                        .find(|other| other.id != id)
                        .unwrap_or(table);
                    self.panel.pick_table = Some(target.id);
                    self.panel.pick_column = default_target_column(target);
                }
                let target = self.panel.pick_table.and_then(|t| diagram.table(t));
                if let Some(target) = target
                    && !target
                        .columns
                        .iter()
                        .any(|c| c.name == self.panel.pick_column)
                {
                    self.panel.pick_column = default_target_column(target);
                }
                let tables: Vec<ComboOption> = diagram
                    .tables
                    .iter()
                    .map(|table| ComboOption::new(table.id.to_string(), table_title(table)))
                    .collect();
                let picks = (
                    self.panel.pick_source.clone(),
                    self.panel
                        .pick_table
                        .map(|t| t.to_string())
                        .unwrap_or_default(),
                    self.panel.pick_column.clone(),
                );
                let source_options = column_options(Some(table));
                let target_options = column_options(target);
                if let Some(combo) = &self.panel.new_source {
                    combo.update(cx, |combo, cx| {
                        combo.set_options(source_options, cx);
                        combo.set_selected(picks.0, cx);
                    });
                }
                if let Some(combo) = &self.panel.new_table {
                    combo.update(cx, |combo, cx| {
                        combo.set_options(tables, cx);
                        combo.set_selected(picks.1, cx);
                    });
                }
                if let Some(combo) = &self.panel.new_column {
                    combo.update(cx, |combo, cx| {
                        combo.set_options(target_options, cx);
                        combo.set_selected(picks.2, cx);
                    });
                }
            }
            Some(PanelKey::Relation { id }) => {
                let Some(relation) = diagram.relations.iter().find(|r| r.id == id) else {
                    return true;
                };
                if let Some(name) = &self.panel.name {
                    sync_text(name, &relation.name, cx);
                }
                if let Some(combo) = &self.panel.cardinality {
                    let value = cardinality_value(relation.cardinality);
                    combo.update(cx, |combo, cx| combo.set_selected(value, cx));
                }
                for (combo, endpoint) in [
                    (&self.panel.from_columns, &relation.from),
                    (&self.panel.to_columns, &relation.to),
                ] {
                    if let Some(combo) = combo {
                        let options = column_options(diagram.table(endpoint.table));
                        let values = endpoint.columns.clone();
                        combo.update(cx, |combo, cx| {
                            combo.set_options(options, cx);
                            combo.set_selected_values(values, cx);
                        });
                    }
                }
            }
            Some(PanelKey::Note { id }) => {
                if let (Some(note), Some(area)) = (diagram.note(id), &self.panel.note_text)
                    && area.read(cx).current_text(cx).as_deref() != Some(note.text.as_str())
                {
                    if area.read(cx).is_focused(window, cx) {
                        complete = false;
                    } else {
                        let text = note.text.clone();
                        area.update(cx, |area, cx| area.set_text(text, cx));
                    }
                }
            }
            None => {}
        }
        complete
    }

    /// Rebuild the fields when the selection changed, sync them with the model when it changed,
    /// and honour a pending name-focus request.
    fn sync_panel(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let key = self.panel_key();
        if key != self.panel.key {
            // A field about to be dropped may still hold typed text: keep it.
            self.flush_panel_drafts(cx);
            let key = self.panel_key();
            self.build_panel(key, cx);
        }
        let revision = self.revision();
        if self.panel.synced_revision != Some(revision) || self.panel.stale {
            self.panel.stale = !self.sync_panel_values(window, cx);
            self.panel.synced_revision = Some(revision);
        }
        if std::mem::take(&mut self.panel.focus_name) {
            match self.panel.key {
                Some(PanelKey::Table { .. }) => {
                    if let Some(name) = self.panel.name.clone() {
                        name.update(cx, |input, cx| input.focus_state(window, cx));
                    }
                }
                Some(PanelKey::Note { .. }) => {
                    if let Some(area) = self.panel.note_text.clone() {
                        area.update(cx, |area, cx| area.focus_state(window, cx));
                    }
                }
                _ => {}
            }
        }
    }

    /// The property panel's content. The main window's info pane (the resizable, collapsible
    /// right-hand pane) hosts it while a diagram tab is shown: a free diagram's table, relationship
    /// or note, a database diagram's table, or a hint when nothing is selected.
    pub(super) fn render_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        self.sync_panel(window, cx);
        let theme = self.theme();
        let body = match self.panel.key {
            Some(PanelKey::Table { id, .. }) if !self.diagram().is_editable() => {
                self.render_database_table_panel(id, cx)
            }
            Some(PanelKey::Table { id, .. }) => self.render_table_panel(id, cx),
            Some(PanelKey::Relation { id }) => self.render_relation_panel(id, cx),
            Some(PanelKey::Note { .. }) => self.render_note_panel(),
            None => div()
                .text_color(rgb(theme.text_muted))
                .child(t!("diagram.panel_empty").to_string())
                .into_any_element(),
        };
        div()
            .id("diagram-panel")
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .overflow_y_scroll()
            .bg(rgb(theme.toolbar_bg))
            .text_size(px(12.0))
            .text_color(rgb(theme.text))
            .child(body)
            .into_any_element()
    }

    fn panel_label(&self, key: &str) -> Div {
        div()
            .text_size(px(11.0))
            .text_color(rgb(self.theme().text_muted))
            .child(t!(key).to_string())
    }

    /// A database diagram's table: its name and every column with a check box that shows or
    /// hides the column in the box. Names and types mirror the database and are not editable.
    fn render_database_table_panel(&self, table: u64, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme();
        let Some(model) = self.diagram().table(table) else {
            return div().into_any_element();
        };
        let shown = model.shown_count();
        let mut body = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(self.panel_label("diagram.panel_table"))
            .child(
                div()
                    .h(px(24.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(table_title(model)),
            )
            .child(
                self.panel_label("diagram.panel_columns")
                    .child(format!("  {shown}/{}", model.columns.len())),
            );
        for (index, column) in model.columns.iter().enumerate() {
            let edit = DiagramEdit::ToggleColumnHidden {
                table,
                column: index,
            };
            body = body.child(
                div()
                    .id(("diagram-column-visible", index))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .h(px(24.0))
                    .cursor_pointer()
                    .child(ui::checkbox_box(!column.hidden, theme))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .when(column.hidden, |name| name.text_color(rgb(theme.text_muted)))
                            .child(column.name.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(110.0))
                            .truncate()
                            .text_size(px(11.0))
                            .text_color(rgb(theme.text_muted))
                            .child(column.data_type.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.apply_edit(edit.clone(), cx))),
            );
        }
        body.into_any_element()
    }

    fn render_table_panel(&self, table: u64, cx: &mut Context<'_, Self>) -> AnyElement {
        let Some(model) = self.diagram().table(table) else {
            return div().into_any_element();
        };
        let relations = self.table_relations(table);
        let mut body = div().flex().flex_col().gap_2();
        if let Some(name) = &self.panel.name {
            body = body
                .child(self.panel_label("diagram.panel_table"))
                .child(div().h(px(24.0)).child(name.clone()));
        }
        body = body.child(self.render_panel_tabs(model.columns.len(), relations.len(), cx));
        match self.panel.tab {
            PanelTab::Columns => body.child(self.render_columns_tab(table, model, cx)),
            PanelTab::Relationships => {
                body.child(self.render_relationships_tab(table, &relations, cx))
            }
        }
        .into_any_element()
    }

    /// The ids of the relationships that start or end on `table`, in id order.
    fn table_relations(&self, table: u64) -> Vec<u64> {
        let mut ids: Vec<u64> = self
            .diagram()
            .relations
            .iter()
            .filter(|relation| relation.from.table == table || relation.to.table == table)
            .map(|relation| relation.id)
            .collect();
        ids.sort_unstable();
        ids
    }

    /// The Columns / Relationships tab strip under the table name.
    fn render_panel_tabs(
        &self,
        columns: usize,
        relations: usize,
        cx: &mut Context<'_, Self>,
    ) -> Div {
        let theme = self.theme();
        let tab = |id: &'static str, label: String, kind: PanelTab| {
            let active = self.panel.tab == kind;
            div()
                .id(id)
                .px_3()
                .h(px(28.0))
                .flex()
                .items_center()
                .cursor_pointer()
                .border_b_2()
                .border_color(if active {
                    rgb(theme.brand)
                } else {
                    rgba(0x0000_0000)
                })
                .text_color(if active {
                    rgb(theme.text)
                } else {
                    rgb(theme.text_muted)
                })
                .when(active, |tab| tab.font_weight(FontWeight::SEMIBOLD))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.panel.tab != kind {
                        this.flush_panel_drafts(cx);
                        this.panel.tab = kind;
                        cx.notify();
                    }
                }))
        };
        div()
            .flex()
            .flex_row()
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(tab(
                "diagram-panel-tab-columns",
                format!("{} ({columns})", t!("diagram.panel_columns")),
                PanelTab::Columns,
            ))
            .child(tab(
                "diagram-panel-tab-relationships",
                format!("{} ({relations})", t!("diagram.panel_relationships")),
                PanelTab::Relationships,
            ))
    }

    /// The Columns tab: one line per column (name, type, type list, PK, NN, move, remove).
    fn render_columns_tab(
        &self,
        table: u64,
        model: &DiagramTable,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let theme = self.theme();
        let count = self.panel.columns.len();
        let mut body = div().flex().flex_col().gap_1();
        for (index, (fields, column)) in self.panel.columns.iter().zip(&model.columns).enumerate() {
            let check =
                |id: &'static str, short: &str, full: &str, checked: bool, edit: DiagramEdit| {
                    div()
                        .id((id, index))
                        .flex()
                        .flex_none()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .cursor_pointer()
                        .tooltip(ui::text_tooltip(t!(full).to_string()))
                        .child(ui::checkbox_box(checked, theme))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(rgb(theme.text_muted))
                                .child(t!(short).to_string()),
                        )
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.apply_edit(edit.clone(), cx)),
                        )
                };
            let action =
                |id: &'static str, icon: &'static str, enabled: bool, edit: DiagramEdit| {
                    ui::icon_button(
                        format!("{id}-{index}"),
                        icon,
                        if enabled {
                            theme.text
                        } else {
                            theme.text_muted
                        },
                        20.0,
                        20.0,
                        false,
                        theme,
                        cx.listener(move |this, _, _, cx| {
                            if enabled {
                                this.apply_edit(edit.clone(), cx)
                            }
                        }),
                    )
                };
            body = body.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .h(px(26.0))
                    .child(div().flex_1().min_w(px(80.0)).child(fields.name.clone()))
                    .child(
                        div()
                            .flex_none()
                            .w(px(110.0))
                            .child(fields.data_type.clone()),
                    )
                    .child(div().flex_none().w(px(28.0)).child(fields.types.clone()))
                    .child(check(
                        "diagram-panel-pk",
                        "diagram.panel_pk_short",
                        "diagram.panel_pk",
                        column.primary_key,
                        DiagramEdit::TogglePrimaryKey {
                            table,
                            column: index,
                        },
                    ))
                    .child(check(
                        "diagram-panel-nn",
                        "diagram.panel_nn_short",
                        "diagram.panel_not_null",
                        column.not_null,
                        DiagramEdit::ToggleNotNull {
                            table,
                            column: index,
                        },
                    ))
                    .child(action(
                        "diagram-panel-up",
                        "icons/arrow-up.svg",
                        index > 0,
                        DiagramEdit::MoveColumn {
                            table,
                            column: index,
                            up: true,
                        },
                    ))
                    .child(action(
                        "diagram-panel-down",
                        "icons/arrow-down.svg",
                        index + 1 < count,
                        DiagramEdit::MoveColumn {
                            table,
                            column: index,
                            up: false,
                        },
                    ))
                    .child(action(
                        "diagram-panel-remove",
                        "icons/delete_field.svg",
                        true,
                        DiagramEdit::RemoveColumn {
                            table,
                            column: index,
                        },
                    )),
            );
        }
        body.child(div().mt_1().child(ui::button(
            "diagram-panel-add-column",
            t!("diagram.panel_add_column").to_string(),
            ButtonKind::Normal,
            theme,
            cx.listener(move |this, _, _, cx| {
                this.apply_edit(DiagramEdit::AddColumn { table }, cx)
            }),
        )))
        .into_any_element()
    }

    /// The Relationships tab: the relationships on this table (click one to edit it) and the
    /// New Relationship form.
    fn render_relationships_tab(
        &self,
        table: u64,
        relations: &[u64],
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let theme = self.theme();
        let diagram = self.diagram();
        let mut body = div().flex().flex_col().gap_1();
        if relations.is_empty() {
            body = body.child(
                div()
                    .py_1()
                    .text_color(rgb(theme.text_muted))
                    .child(t!("diagram.panel_no_relationships").to_string()),
            );
        }
        for (index, id) in relations.iter().enumerate() {
            let Some(relation) = diagram.relations.iter().find(|r| r.id == *id) else {
                continue;
            };
            let end = |endpoint: &Endpoint| {
                let name = diagram
                    .table(endpoint.table)
                    .map(table_title)
                    .unwrap_or_default();
                format!("{name}.{}", endpoint.columns.join(", "))
            };
            let label = format!("{} → {}", end(&relation.from), end(&relation.to));
            let id = *id;
            body = body.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .h(px(26.0))
                    .child(
                        div()
                            .id(("diagram-panel-relation", index))
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .cursor_pointer()
                            .tooltip(ui::text_tooltip(label.clone()))
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| this.select_only(id, cx))),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(11.0))
                            .text_color(rgb(theme.text_muted))
                            .child(cardinality_value(relation.cardinality)),
                    )
                    .child(ui::icon_button(
                        format!("diagram-panel-relation-delete-{index}"),
                        "icons/delete_field.svg",
                        theme.text,
                        20.0,
                        20.0,
                        false,
                        theme,
                        cx.listener(move |this, _, _, cx| {
                            this.apply_edit(DiagramEdit::DeleteRelation { relation: id }, cx)
                        }),
                    )),
            );
        }

        // New Relationship: this table's column references another table's column.
        let ready = !self.panel.pick_source.is_empty()
            && self.panel.pick_table.is_some()
            && !self.panel.pick_column.is_empty();
        let from = Endpoint {
            table,
            columns: vec![self.panel.pick_source.clone()],
        };
        let to = Endpoint {
            table: self.panel.pick_table.unwrap_or_default(),
            columns: vec![self.panel.pick_column.clone()],
        };
        body = body.child(
            div()
                .mt_2()
                .child(self.panel_label("diagram.panel_new_relationship")),
        );
        for (label, combo) in [
            ("diagram.panel_column", &self.panel.new_source),
            ("diagram.panel_references", &self.panel.new_table),
            ("diagram.panel_column", &self.panel.new_column),
        ] {
            if let Some(combo) = combo {
                body = body.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(div().w(px(72.0)).child(t!(label).to_string()))
                        .child(div().flex_1().min_w(px(0.0)).child(combo.clone())),
                );
            }
        }
        body.child(ui::button(
            "diagram-panel-add-relationship",
            t!("diagram.panel_add_relationship").to_string(),
            if ready {
                ButtonKind::Default
            } else {
                ButtonKind::Disabled
            },
            theme,
            cx.listener(move |this, _, _, cx| {
                if ready {
                    this.apply_edit(
                        DiagramEdit::AddRelation {
                            from: from.clone(),
                            to: to.clone(),
                        },
                        cx,
                    )
                }
            }),
        ))
        .into_any_element()
    }

    fn render_note_panel(&self) -> AnyElement {
        let theme = self.theme();
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.panel_label("diagram.panel_note"));
        if let Some(area) = &self.panel.note_text {
            body = body.child(
                div()
                    .h(px(220.0))
                    .p_1()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme.border))
                    .bg(rgb(theme.input_bg))
                    .child(area.clone()),
            );
        }
        body.into_any_element()
    }

    fn render_relation_panel(&self, relation: u64, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme();
        let diagram = self.diagram();
        let Some(model) = diagram.relations.iter().find(|r| r.id == relation) else {
            return div().into_any_element();
        };
        let title = |id: u64| diagram.table(id).map(table_title).unwrap_or_default();
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.panel_label("diagram.panel_relationship"));
        if let Some(name) = &self.panel.name {
            body = body.child(div().h(px(24.0)).child(name.clone()));
        }
        if let Some(combo) = &self.panel.cardinality {
            body = body
                .child(self.panel_label("diagram.panel_cardinality"))
                .child(combo.clone());
        }
        for (label, table, combo) in [
            (
                "diagram.panel_from",
                model.from.table,
                &self.panel.from_columns,
            ),
            ("diagram.panel_to", model.to.table, &self.panel.to_columns),
        ] {
            if let Some(combo) = combo {
                body = body
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(rgb(theme.text_muted))
                            .child(t!(label, table = title(table)).to_string()),
                    )
                    .child(combo.clone());
            }
        }
        body.child(div().mt_2().child(ui::button(
            "diagram-panel-delete-relationship",
            t!("diagram.panel_delete_relationship").to_string(),
            ButtonKind::Danger,
            theme,
            cx.listener(move |this, _, _, cx| {
                this.apply_edit(DiagramEdit::DeleteRelation { relation }, cx)
            }),
        )))
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustgrid_diagram::Origin;

    fn column(name: &str, primary_key: bool) -> DiagramColumn {
        DiagramColumn {
            name: name.into(),
            data_type: "integer".into(),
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
                name: "orders".into(),
                columns: vec![column("id", true), column("customer_id", false)],
                ..DiagramTable::default()
            },
            DiagramTable {
                id: 2,
                name: "customers".into(),
                columns: vec![column("id", true)],
                ..DiagramTable::default()
            },
        ];
        diagram.relations = vec![Relation {
            id: 3,
            from: Endpoint {
                table: 1,
                columns: vec!["customer_id".into()],
            },
            to: Endpoint {
                table: 2,
                columns: vec!["id".into()],
            },
            cardinality: Cardinality::OneToMany,
            name: "fk".into(),
        }];
        diagram
    }

    #[test]
    fn diagram_panel_commit_is_exactly_one_history_entry() {
        let original = sample();
        let mut diagram = original.clone();
        let mut history = History::new();
        let (changed, _) = commit_edit(
            &mut diagram,
            &mut history,
            DiagramEdit::RenameTable {
                table: 1,
                name: "purchases".into(),
            },
        );
        assert!(changed);
        assert_eq!(diagram.tables[0].name, "purchases");
        let undone = history.undo(diagram).expect("one entry");
        assert_eq!(undone, original);
        assert!(!history.can_undo());

        // A commit that changes nothing records nothing.
        let mut history = History::new();
        let mut diagram = original.clone();
        let (changed, _) = commit_edit(
            &mut diagram,
            &mut history,
            DiagramEdit::RenameTable {
                table: 1,
                name: "  ".into(),
            },
        );
        assert!(!changed);
        assert!(!history.can_undo());
    }

    #[test]
    fn diagram_panel_note_text_commit_is_one_history_entry() {
        let mut original = sample();
        original.notes.push(rustgrid_diagram::DiagramNote {
            id: 9,
            text: "old".into(),
            ..Default::default()
        });
        let mut diagram = original.clone();
        let mut history = History::new();
        let (changed, created) = commit_edit(
            &mut diagram,
            &mut history,
            DiagramEdit::SetNoteText {
                note: 9,
                text: "first  \r\nsecond\tline\n\nlast".into(),
            },
        );
        assert!(changed);
        assert_eq!(created, None);
        // Lines are kept; CRLF, tabs and trailing spaces are cleaned.
        assert_eq!(diagram.notes[0].text, "first\nsecond line\n\nlast");
        assert_eq!(history.undo(diagram).as_ref(), Some(&original));
        assert!(!history.can_undo());
    }

    #[test]
    fn diagram_panel_column_rename_follows_into_relations() {
        let mut diagram = sample();
        apply_edit(
            &mut diagram,
            DiagramEdit::RenameColumn {
                table: 1,
                column: 1,
                name: "client_id".into(),
            },
        );
        assert_eq!(diagram.relations[0].from.columns, vec!["client_id"]);

        // Removing the only joined column drops the relationship.
        apply_edit(
            &mut diagram,
            DiagramEdit::RemoveColumn {
                table: 1,
                column: 1,
            },
        );
        assert_eq!(diagram.tables[0].columns.len(), 1);
        assert!(diagram.relations.is_empty());
    }

    #[test]
    fn diagram_panel_column_rename_refuses_a_duplicate_name() {
        let original = sample();
        let mut diagram = original.clone();
        let mut history = History::new();
        let (changed, _) = commit_edit(
            &mut diagram,
            &mut history,
            DiagramEdit::RenameColumn {
                table: 1,
                column: 1,
                name: " id ".into(),
            },
        );
        assert!(!changed);
        assert_eq!(diagram, original);
        assert!(!history.can_undo());

        // Renaming a column to its own name stays a no-op, not a refusal of other columns.
        apply_edit(
            &mut diagram,
            DiagramEdit::RenameColumn {
                table: 1,
                column: 1,
                name: "customer_id".into(),
            },
        );
        assert_eq!(diagram, original);
    }

    #[test]
    fn diagram_panel_add_relation_and_column_edits() {
        let mut diagram = sample();
        let id = apply_edit(
            &mut diagram,
            DiagramEdit::AddRelation {
                from: Endpoint {
                    table: 2,
                    columns: vec!["id".into()],
                },
                to: Endpoint {
                    table: 1,
                    columns: vec!["id".into()],
                },
            },
        );
        assert_eq!(id, Some(4));
        assert_eq!(diagram.relations[1].cardinality, Cardinality::OneToMany);

        apply_edit(&mut diagram, DiagramEdit::AddColumn { table: 2 });
        assert_eq!(diagram.tables[1].columns[1].name, "column1");
        apply_edit(
            &mut diagram,
            DiagramEdit::MoveColumn {
                table: 2,
                column: 1,
                up: true,
            },
        );
        assert_eq!(diagram.tables[1].columns[0].name, "column1");
        apply_edit(
            &mut diagram,
            DiagramEdit::TogglePrimaryKey {
                table: 2,
                column: 0,
            },
        );
        assert!(diagram.tables[1].columns[0].primary_key);
        assert!(diagram.tables[1].columns[0].not_null);
    }
}
