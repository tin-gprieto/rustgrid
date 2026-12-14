# Diagrams

A diagram tab draws an **entity-relationship diagram**: table boxes with their columns, joined by
relationships drawn with crow's-foot ends. It comes in two flavours:

- **Free diagram** — planned from scratch. Tables, columns and relationships are edited freely in
  the property panel and on the canvas.
- **Database diagram** — built from the tables and foreign keys of a connected database. It
  mirrors the schema, so only the layout and which tables are shown can change.

Diagrams are saved as **GraphML** (`.graphml`). The same file opens in
[yEd](https://www.yworks.com/products/yed), which draws the tables as entity boxes.

## Creating and opening

The **Design** item of the main toolbar opens a menu:

- **New Design** — an empty, unsaved free diagram named "Untitled Design N".
- **Relationships from a Database…** — a two-step wizard:
  1. **Source** — an open connection with relational tables, a database and, on engines with
     schemas (PostgreSQL, SQL Server, Oracle), a schema or *(All schemas)*.
  2. **Tables** — a searchable checklist with **All** / **None**. **Include related tables** adds,
     when you press **Create**, the tables the checked ones reference through a foreign key (one
     hop, outgoing keys only).

  The tables load in the background ("Loading… n/N"); tables that fail are listed in a banner and
  the rest are shown. If nothing loads, the error is shown with **Retry**.
- **Open Design…** — a `.graphml` file (the picker starts in RustGrid's diagram folder).
- **Recent** — the last eight diagrams opened or saved.

A `.graphml` file can also be dragged onto the window, or given on the command line. Open diagram
tabs are restored at the next start, unsaved changes included.

## The canvas

| Gesture | Effect |
| --- | --- |
| Click a table / relationship | Selects it; Ctrl/Cmd+click adds or removes it |
| Drag a table | Moves the selected tables (one undo step) |
| Drag on empty space | Rubber-band selection |
| Middle-drag, or Space + drag | Pans the view |
| Wheel / Shift + wheel | Scrolls vertically / horizontally |
| Ctrl/Cmd + wheel | Zooms around the pointer (10%–400%) |

Below 40% zoom only the table names are drawn. **Auto-layout** arranges the tables in layers by
their relationships, and every edge is routed around the boxes. Side-by-side tables are joined from the side of the
column's row; tables stacked above one another through the bottom of the upper box and the top of
the lower one, with several edges on one side spread along it. **Fit to View** shows the whole
diagram.

### Editing a free diagram

- **New Table** (toolbar) adds a table with an `id` primary key at the centre of the view;
  **double-clicking empty space** adds one there. The new table is selected and its name field is
  focused in the panel.
- **Double-clicking a table** focuses its name in the panel.
- **Relationships by drag:** hovering a column row shows a handle on its right side. Drag from it
  to a column of another table (or of the same table): dropping on a **row** joins the two
  columns, dropping on a **table header** joins the target's primary key, and dropping on empty
  space cancels. The result is a one-to-many relationship whose *from* side is the dragged
  column.
- **Delete** removes the selection. Tables go with their relationships; deleting more than one
  item asks for confirmation first.

The **property panel** edits the selected item. It is the main window's right-hand pane (the one
that shows object details elsewhere): drag its left edge to resize it, and collapse or show it
with the status bar's right-pane button. A diagram tab remembers its own width (480 px at first,
wide enough for a column on one line) apart from the details pane's.

- **Table** — its name, then two tabs. **Columns**: one line per column with its name, a
  free-text type (the ▾ beside it offers common types), PK and NN flags, move up / down and
  remove, plus **Add Column**. **Relationships**: the relationships on the table (click one to
  edit it, or delete it) and **New Relationship**, which joins one of this table's columns to a
  column of the referenced table.
- **Relationship** — its name, cardinality (1:1, 1:N, N:M), the columns on each side, and
  **Delete Relationship**.

A text field is committed on Enter or when it loses focus. Every committed change is one undo step.

### Notes

A **note** is a free-text box with several lines of text, a position and a size. Notes never take
part in relationships: they have no row handles and are not a drop target.

- **New Note** (toolbar, free diagrams) adds a note (200 × 100) with placeholder text at the centre
  of the view; it is selected and its text is focused in the panel.
- Notes are drawn above the tables, so a click on a note that overlaps a table hits the note. They
  are selected, Ctrl/Cmd+clicked, rubber-band selected, dragged, nudged and deleted like tables,
  each change one undo step. Their text is clipped to the box; below 40% zoom only the box is
  drawn.
- In a free diagram the **property panel** edits a selected note's text in a multi-line editor
  (Enter adds a line); it is committed when the editor loses focus, as one undo step.
  Double-clicking a note focuses that editor.
- **Auto-layout** never moves a note, and edges are routed around notes as around tables.
- Database diagrams keep their notes; there they can be moved and deleted, but not added or
  edited.
- yEd's UML notes (`y:UMLNoteNode`) open as notes. An edge to or from a note is skipped, with a
  warning in the tab's banner.

### Database diagrams

The tables cannot be edited. Selecting a table opens the side panel with its columns, each with
a check box that shows or hides the column in the table box (one undo step each; the choice is
saved in the file, and a relationship on a hidden column attaches to the table's header). With
nothing selected the pane shows a hint. **Add/Remove Tables** (enabled while the
source connection is open) reopens the wizard on the diagram's tables; **Delete** takes the
selected tables (and notes) off the diagram.

## Saving and exporting

**Save** writes the bound file (an unsaved diagram asks for a name and is saved in RustGrid's
diagram folder); **Save As** picks a path. Writes are atomic. Closing a tab or quitting with
unsaved changes asks first.

**Export** writes:

- **GraphML** — a copy of the diagram (the tab stays bound to its own file).
- **SVG** — with a light, dark or transparent background.
- **PNG** — at 1×, 2× or 3×. An image over 16 384 px on a side is refused; lower the scale, export
  the selection only, or export SVG.

Each can cover the whole diagram or only the selection: the selected tables, the relationships
between two of them, and the selected notes.

## Shortcuts

The canvas commands are listed (and can be rebound) under Options → Shortcuts → Diagram.

| Command | Default |
| --- | --- |
| Save | Ctrl+S |
| Undo / Redo | Ctrl+Z / Ctrl+Y (macOS: Cmd+Z / Cmd+Shift+Z) |
| Delete selection | Delete (macOS: Backspace or Delete) |
| Select all | Ctrl+A |
| Fit to View | Ctrl+0 |
| Zoom In / Out | Ctrl+= / Ctrl+- |
| Nudge | Arrow keys (10 world units, 10 px at 100% zoom), Shift + arrow keys (1 unit) |
| Cancel drag / clear selection | Esc |

Save works anywhere in the diagram tab (toolbar, canvas or panel, including while a panel field is
being edited). The other commands apply only while the canvas has focus; the panel's text fields
keep their own keys.

## GraphML key reference

RustGrid writes its own data under `rg.*` keys (each key's `id` equals its `attr.name`) next to
yFiles graphics (`yed.nodegraphics`, `yed.edgegraphics`), so yEd renders the file and RustGrid
reads it back losslessly. When the `rg.*` data is missing (a file made in yEd), the reader falls
back to yEd's entity labels and crow's-foot arrows.

| Key | Domain | Type | Content |
| --- | --- | --- | --- |
| `rg.diagram.name` | graph | string | The diagram's name |
| `rg.origin.kind` | graph | string | `free` or `database` |
| `rg.origin.profile_id` | graph | string | Database diagrams: the connection's profile id |
| `rg.origin.database` | graph | string | Database diagrams: the database |
| `rg.origin.schema` | graph | string | Database diagrams: the schema, when one was chosen |
| `rg.table.name` | node | string | Table name |
| `rg.table.schema` | node | string | Table schema, when it has one |
| `rg.table.columns` | node | string | The columns (see below) |
| `rg.table.x`, `rg.table.y` | node | double | The box's top-left corner |
| `rg.node.kind` | node | string | `note` on a note; a node without it is a table |
| `rg.note.text` | node | string | A note's text, one line per line (plain text, not escaped) |
| `rg.note.x`, `rg.note.y` | node | double | A note's top-left corner |
| `rg.note.width`, `rg.note.height` | node | double | A note's size |
| `rg.relation.from_columns` | edge | string | Columns of the referencing (*many*) side |
| `rg.relation.to_columns` | edge | string | Columns of the referenced (*one*) side |
| `rg.relation.cardinality` | edge | string | `one_to_one`, `one_to_many` or `many_to_many` |
| `rg.relation.name` | edge | string | Relationship name |

Nodes are `n<id>` and edges `e<id>`; an edge's `source` is the *from* table. Lists hold one item
per line, and `\`, tab, newline and carriage return are backslash-escaped (`\\`, `\t`, `\n`,
`\r`). A column line is `name<TAB>type<TAB>flags`, where flags is a comma-separated subset of `pk`
and `nn`. A diagram's origin stores only the profile id, never a host, user or password. Routed
edges are written as `y:Path` bends. A note is also written as a yEd `y:UMLNoteNode` (geometry and
a label holding the text), so yEd shows it; without the `rg.*` note data the reader uses that
geometry and label.

## Limits

- Files over 20 MB are not opened.
- An edge whose table is missing from the file is skipped, with a warning in the tab's banner. A
  table without a position is placed by auto-layout.
- Above ~50 tables edges are routed in the background; they are drawn straight until it finishes.
- The undo history (100 steps) is not kept across restarts.
- A database diagram is a snapshot: it does not follow later schema changes by itself.
