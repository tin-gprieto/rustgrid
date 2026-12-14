//! The diagram canvas (`DiagramView`): one custom-painted `canvas` that draws a
//! [`rustgrid_diagram::Diagram`] under a viewport `{ offset, zoom }`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::Duration;

use gpui::{
    BorderStyle, ContentMask, Corners, Hsla, KeyUpEvent, PathBuilder, ShapedLine, TextAlign,
    TextRun, point, quad,
};
use rustgrid_diagram::{
    Cardinality, DEFAULT_NOTE_SIZE, Diagram, DiagramColumn, DiagramNote, DiagramTable, Endpoint,
    History, LayoutOptions, Point as DPoint, Rect as DRect, RouteOptions, Routes, Size as DSize,
};

use super::diagram::DiagramFileAction;
use super::diagram_panel::{DiagramEdit, DiagramPanel, commit_edit};
use super::diagram_wizard::DiagramLoadRequest;
use super::*;

/// The zoom range (10%–400%).
pub(super) const MIN_ZOOM: f32 = 0.1;
pub(super) const MAX_ZOOM: f32 = 4.0;

/// Height of a table box's header (the name) and of one column row, in world units. The router
/// gets the same values, so the edges land on the rows.
const HEADER_HEIGHT: f32 = 28.0;
const ROW_HEIGHT: f32 = 20.0;
/// Space under the last row.
const BOX_PADDING_BOTTOM: f32 = 4.0;
/// Horizontal text padding inside a box.
const TEXT_PADDING: f32 = 8.0;
/// The table text size at 100% zoom, and the average advance of one character at that size (a
/// text measure that needs no window, so sizes can be computed anywhere).
const FONT_SIZE: f32 = 12.0;
const CHAR_WIDTH: f32 = 7.0;
/// The key marker column (`PK` / `FK`) and the gap between a column's name and its type.
const KEY_WIDTH: f32 = 22.0;
const COLUMN_GAP: f32 = 16.0;
const MIN_BOX_WIDTH: f32 = 140.0;
const MAX_BOX_WIDTH: f32 = 320.0;

/// How close (screen px) a click must be to an edge to hit it.
const EDGE_HIT: f32 = 4.0;
/// The radius (screen px) of a column row's side handle.
const HANDLE_RADIUS: f32 = 6.0;
/// The side of one cell of the hit-test grid, in world units.
const GRID_CELL: f32 = 256.0;
/// The margin `fit_viewport` leaves around the diagram, in screen px.
const FIT_MARGIN: f32 = 40.0;
/// Within this many px of the canvas edge a drag auto-scrolls, by at most `AUTOSCROLL_STEP` px
/// per tick (twice that once the pointer is past the edge).
const AUTOSCROLL_EDGE: f32 = 24.0;
const AUTOSCROLL_STEP: f32 = 12.0;

/// What the canvas shows: the world point at its top-left corner and the zoom factor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Viewport {
    pub(super) offset: DPoint,
    pub(super) zoom: f32,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            offset: DPoint { x: -40.0, y: -40.0 },
            zoom: 1.0,
        }
    }
}

/// A world point in canvas-local screen coordinates.
pub(super) fn world_to_screen(viewport: Viewport, world: DPoint) -> DPoint {
    DPoint {
        x: (world.x - viewport.offset.x) * viewport.zoom,
        y: (world.y - viewport.offset.y) * viewport.zoom,
    }
}

/// A canvas-local screen point in world coordinates.
pub(super) fn screen_to_world(viewport: Viewport, screen: DPoint) -> DPoint {
    DPoint {
        x: screen.x / viewport.zoom + viewport.offset.x,
        y: screen.y / viewport.zoom + viewport.offset.y,
    }
}

pub(super) fn clamp_zoom(zoom: f32) -> f32 {
    zoom.clamp(MIN_ZOOM, MAX_ZOOM)
}

/// The viewport at `zoom` (clamped) that keeps the world point under the screen point `anchor`
/// where it is.
pub(super) fn zoom_about(viewport: Viewport, anchor: DPoint, zoom: f32) -> Viewport {
    let zoom = clamp_zoom(zoom);
    let under = screen_to_world(viewport, anchor);
    Viewport {
        offset: DPoint {
            x: under.x - anchor.x / zoom,
            y: under.y - anchor.y / zoom,
        },
        zoom,
    }
}

/// The viewport that shows all of `bounds` centred on a canvas of `canvas` px, never zoomed in
/// past 100%.
pub(super) fn fit_viewport(bounds: DRect, canvas: DSize) -> Viewport {
    if canvas.width <= 0.0 || canvas.height <= 0.0 {
        return Viewport::default();
    }
    let width = (canvas.width - 2.0 * FIT_MARGIN).max(1.0);
    let height = (canvas.height - 2.0 * FIT_MARGIN).max(1.0);
    let zoom = (width / bounds.size.width.max(1.0))
        .min(height / bounds.size.height.max(1.0))
        .clamp(MIN_ZOOM, 1.0);
    let centre = DPoint {
        x: bounds.origin.x + bounds.size.width / 2.0,
        y: bounds.origin.y + bounds.size.height / 2.0,
    };
    Viewport {
        offset: DPoint {
            x: centre.x - canvas.width / 2.0 / zoom,
            y: centre.y - canvas.height / 2.0 / zoom,
        },
        zoom,
    }
}

/// How far (screen px, per tick) a drag held at canvas-local `pointer` scrolls a canvas of size
/// `canvas`: towards the edge the pointer is near, faster the closer (or further past) it is.
pub(super) fn edge_scroll(canvas: DSize, pointer: DPoint) -> (f32, f32) {
    let axis = |position: f32, length: f32| {
        if position < AUTOSCROLL_EDGE {
            -((AUTOSCROLL_EDGE - position) / AUTOSCROLL_EDGE).min(2.0) * AUTOSCROLL_STEP
        } else if position > length - AUTOSCROLL_EDGE {
            ((position - (length - AUTOSCROLL_EDGE)) / AUTOSCROLL_EDGE).min(2.0) * AUTOSCROLL_STEP
        } else {
            0.0
        }
    };
    (
        axis(pointer.x, canvas.width),
        axis(pointer.y, canvas.height),
    )
}

/// The router's row metrics, matching how a box is painted.
pub(super) fn route_options() -> RouteOptions {
    RouteOptions {
        header_height: HEADER_HEIGHT,
        row_height: ROW_HEIGHT,
        ..RouteOptions::default()
    }
}

/// A box's header text: `schema.name` when the table has a schema.
pub(super) fn table_title(table: &DiagramTable) -> String {
    match &table.schema {
        Some(schema) => format!("{schema}.{}", table.name),
        None => table.name.clone(),
    }
}

fn text_width(text: &str) -> f32 {
    text.chars().count() as f32 * CHAR_WIDTH
}

/// A table box's size, from its title and its columns' names and types.
pub(super) fn table_size(table: &DiagramTable) -> DSize {
    let title = text_width(&table_title(table)) * 1.1;
    let columns = table
        .shown_columns()
        .map(|(_, column)| {
            KEY_WIDTH + text_width(&column.name) + COLUMN_GAP + text_width(&column.data_type)
        })
        .fold(0.0, f32::max);
    DSize {
        width: (title.max(columns) + 2.0 * TEXT_PADDING).clamp(MIN_BOX_WIDTH, MAX_BOX_WIDTH),
        height: HEADER_HEIGHT + ROW_HEIGHT * table.shown_count() as f32 + BOX_PADDING_BOTTOM,
    }
}

pub(super) fn table_sizes(diagram: &Diagram) -> HashMap<u64, DSize> {
    diagram
        .tables
        .iter()
        .map(|table| (table.id, table_size(table)))
        .collect()
}

/// A note's box.
fn note_rect(note: &DiagramNote) -> DRect {
    DRect {
        origin: note.pos,
        size: note.size,
    }
}

/// Each relation's drawn polyline, by relation id.
pub(super) type EdgeLines = Vec<(u64, Vec<DPoint>)>;

/// What a pointer is over, in hit-test order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Hit {
    /// The side handle of a column row (relationships are dragged from it).
    Handle {
        table: u64,
        column: usize,
    },
    Row {
        table: u64,
        column: usize,
    },
    /// The header, or the rest of the box that is not a row.
    Header {
        table: u64,
    },
    /// A note (notes are painted above the tables, so they are hit first).
    Note {
        note: u64,
    },
    Edge {
        relation: u64,
    },
    Empty,
}

/// One entry of the hit-test grid: a table (by index into `Diagram::tables`), a note (into
/// `Diagram::notes`) or an edge (by index into the edge list).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum IndexItem {
    Table(usize),
    Note(usize),
    Edge(usize),
}

/// A coarse world-space grid: each cell lists the tables and edges whose bounds touch it, so a
/// hit test only looks at what is near the pointer.
#[derive(Debug, Default)]
pub(super) struct GridIndex {
    cells: HashMap<(i32, i32), Vec<IndexItem>>,
}

/// The cells a world rectangle covers.
fn cell_range(rect: DRect) -> impl Iterator<Item = (i32, i32)> {
    let left = (rect.origin.x / GRID_CELL).floor() as i32;
    let top = (rect.origin.y / GRID_CELL).floor() as i32;
    let right = ((rect.origin.x + rect.size.width) / GRID_CELL).floor() as i32;
    let bottom = ((rect.origin.y + rect.size.height) / GRID_CELL).floor() as i32;
    (left..=right).flat_map(move |x| (top..=bottom).map(move |y| (x, y)))
}

/// The bounds of a polyline.
pub(super) fn polyline_bounds(points: &[DPoint]) -> DRect {
    let mut left = f32::INFINITY;
    let mut top = f32::INFINITY;
    let mut right = f32::NEG_INFINITY;
    let mut bottom = f32::NEG_INFINITY;
    for point in points {
        left = left.min(point.x);
        top = top.min(point.y);
        right = right.max(point.x);
        bottom = bottom.max(point.y);
    }
    if left > right {
        return DRect::default();
    }
    rect_from_points(
        DPoint { x: left, y: top },
        DPoint {
            x: right,
            y: bottom,
        },
    )
}

impl GridIndex {
    /// Index every table box, note and edge polyline (`edges` holds each relation id with its
    /// drawn points).
    pub(super) fn build(
        diagram: &Diagram,
        sizes: &HashMap<u64, DSize>,
        edges: &[(u64, Vec<DPoint>)],
    ) -> Self {
        let mut cells: HashMap<(i32, i32), Vec<IndexItem>> = HashMap::new();
        for (index, table) in diagram.tables.iter().enumerate() {
            let rect = DRect {
                origin: table.pos,
                size: sizes.get(&table.id).copied().unwrap_or_default(),
            };
            for cell in cell_range(rect) {
                cells.entry(cell).or_default().push(IndexItem::Table(index));
            }
        }
        for (index, note) in diagram.notes.iter().enumerate() {
            for cell in cell_range(note_rect(note)) {
                cells.entry(cell).or_default().push(IndexItem::Note(index));
            }
        }
        for (index, (_, points)) in edges.iter().enumerate() {
            for cell in cell_range(polyline_bounds(points)) {
                cells.entry(cell).or_default().push(IndexItem::Edge(index));
            }
        }
        Self { cells }
    }

    /// The items near `rect`, without duplicates.
    fn query(&self, rect: DRect) -> Vec<IndexItem> {
        let mut items: Vec<IndexItem> = cell_range(rect)
            .filter_map(|cell| self.cells.get(&cell))
            .flatten()
            .copied()
            .collect();
        items.sort_unstable();
        items.dedup();
        items
    }
}

/// The rectangle spanned by two corners, in either order.
pub(super) fn rect_from_points(a: DPoint, b: DPoint) -> DRect {
    DRect {
        origin: DPoint {
            x: a.x.min(b.x),
            y: a.y.min(b.y),
        },
        size: DSize {
            width: (a.x - b.x).abs(),
            height: (a.y - b.y).abs(),
        },
    }
}

fn contains(rect: DRect, point: DPoint) -> bool {
    point.x >= rect.origin.x
        && point.x <= rect.origin.x + rect.size.width
        && point.y >= rect.origin.y
        && point.y <= rect.origin.y + rect.size.height
}

pub(super) fn intersects(a: DRect, b: DRect) -> bool {
    a.origin.x <= b.origin.x + b.size.width
        && b.origin.x <= a.origin.x + a.size.width
        && a.origin.y <= b.origin.y + b.size.height
        && b.origin.y <= a.origin.y + a.size.height
}

fn distance_to_segment(point: DPoint, a: DPoint, b: DPoint) -> f32 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let length = dx * dx + dy * dy;
    let t = if length == 0.0 {
        0.0
    } else {
        (((point.x - a.x) * dx + (point.y - a.y) * dy) / length).clamp(0.0, 1.0)
    };
    let (x, y) = (a.x + t * dx - point.x, a.y + t * dy - point.y);
    (x * x + y * y).sqrt()
}

/// What the world point `world` hits at `zoom`: a note, a row's side handle (only when `handles`),
/// a column row, a header, an edge within 4 px, or nothing. Notes are painted above the tables, so
/// they come first; among boxes of one kind the topmost (last painted) wins.
pub(super) fn hit_test(
    diagram: &Diagram,
    sizes: &HashMap<u64, DSize>,
    edges: &[(u64, Vec<DPoint>)],
    index: &GridIndex,
    world: DPoint,
    zoom: f32,
    handles: bool,
) -> Hit {
    let tolerance = EDGE_HIT / zoom;
    let handle_radius = HANDLE_RADIUS / zoom;
    let probe = tolerance.max(handle_radius);
    let items = index.query(DRect {
        origin: DPoint {
            x: world.x - probe,
            y: world.y - probe,
        },
        size: DSize {
            width: 2.0 * probe,
            height: 2.0 * probe,
        },
    });
    // The last painted box is on top, so look at the highest indexes first.
    let note = items
        .iter()
        .rev()
        .filter_map(|item| match item {
            IndexItem::Note(index) => diagram.notes.get(*index),
            _ => None,
        })
        .find(|note| contains(note_rect(note), world));
    if let Some(note) = note {
        return Hit::Note { note: note.id };
    }
    let mut tables: Vec<usize> = items
        .iter()
        .filter_map(|item| match item {
            IndexItem::Table(index) => Some(*index),
            _ => None,
        })
        .collect();
    tables.reverse();
    let size_of = |table: &DiagramTable| sizes.get(&table.id).copied().unwrap_or_default();
    let row_centre = |table: &DiagramTable, row: usize| {
        table.pos.y + HEADER_HEIGHT + ROW_HEIGHT * (row as f32 + 0.5)
    };
    if handles {
        for &index in &tables {
            let table = &diagram.tables[index];
            let right = table.pos.x + size_of(table).width;
            for (row, (column, _)) in table.shown_columns().enumerate() {
                let (dx, dy) = (world.x - right, world.y - row_centre(table, row));
                if (dx * dx + dy * dy).sqrt() <= handle_radius {
                    return Hit::Handle {
                        table: table.id,
                        column,
                    };
                }
            }
        }
    }
    for &index in &tables {
        let table = &diagram.tables[index];
        let rect = DRect {
            origin: table.pos,
            size: size_of(table),
        };
        if !contains(rect, world) {
            continue;
        }
        let below_header = world.y - table.pos.y - HEADER_HEIGHT;
        if below_header >= 0.0 {
            let row = (below_header / ROW_HEIGHT) as usize;
            if let Some(column) = table.column_at_row(row) {
                return Hit::Row {
                    table: table.id,
                    column,
                };
            }
        }
        return Hit::Header { table: table.id };
    }
    let nearest = items
        .iter()
        .filter_map(|item| match item {
            IndexItem::Edge(index) => edges.get(*index),
            _ => None,
        })
        .filter_map(|(relation, points)| {
            points
                .windows(2)
                .map(|segment| distance_to_segment(world, segment[0], segment[1]))
                .reduce(f32::min)
                .filter(|distance| *distance <= tolerance)
                .map(|distance| (distance, *relation))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0));
    match nearest {
        Some((_, relation)) => Hit::Edge { relation },
        None => Hit::Empty,
    }
}

/// The ids of the tables and notes whose box touches `rect`.
pub(super) fn items_in_rect(
    diagram: &Diagram,
    sizes: &HashMap<u64, DSize>,
    rect: DRect,
) -> Vec<u64> {
    let tables = diagram.tables.iter().filter(|table| {
        intersects(
            rect,
            DRect {
                origin: table.pos,
                size: sizes.get(&table.id).copied().unwrap_or_default(),
            },
        )
    });
    let notes = diagram
        .notes
        .iter()
        .filter(|note| intersects(rect, note_rect(note)));
    tables
        .map(|table| table.id)
        .chain(notes.map(|note| note.id))
        .collect()
}

/// Where the selected tables and notes are: what a Move drag starts from.
pub(super) fn item_origins(diagram: &Diagram, selection: &BTreeSet<u64>) -> Vec<(u64, DPoint)> {
    let tables = diagram.tables.iter().map(|table| (table.id, table.pos));
    let notes = diagram.notes.iter().map(|note| (note.id, note.pos));
    tables
        .chain(notes)
        .filter(|(id, _)| selection.contains(id))
        .collect()
}

/// Put each table or note of `origins` at its origin moved by `(dx, dy)`.
pub(super) fn move_items(diagram: &mut Diagram, origins: &[(u64, DPoint)], dx: f32, dy: f32) {
    for (id, origin) in origins {
        let pos = DPoint {
            x: origin.x + dx,
            y: origin.y + dy,
        };
        if let Some(table) = diagram.tables.iter_mut().find(|table| table.id == *id) {
            table.pos = pos;
        } else if let Some(note) = diagram.notes.iter_mut().find(|note| note.id == *id) {
            note.pos = pos;
        }
    }
}

/// Where a relationship dragged from a row's handle lands: a row is that column, a header is the
/// table's primary key, anything else (or a table without a key) cancels.
pub(super) fn drop_target(diagram: &Diagram, hit: Hit) -> Option<Endpoint> {
    match hit {
        Hit::Row { table, column } | Hit::Handle { table, column } => {
            let name = diagram.table(table)?.columns.get(column)?.name.clone();
            Some(Endpoint {
                table,
                columns: vec![name],
            })
        }
        Hit::Header { table } => {
            let columns: Vec<String> = diagram
                .table(table)?
                .columns
                .iter()
                .filter(|column| column.primary_key)
                .map(|column| column.name.clone())
                .collect();
            (!columns.is_empty()).then_some(Endpoint { table, columns })
        }
        Hit::Note { .. } | Hit::Edge { .. } | Hit::Empty => None,
    }
}

/// Delete `selection` from `diagram`: tables go with their relationships, notes on their own (in
/// every diagram); a relationship on its own only when the diagram is editable (a database diagram
/// mirrors its foreign keys).
pub(super) fn delete_items(diagram: &mut Diagram, selection: &BTreeSet<u64>) {
    diagram.notes.retain(|note| !selection.contains(&note.id));
    if diagram.is_editable() {
        diagram
            .relations
            .retain(|relation| !selection.contains(&relation.id));
    }
    for id in selection {
        diagram.remove_table(*id);
    }
}

/// How far one nudge moves the selection (world units): an arrow key, or Shift + an arrow key.
const NUDGE: f32 = 10.0;
const NUDGE_FINE: f32 = 1.0;
/// One Zoom In / Zoom Out step.
const ZOOM_STEP: f32 = 1.25;
/// Above this many tables, routing runs on the blocking pool instead of the UI thread.
const ASYNC_ROUTE_TABLES: usize = 50;
/// Below this zoom only the table names are drawn.
const LOD_ZOOM: f32 = 0.4;
/// Pixels per wheel line, and the zoom factor of one wheel line with Ctrl held.
const WHEEL_LINE: f32 = 40.0;
const WHEEL_ZOOM: f32 = 1.1;
/// How far a new table is moved off another one already at the same place.
const CASCADE: f32 = 24.0;

/// A toolbar item's click handler.
type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// The pointer drag in progress.
enum DragOp {
    /// Middle-drag or Space+drag: moves the viewport.
    Pan { last: Point<Pixels> },
    /// Moves the selected tables and notes from where they were at the press (`origins`). `before` is the
    /// diagram at the press, recorded as one history entry on release; `clicked` is a table that
    /// was already selected when pressed, which becomes the only selection if the press does not
    /// move.
    Move {
        start: DPoint,
        before: Diagram,
        origins: Vec<(u64, DPoint)>,
        clicked: Option<u64>,
        pointer: Point<Pixels>,
    },
    /// A rubber band from `start` to `current` (world), added to `base`.
    Marquee {
        start: DPoint,
        current: DPoint,
        base: BTreeSet<u64>,
        pointer: Point<Pixels>,
    },
    /// A relationship dragged from the side handle of `source`'s row: a guide line from `start`
    /// to `current` (world), and what the pointer is over (`target`).
    Connect {
        source: (u64, usize),
        start: DPoint,
        current: DPoint,
        target: Hit,
        pointer: Point<Pixels>,
    },
}

/// A diagram tab's canvas and toolbar. It owns the diagram and its undo history, so canvas
/// interaction only re-renders this view.
pub(super) struct DiagramView {
    app: WeakEntity<AppView>,
    runtime: Arc<Runtime>,
    theme: Theme,
    pub(super) focus: FocusHandle,
    diagram: Rc<Diagram>,
    history: History,
    viewport: Viewport,
    /// Selected table and relation ids (they share one id space).
    selection: BTreeSet<u64>,
    hover: Option<Hit>,
    drag: Option<DragOp>,
    sizes: Rc<HashMap<u64, DSize>>,
    /// The last routing result; only used while `routes_valid`.
    routes: Routes,
    routes_valid: bool,
    /// Bumped by every re-route, so a late background result is dropped.
    route_generation: u64,
    /// Each relation's drawn polyline: its route, or a straight line while it is not routed.
    edges: Rc<EdgeLines>,
    index: GridIndex,
    /// The canvas' window bounds, recorded at prepaint.
    canvas_bounds: Rc<Cell<Bounds<Pixels>>>,
    space_down: bool,
    autoscrolling: bool,
    /// The dirty state the app last saw, so it is told only when it flips.
    last_dirty: bool,
    /// Restored from a session's unsaved text: unsaved until the next save, whatever the (new,
    /// clean) history says.
    restored_unsaved: bool,
    /// Bumped by every model change, so the session notices edits without hashing the diagram.
    revision: u64,
    /// What reading the file skipped, shown in a dismissable banner above the canvas.
    banner: Vec<String>,
    /// The banner's tooltip (the tables that failed to load, with their errors).
    banner_details: Option<String>,
    /// A database diagram loading its tables: `(done, total)`.
    loading: Option<(usize, usize)>,
    /// Nothing of a database diagram loaded: the error shown with Retry.
    load_error: Option<String>,
    /// What a database diagram loaded, for Retry.
    load_request: Option<DiagramLoadRequest>,
    /// A database diagram's connection is open and its profile saved (pushed by the app, which
    /// renders this view cached): Add/Remove Tables is enabled.
    source_ready: bool,
    /// The free diagram's property panel (its fields are built on render).
    pub(super) panel: DiagramPanel,
}

impl DiagramView {
    pub(super) fn new(
        app: WeakEntity<AppView>,
        runtime: Arc<Runtime>,
        theme: Theme,
        diagram: Diagram,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let mut view = Self {
            app,
            runtime,
            theme,
            focus: cx.focus_handle(),
            sizes: Rc::new(table_sizes(&diagram)),
            diagram: Rc::new(diagram),
            history: History::new(),
            viewport: Viewport::default(),
            selection: BTreeSet::new(),
            hover: None,
            drag: None,
            routes: Routes::new(),
            routes_valid: false,
            route_generation: 0,
            edges: Rc::new(Vec::new()),
            index: GridIndex::default(),
            canvas_bounds: Rc::new(Cell::new(Bounds::default())),
            space_down: false,
            autoscrolling: false,
            last_dirty: false,
            restored_unsaved: false,
            revision: 0,
            banner: Vec::new(),
            banner_details: None,
            loading: None,
            load_error: None,
            load_request: None,
            source_ready: false,
            panel: DiagramPanel::default(),
        };
        view.reroute(cx);
        view
    }

    pub(super) fn diagram(&self) -> &Diagram {
        &self.diagram
    }

    pub(super) fn is_dirty(&self) -> bool {
        self.history.is_dirty() || self.restored_unsaved
    }

    /// Bumped by every change of the diagram.
    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    /// The diagram as GraphML, with the current routes when they are up to date.
    pub(super) fn graphml(&self) -> String {
        rustgrid_diagram::graphml::write(&self.diagram, self.routes_valid.then_some(&self.routes))
    }

    /// The routes the canvas draws (empty while a background re-route is running; the exporters
    /// then draw those edges straight).
    pub(super) fn routes(&self) -> Routes {
        if self.routes_valid {
            self.routes.clone()
        } else {
            Routes::new()
        }
    }

    /// The selected tables and notes (relations share the id space and are left out): what
    /// Export → selection covers.
    pub(super) fn selected_items(&self) -> HashSet<u64> {
        self.selection
            .iter()
            .copied()
            .filter(|id| self.diagram.table(*id).is_some() || self.diagram.note(*id).is_some())
            .collect()
    }

    /// The file was written with `saved`: the tab is clean again unless the diagram changed
    /// while the write was running.
    pub(super) fn mark_saved(&mut self, saved: &Diagram, cx: &mut Context<'_, Self>) {
        if *self.diagram == *saved {
            self.history.mark_saved();
            self.restored_unsaved = false;
        }
        self.sync_dirty(cx);
        cx.notify();
    }

    /// Restored from unsaved session text: keep the tab unsaved until it is saved.
    pub(super) fn mark_restored_unsaved(&mut self) {
        self.restored_unsaved = true;
        self.last_dirty = true;
    }

    /// Lay out a diagram read without positions. Not an undo step: it is how the file opens.
    pub(super) fn initial_layout(&mut self, cx: &mut Context<'_, Self>) {
        rustgrid_diagram::layout(
            Rc::make_mut(&mut self.diagram),
            &self.sizes,
            &LayoutOptions::default(),
        );
        self.after_model_change(cx);
    }

    pub(super) fn set_banner(&mut self, lines: Vec<String>, cx: &mut Context<'_, Self>) {
        self.banner = lines;
        self.banner_details = None;
        cx.notify();
    }

    /// Report the tables that failed to load in the banner (their errors on hover).
    pub(super) fn set_load_failures(
        &mut self,
        failures: &[(String, String)],
        cx: &mut Context<'_, Self>,
    ) {
        if failures.is_empty() {
            return;
        }
        let tables: Vec<&str> = failures.iter().map(|(name, _)| name.as_str()).collect();
        self.banner = vec![
            t!(
                "diagram.tables_failed",
                count = failures.len(),
                tables = tables.join(", ")
            )
            .to_string(),
        ];
        self.banner_details = Some(
            failures
                .iter()
                .map(|(name, error)| format!("{name}: {error}"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
        cx.notify();
    }

    pub(super) fn set_loading(
        &mut self,
        loading: Option<(usize, usize)>,
        cx: &mut Context<'_, Self>,
    ) {
        self.loading = loading;
        cx.notify();
    }

    pub(super) fn set_load_error(&mut self, error: Option<String>, cx: &mut Context<'_, Self>) {
        self.load_error = error;
        cx.notify();
    }

    pub(super) fn set_source_ready(&mut self, ready: bool, cx: &mut Context<'_, Self>) {
        if self.source_ready != ready {
            self.source_ready = ready;
            cx.notify();
        }
    }

    pub(super) fn set_load_request(&mut self, request: DiagramLoadRequest) {
        self.load_request = Some(request);
    }

    pub(super) fn load_request(&self) -> Option<&DiagramLoadRequest> {
        self.load_request.as_ref()
    }

    /// A database diagram finished loading: show it (laid out already) and fit it. Not an undo
    /// step: it is how the tab opens.
    pub(super) fn install_loaded(&mut self, diagram: Diagram, cx: &mut Context<'_, Self>) {
        self.diagram = Rc::new(diagram);
        self.load_error = None;
        self.after_model_change(cx);
        self.fit(cx);
    }

    /// Add/Remove Tables: replace the diagram with `next` as one history entry.
    pub(super) fn apply_membership(&mut self, next: Diagram, cx: &mut Context<'_, Self>) {
        self.cancel_drag();
        let before = (*self.diagram).clone();
        self.diagram = Rc::new(next);
        self.record(before, cx);
    }

    /// Ask the app for Add/Remove Tables or Retry. Deferred like the file actions.
    fn request_source_action(&self, retry: bool, cx: &mut Context<'_, Self>) {
        let app = self.app.clone();
        let view = cx.entity();
        cx.defer(move |cx| {
            let _ = app.update(cx, |app, cx| {
                if retry {
                    app.retry_database_diagram(&view, cx);
                } else {
                    app.open_diagram_membership(&view, cx);
                }
            });
        });
    }

    /// Ask the app to save / export this tab. Deferred: the app reads this view, which is still
    /// being updated while a toolbar listener runs.
    fn request_file_action(&mut self, action: DiagramFileAction, cx: &mut Context<'_, Self>) {
        self.flush_panel_drafts(cx);
        let app = self.app.clone();
        let view = cx.entity();
        cx.defer(move |cx| {
            let _ = app.update(cx, |app, cx| app.diagram_file_action(&view, action, cx));
        });
    }

    pub(super) fn set_theme(&mut self, theme: Theme, cx: &mut Context<'_, Self>) {
        if self.theme != theme {
            self.theme = theme;
            cx.notify();
        }
    }

    fn canvas_size(&self) -> DSize {
        let bounds = self.canvas_bounds.get();
        DSize {
            width: f32::from(bounds.size.width),
            height: f32::from(bounds.size.height),
        }
    }

    /// A window position in canvas-local screen coordinates.
    fn local(&self, position: Point<Pixels>) -> DPoint {
        let origin = self.canvas_bounds.get().origin;
        DPoint {
            x: f32::from(position.x - origin.x),
            y: f32::from(position.y - origin.y),
        }
    }

    fn world_at(&self, position: Point<Pixels>) -> DPoint {
        screen_to_world(self.viewport, self.local(position))
    }

    /// The tables a Move drag is carrying.
    fn moving_tables(&self) -> BTreeSet<u64> {
        match &self.drag {
            Some(DragOp::Move { origins, .. }) => origins.iter().map(|(id, _)| *id).collect(),
            _ => BTreeSet::new(),
        }
    }

    /// Rebuild the drawn edges and the hit-test index from the current positions: a routed edge
    /// keeps its route unless one of its tables is being dragged, every other edge is straight.
    fn refresh_geometry(&mut self) {
        let moving = self.moving_tables();
        let options = route_options();
        let edges = self
            .diagram
            .relations
            .iter()
            .filter_map(|relation| {
                let dragged =
                    moving.contains(&relation.from.table) || moving.contains(&relation.to.table);
                let routed = (self.routes_valid && !dragged)
                    .then(|| self.routes.get(&relation.id))
                    .flatten()
                    .filter(|points| points.len() >= 2)
                    .cloned();
                routed
                    .or_else(|| {
                        rustgrid_diagram::straight(&self.diagram, &self.sizes, &options, relation)
                    })
                    .map(|points| (relation.id, points))
            })
            .collect();
        self.edges = Rc::new(edges);
        self.index = GridIndex::build(&self.diagram, &self.sizes, &self.edges);
    }

    /// Route every edge again: in place for a small diagram, on the blocking pool for a large one
    /// (the edges stay straight until the result lands).
    fn reroute(&mut self, cx: &mut Context<'_, Self>) {
        self.route_generation += 1;
        let generation = self.route_generation;
        self.routes_valid = false;
        if self.diagram.tables.len() > ASYNC_ROUTE_TABLES {
            let diagram = (*self.diagram).clone();
            let sizes = (*self.sizes).clone();
            let job = self.runtime.spawn_blocking(move || {
                rustgrid_diagram::route_all(&diagram, &sizes, &route_options())
            });
            cx.spawn(async move |this, cx| {
                let Ok(routes) = job.await else {
                    return;
                };
                let _ = this.update(cx, |view, cx| {
                    if view.route_generation == generation {
                        view.routes = routes;
                        view.routes_valid = true;
                        view.refresh_geometry();
                        cx.notify();
                    }
                });
            })
            .detach();
        } else {
            self.routes = rustgrid_diagram::route_all(&self.diagram, &self.sizes, &route_options());
            self.routes_valid = true;
        }
        self.refresh_geometry();
    }

    /// After the model changed: re-measure, drop selected ids that are gone, re-route and tell
    /// the app when the unsaved state flipped.
    fn after_model_change(&mut self, cx: &mut Context<'_, Self>) {
        self.sizes = Rc::new(table_sizes(&self.diagram));
        let diagram = &self.diagram;
        self.selection.retain(|id| {
            diagram.table(*id).is_some()
                || diagram.note(*id).is_some()
                || diagram.relations.iter().any(|r| r.id == *id)
        });
        self.hover = None;
        self.revision += 1;
        self.reroute(cx);
        // Every edit reaches the app: the session (hot exit) records an unsaved diagram's text.
        self.last_dirty = self.is_dirty();
        self.notify_app(cx);
        cx.notify();
    }

    /// Tell the app when the unsaved state flipped.
    fn sync_dirty(&mut self, cx: &mut Context<'_, Self>) {
        let dirty = self.is_dirty();
        if dirty != self.last_dirty {
            self.last_dirty = dirty;
            self.notify_app(cx);
        }
        cx.notify();
    }

    /// Re-render the app (the tab title's `*`, the session). Deferred: the app re-renders from
    /// its own update, after this view's update has ended.
    fn notify_app(&self, cx: &mut Context<'_, Self>) {
        let app = self.app.clone();
        cx.defer(move |cx| {
            let _ = app.update(cx, |_, cx| cx.notify());
        });
    }

    /// One history entry for an edit that started from `before`.
    fn record(&mut self, before: Diagram, cx: &mut Context<'_, Self>) {
        if *self.diagram == before {
            return;
        }
        self.history.record(before);
        self.after_model_change(cx);
    }

    /// Commit one model edit (a panel control, a relationship drag) as one history entry, after
    /// the panel's typed-but-uncommitted fields.
    pub(super) fn apply_edit(&mut self, edit: DiagramEdit, cx: &mut Context<'_, Self>) {
        self.flush_panel_drafts(cx);
        self.commit_edit_now(edit, cx);
    }

    /// Commit `edit` as one history entry; a created relationship becomes the selection. `false`
    /// when nothing changed.
    pub(super) fn commit_edit_now(
        &mut self,
        edit: DiagramEdit,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        // A database diagram mirrors its schema: only a column's visibility is edited.
        let allowed =
            self.diagram.is_editable() || matches!(edit, DiagramEdit::ToggleColumnHidden { .. });
        if !allowed || self.drag.is_some() {
            return false;
        }
        let (changed, created) =
            commit_edit(Rc::make_mut(&mut self.diagram), &mut self.history, edit);
        if let Some(id) = created {
            self.selection = BTreeSet::from([id]);
        }
        if changed {
            self.after_model_change(cx);
        }
        changed
    }

    pub(super) fn theme(&self) -> Theme {
        self.theme
    }

    /// Show the main window's right-hand pane, which hosts this view's panel, when it was
    /// collapsed.
    fn open_side_pane(&self, cx: &mut Context<'_, Self>) {
        let app = self.app.clone();
        // Deferred: the app is not borrowed while this event handler runs, but a repaint of the
        // pane right now would read this view mid-update.
        cx.defer(move |cx| {
            let _ = app.update(cx, |app, cx| {
                if !app.diagram_panel_open {
                    app.diagram_panel_open = true;
                    cx.notify();
                }
            });
        });
    }

    /// Select only `id` (a table, relationship or note), as a click on it does.
    pub(super) fn select_only(&mut self, id: u64, cx: &mut Context<'_, Self>) {
        self.flush_panel_drafts(cx);
        self.selection = BTreeSet::from([id]);
        cx.notify();
    }

    pub(super) fn selection(&self) -> &BTreeSet<u64> {
        &self.selection
    }

    pub(super) fn undo(&mut self, cx: &mut Context<'_, Self>) {
        if self.drag.is_some() {
            return;
        }
        self.flush_panel_drafts(cx);
        if let Some(previous) = self.history.undo((*self.diagram).clone()) {
            self.diagram = Rc::new(previous);
            self.after_model_change(cx);
        }
    }

    pub(super) fn redo(&mut self, cx: &mut Context<'_, Self>) {
        if self.drag.is_some() {
            return;
        }
        self.flush_panel_drafts(cx);
        if let Some(next) = self.history.redo((*self.diagram).clone()) {
            self.diagram = Rc::new(next);
            self.after_model_change(cx);
        }
    }

    pub(super) fn auto_layout(&mut self, cx: &mut Context<'_, Self>) {
        if self.drag.is_some() {
            return;
        }
        self.flush_panel_drafts(cx);
        let before = (*self.diagram).clone();
        rustgrid_diagram::layout(
            Rc::make_mut(&mut self.diagram),
            &self.sizes,
            &LayoutOptions::default(),
        );
        self.record(before, cx);
    }

    pub(super) fn fit(&mut self, cx: &mut Context<'_, Self>) {
        let sizes = self.sizes.clone();
        self.viewport = match self
            .diagram
            .bounds(|table| sizes.get(&table.id).copied().unwrap_or_default())
        {
            Some(bounds) => fit_viewport(bounds, self.canvas_size()),
            None => Viewport::default(),
        };
        cx.notify();
    }

    /// Zoom In (`factor` > 1) / Zoom Out about the canvas centre.
    fn zoom_by(&mut self, factor: f32, cx: &mut Context<'_, Self>) {
        let canvas = self.canvas_size();
        let centre = DPoint {
            x: canvas.width / 2.0,
            y: canvas.height / 2.0,
        };
        self.viewport = zoom_about(self.viewport, centre, self.viewport.zoom * factor);
        cx.notify();
    }

    /// New Table: a table with an `id` primary key centred on `at` (world), or on the viewport
    /// centre, moved down-right while another table already sits exactly there. It is selected
    /// and its name is focused in the panel.
    pub(super) fn new_table(&mut self, at: Option<DPoint>, cx: &mut Context<'_, Self>) {
        if !self.diagram.is_editable() || self.drag.is_some() {
            return;
        }
        self.flush_panel_drafts(cx);
        let before = (*self.diagram).clone();
        let name = (1..)
            .map(|n| format!("table{n}"))
            .find(|name| before.tables.iter().all(|table| &table.name != name))
            .unwrap_or_default();
        let mut table = DiagramTable {
            id: before.next_id(),
            name,
            schema: None,
            columns: vec![DiagramColumn {
                name: "id".into(),
                data_type: "integer".into(),
                primary_key: true,
                not_null: true,
                hidden: false,
            }],
            pos: DPoint::default(),
        };
        let size = table_size(&table);
        let canvas = self.canvas_size();
        let centre = at.unwrap_or_else(|| {
            screen_to_world(
                self.viewport,
                DPoint {
                    x: canvas.width / 2.0,
                    y: canvas.height / 2.0,
                },
            )
        });
        let mut pos = DPoint {
            x: centre.x - size.width / 2.0,
            y: centre.y - size.height / 2.0,
        };
        while before
            .tables
            .iter()
            .any(|other| (other.pos.x - pos.x).abs() < 1.0 && (other.pos.y - pos.y).abs() < 1.0)
        {
            pos.x += CASCADE;
            pos.y += CASCADE;
        }
        table.pos = pos;
        let id = table.id;
        Rc::make_mut(&mut self.diagram).tables.push(table);
        self.selection = BTreeSet::from([id]);
        self.panel.focus_name = true;
        self.record(before, cx);
    }

    /// New Note: a note with placeholder text centred on the viewport, moved down-right while
    /// another note already sits exactly there. It is selected and its text is focused in the
    /// panel.
    pub(super) fn new_note(&mut self, cx: &mut Context<'_, Self>) {
        if !self.diagram.is_editable() || self.drag.is_some() {
            return;
        }
        self.flush_panel_drafts(cx);
        let before = (*self.diagram).clone();
        let canvas = self.canvas_size();
        let centre = screen_to_world(
            self.viewport,
            DPoint {
                x: canvas.width / 2.0,
                y: canvas.height / 2.0,
            },
        );
        let size = DEFAULT_NOTE_SIZE;
        let mut pos = DPoint {
            x: centre.x - size.width / 2.0,
            y: centre.y - size.height / 2.0,
        };
        while before
            .notes
            .iter()
            .any(|other| (other.pos.x - pos.x).abs() < 1.0 && (other.pos.y - pos.y).abs() < 1.0)
        {
            pos.x += CASCADE;
            pos.y += CASCADE;
        }
        let id = before.next_id();
        Rc::make_mut(&mut self.diagram).notes.push(DiagramNote {
            id,
            text: t!("diagram.note_placeholder").to_string(),
            pos,
            size,
        });
        self.selection = BTreeSet::from([id]);
        self.panel.focus_name = true;
        self.record(before, cx);
    }

    /// Delete: one item of a free diagram goes at once, more than one asks first through the
    /// shared confirm dialog. A database diagram only takes tables off, without asking.
    pub(super) fn delete_selection(&mut self, cx: &mut Context<'_, Self>) {
        if self.selection.is_empty() || self.drag.is_some() {
            return;
        }
        let count = self.selection.len();
        if self.diagram.is_editable() && count > 1 {
            let app = self.app.clone();
            let view = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = app.update(cx, |app, cx| {
                    app.delete_confirm = Some(DeleteConfirm::DiagramItems { view, count });
                    cx.notify();
                });
            });
            return;
        }
        self.delete_selection_now(cx);
    }

    /// Remove the selected tables (with their relationships) and relationships, as one history
    /// entry.
    pub(super) fn delete_selection_now(&mut self, cx: &mut Context<'_, Self>) {
        if self.selection.is_empty() || self.drag.is_some() {
            return;
        }
        let before = (*self.diagram).clone();
        let selection = std::mem::take(&mut self.selection);
        delete_items(Rc::make_mut(&mut self.diagram), &selection);
        self.record(before, cx);
        cx.notify();
    }

    pub(super) fn select_all(&mut self, cx: &mut Context<'_, Self>) {
        self.selection = self
            .diagram
            .tables
            .iter()
            .map(|table| table.id)
            .chain(self.diagram.relations.iter().map(|relation| relation.id))
            .chain(self.diagram.notes.iter().map(|note| note.id))
            .collect();
        cx.notify();
    }

    /// Move the selected tables and notes by `(dx, dy)` world units, as one history entry.
    fn nudge(&mut self, dx: f32, dy: f32, cx: &mut Context<'_, Self>) {
        if self.drag.is_some() {
            return;
        }
        let before = (*self.diagram).clone();
        let origins = item_origins(&before, &self.selection);
        move_items(Rc::make_mut(&mut self.diagram), &origins, dx, dy);
        self.record(before, cx);
    }

    /// Esc: cancel the drag in progress, otherwise clear the selection.
    fn escape(&mut self, cx: &mut Context<'_, Self>) {
        if !self.cancel_drag() {
            self.selection.clear();
        }
        cx.notify();
    }

    fn left_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        window.focus(&self.focus, cx);
        // A drag still active at a press lost its release (e.g. outside the window): finish it as
        // released so the canvas recovers, then handle this press normally.
        self.end_drag(cx);
        // The press takes the focus from a panel field: commit what was typed there first.
        self.flush_panel_drafts(cx);
        if self.space_down {
            self.drag = Some(DragOp::Pan {
                last: event.position,
            });
            cx.notify();
            return;
        }
        let world = self.world_at(event.position);
        let toggle = event.modifiers.control || event.modifiers.platform;
        let editable = self.diagram.is_editable();
        let hit = hit_test(
            &self.diagram,
            &self.sizes,
            &self.edges,
            &self.index,
            world,
            self.viewport.zoom,
            editable,
        );
        if event.click_count == 2 {
            match hit {
                // Double-click on a table: open the side pane (columns and relationships) if it is
                // collapsed, and edit the name there.
                Hit::Handle { table, .. } | Hit::Row { table, .. } | Hit::Header { table } => {
                    self.selection = BTreeSet::from([table]);
                    self.panel.focus_name = editable;
                    self.open_side_pane(cx);
                }
                // Double-click on a note: edit its text in the panel.
                Hit::Note { note } => {
                    self.selection = BTreeSet::from([note]);
                    self.panel.focus_name = editable;
                    self.open_side_pane(cx);
                }
                Hit::Empty if editable => self.new_table(Some(world), cx),
                _ => {}
            }
            cx.notify();
            return;
        }
        if let Hit::Handle { table, column } = hit
            && !toggle
            && let Some(source) = self.diagram.table(table)
        {
            let size = self.sizes.get(&table).copied().unwrap_or_default();
            let start = DPoint {
                x: source.pos.x + size.width,
                y: source.pos.y
                    + HEADER_HEIGHT
                    + ROW_HEIGHT * (source.row_of(column).unwrap_or(0) as f32 + 0.5),
            };
            self.drag = Some(DragOp::Connect {
                source: (table, column),
                start,
                current: world,
                target: Hit::Empty,
                pointer: event.position,
            });
            // Paint the window-level move/up listeners that drive the drag.
            cx.notify();
            return;
        }
        match hit {
            Hit::Handle { table: item, .. }
            | Hit::Row { table: item, .. }
            | Hit::Header { table: item }
            | Hit::Note { note: item } => {
                if toggle {
                    if !self.selection.remove(&item) {
                        self.selection.insert(item);
                    }
                } else {
                    let clicked = if self.selection.contains(&item) {
                        Some(item)
                    } else {
                        self.selection = BTreeSet::from([item]);
                        None
                    };
                    let origins = item_origins(&self.diagram, &self.selection);
                    self.drag = Some(DragOp::Move {
                        start: world,
                        before: (*self.diagram).clone(),
                        origins,
                        clicked,
                        pointer: event.position,
                    });
                }
            }
            Hit::Edge { relation } => {
                if !toggle {
                    self.selection.clear();
                }
                if !self.selection.remove(&relation) {
                    self.selection.insert(relation);
                }
            }
            Hit::Empty => {
                let base = if toggle {
                    self.selection.clone()
                } else {
                    BTreeSet::new()
                };
                self.selection = base.clone();
                self.drag = Some(DragOp::Marquee {
                    start: world,
                    current: world,
                    base,
                    pointer: event.position,
                });
            }
        }
        cx.notify();
    }

    fn middle_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        window.focus(&self.focus, cx);
        if self.drag.is_none() {
            self.drag = Some(DragOp::Pan {
                last: event.position,
            });
        }
        // Paint the window-level move/up listeners that drive the pan.
        cx.notify();
    }

    fn hover_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<'_, Self>) {
        if self.drag.is_some() {
            return;
        }
        let hit = hit_test(
            &self.diagram,
            &self.sizes,
            &self.edges,
            &self.index,
            self.world_at(event.position),
            self.viewport.zoom,
            self.diagram.is_editable(),
        );
        if self.hover != Some(hit) {
            self.hover = Some(hit);
            cx.notify();
        }
    }

    /// The wheel scrolls (Shift: horizontally); Ctrl/Cmd + wheel zooms about the pointer.
    fn wheel(&mut self, event: &ScrollEvent, cx: &mut Context<'_, Self>) {
        let (dx, dy) = match event.delta {
            ScrollDelta::Lines(delta) => (delta.x * WHEEL_LINE, delta.y * WHEEL_LINE),
            ScrollDelta::Pixels(delta) => (f32::from(delta.x), f32::from(delta.y)),
        };
        let zoom = self.viewport.zoom;
        if event.modifiers.control || event.modifiers.platform {
            if dy == 0.0 {
                return;
            }
            let anchor = self.local(event.position);
            self.viewport = zoom_about(
                self.viewport,
                anchor,
                zoom * WHEEL_ZOOM.powf(dy / WHEEL_LINE),
            );
        } else {
            let (dx, dy) = if event.modifiers.shift && dx == 0.0 {
                (dy, 0.0)
            } else {
                (dx, dy)
            };
            self.viewport.offset.x -= dx / zoom;
            self.viewport.offset.y -= dy / zoom;
        }
        if let Some(pointer) = self.drag_pointer() {
            self.apply_drag(pointer);
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Where the pointer was last seen by a Move or Marquee drag.
    fn drag_pointer(&self) -> Option<Point<Pixels>> {
        match &self.drag {
            Some(DragOp::Move { pointer, .. })
            | Some(DragOp::Marquee { pointer, .. })
            | Some(DragOp::Connect { pointer, .. }) => Some(*pointer),
            _ => None,
        }
    }

    /// Follow the pointer at `position` with the drag in progress.
    fn apply_drag(&mut self, position: Point<Pixels>) {
        let world = self.world_at(position);
        let zoom = self.viewport.zoom;
        let mut moved = false;
        match self.drag.as_mut() {
            Some(DragOp::Pan { last }) => {
                self.viewport.offset.x -= f32::from(position.x - last.x) / zoom;
                self.viewport.offset.y -= f32::from(position.y - last.y) / zoom;
                *last = position;
            }
            Some(DragOp::Move {
                start,
                origins,
                pointer,
                ..
            }) => {
                *pointer = position;
                let (dx, dy) = (world.x - start.x, world.y - start.y);
                move_items(Rc::make_mut(&mut self.diagram), origins, dx, dy);
                moved = true;
            }
            Some(DragOp::Marquee {
                start,
                current,
                base,
                pointer,
            }) => {
                *pointer = position;
                *current = world;
                let mut selection = base.clone();
                selection.extend(items_in_rect(
                    &self.diagram,
                    &self.sizes,
                    rect_from_points(*start, world),
                ));
                self.selection = selection;
            }
            Some(DragOp::Connect {
                current,
                target,
                pointer,
                ..
            }) => {
                *pointer = position;
                *current = world;
                *target = hit_test(
                    &self.diagram,
                    &self.sizes,
                    &self.edges,
                    &self.index,
                    world,
                    zoom,
                    false,
                );
            }
            None => {}
        }
        if moved {
            self.refresh_geometry();
        }
    }

    fn drag_moved(&mut self, position: Point<Pixels>, cx: &mut Context<'_, Self>) {
        if self.drag.is_none() {
            return;
        }
        self.apply_drag(position);
        self.ensure_autoscroll(cx);
        cx.notify();
    }

    /// Start the edge auto-scroll ticks while a Move/Marquee pointer sits near the canvas edge.
    fn ensure_autoscroll(&mut self, cx: &mut Context<'_, Self>) {
        if self.autoscrolling {
            return;
        }
        let Some(pointer) = self.drag_pointer() else {
            return;
        };
        if edge_scroll(self.canvas_size(), self.local(pointer)) == (0.0, 0.0) {
            return;
        }
        self.autoscrolling = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let keep = this
                    .update(cx, |view, cx| view.autoscroll_tick(cx))
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }

    /// One auto-scroll step; `false` once the drag ended or the pointer left the edge zone.
    fn autoscroll_tick(&mut self, cx: &mut Context<'_, Self>) -> bool {
        let pointer = self.drag_pointer();
        let step = pointer
            .map(|pointer| edge_scroll(self.canvas_size(), self.local(pointer)))
            .unwrap_or((0.0, 0.0));
        if !self.autoscrolling || step == (0.0, 0.0) {
            self.autoscrolling = false;
            return false;
        }
        let zoom = self.viewport.zoom;
        self.viewport.offset.x += step.0 / zoom;
        self.viewport.offset.y += step.1 / zoom;
        if let Some(pointer) = pointer {
            self.apply_drag(pointer);
        }
        cx.notify();
        true
    }

    /// The release: a moved selection becomes one history entry; a press on an already selected
    /// table that did not move selects only that table.
    fn end_drag(&mut self, cx: &mut Context<'_, Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        self.autoscrolling = false;
        match drag {
            DragOp::Move {
                before, clicked, ..
            } => {
                if *self.diagram == before {
                    if let Some(id) = clicked {
                        self.selection = BTreeSet::from([id]);
                    }
                    self.refresh_geometry();
                } else {
                    self.record(before, cx);
                }
            }
            DragOp::Connect {
                source: (table, column),
                target,
                ..
            } => {
                let from = self
                    .diagram
                    .table(table)
                    .and_then(|source| source.columns.get(column))
                    .map(|column| Endpoint {
                        table,
                        columns: vec![column.name.clone()],
                    });
                // A drop back on the source row itself is a cancel.
                if let (Some(from), Some(to)) = (from, drop_target(&self.diagram, target))
                    && from != to
                {
                    self.apply_edit(DiagramEdit::AddRelation { from, to }, cx);
                }
            }
            DragOp::Pan { .. } | DragOp::Marquee { .. } => {}
        }
        cx.notify();
    }

    /// Esc during a drag: put the tables back / restore the selection. `false` with no drag.
    fn cancel_drag(&mut self) -> bool {
        let Some(drag) = self.drag.take() else {
            return false;
        };
        self.autoscrolling = false;
        match drag {
            DragOp::Move { before, .. } => self.diagram = Rc::new(before),
            DragOp::Marquee { base, .. } => self.selection = base,
            DragOp::Pan { .. } | DragOp::Connect { .. } => {}
        }
        self.refresh_geometry();
        true
    }

    fn render_toolbar(&self, source_ready: bool, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        let item = |id: &'static str,
                    icon: &'static str,
                    label: &str,
                    enabled: bool,
                    action: ClickHandler| {
            ui::toolbar_item(id, icon, t!(label).to_string(), enabled, theme, action)
        };
        let mut bar = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_2()
            .h(px(34.0))
            .flex_none()
            .bg(rgb(theme.toolbar_bg))
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(item(
                "diagram-save",
                "icons/save.svg",
                "diagram.save",
                true,
                Box::new(cx.listener(|this, _, _, cx| {
                    this.request_file_action(DiagramFileAction::Save, cx)
                })),
            ))
            .child(item(
                "diagram-save-as",
                "icons/save.svg",
                "diagram.save_as",
                true,
                Box::new(cx.listener(|this, _, _, cx| {
                    this.request_file_action(DiagramFileAction::SaveAs, cx)
                })),
            ))
            .child(item(
                "diagram-export",
                "icons/export.svg",
                "diagram.export",
                true,
                Box::new(cx.listener(|this, _, _, cx| {
                    this.request_file_action(DiagramFileAction::Export, cx)
                })),
            ))
            .child(ui::toolbar_separator(theme))
            .child(item(
                "diagram-undo",
                "icons/undo-2.svg",
                "diagram.undo",
                self.history.can_undo(),
                Box::new(cx.listener(|this, _, _, cx| this.undo(cx))),
            ))
            .child(item(
                "diagram-redo",
                "icons/redo-2.svg",
                "diagram.redo",
                self.history.can_redo(),
                Box::new(cx.listener(|this, _, _, cx| this.redo(cx))),
            ))
            .child(ui::toolbar_separator(theme))
            .child(item(
                "diagram-auto-layout",
                "icons/layout-dashboard.svg",
                "diagram.auto_layout",
                !self.diagram.tables.is_empty(),
                Box::new(cx.listener(|this, _, _, cx| this.auto_layout(cx))),
            ))
            .child(item(
                "diagram-fit",
                "icons/maximize.svg",
                "diagram.fit",
                true,
                Box::new(cx.listener(|this, _, _, cx| this.fit(cx))),
            ))
            .child(item(
                "diagram-zoom-out",
                "icons/minus.svg",
                "diagram.zoom_out",
                self.viewport.zoom > MIN_ZOOM,
                Box::new(cx.listener(|this, _, _, cx| this.zoom_by(1.0 / ZOOM_STEP, cx))),
            ))
            .child(
                div()
                    .w(px(44.0))
                    .flex_none()
                    .text_center()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.text_muted))
                    .child(format!("{:.0}%", self.viewport.zoom * 100.0)),
            )
            .child(item(
                "diagram-zoom-in",
                "icons/plus.svg",
                "diagram.zoom_in",
                self.viewport.zoom < MAX_ZOOM,
                Box::new(cx.listener(|this, _, _, cx| this.zoom_by(ZOOM_STEP, cx))),
            ));
        if self.diagram.is_editable() {
            bar = bar
                .child(ui::toolbar_separator(theme))
                .child(item(
                    "diagram-new-table",
                    "icons/new_table.svg",
                    "diagram.new_table",
                    true,
                    Box::new(cx.listener(|this, _, _, cx| this.new_table(None, cx))),
                ))
                .child(item(
                    "diagram-new-note",
                    "icons/file-text.svg",
                    "diagram.new_note",
                    true,
                    Box::new(cx.listener(|this, _, _, cx| this.new_note(cx))),
                ));
        } else {
            // Needs the source connection open (and its profile still saved).
            bar = bar.child(ui::toolbar_separator(theme)).child(item(
                "diagram-add-remove-tables",
                "icons/tables.svg",
                "diagram.add_remove_tables",
                source_ready && self.loading.is_none(),
                Box::new(cx.listener(|this, _, _, cx| this.request_source_action(false, cx))),
            ));
        }
        bar
    }
}

impl DiagramView {
    /// The read warnings, one per line, with a dismiss button.
    fn render_banner(&self, cx: &mut Context<'_, Self>) -> Option<impl IntoElement> {
        if self.banner.is_empty() {
            return None;
        }
        let theme = self.theme;
        Some(
            div()
                .flex()
                .flex_row()
                .items_start()
                .gap_2()
                .px_3()
                .py_1p5()
                .flex_none()
                .bg(rgb(theme.toolbar_bg))
                .border_b_1()
                .border_color(rgb(theme.border))
                .text_size(px(12.0))
                .child(
                    svg()
                        .path("icons/warning.svg")
                        .size(px(14.0))
                        .flex_none()
                        .mt_0p5()
                        .text_color(rgb(theme.warning)),
                )
                .child(
                    div()
                        .id("diagram-banner-lines")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .max_h(px(96.0))
                        .overflow_y_scroll()
                        .children(self.banner.iter().map(|line| div().child(line.clone())))
                        .when_some(self.banner_details.clone(), |lines, details| {
                            lines.tooltip(ui::text_tooltip(details))
                        }),
                )
                .child(
                    div()
                        .id("diagram-banner-dismiss")
                        .flex_none()
                        .cursor_pointer()
                        .rounded_sm()
                        .p_0p5()
                        .hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
                        .on_click(cx.listener(|this, _, _, cx| this.set_banner(Vec::new(), cx)))
                        .child(
                            svg()
                                .path("icons/close.svg")
                                .size(px(14.0))
                                .text_color(rgb(theme.text_muted)),
                        ),
                ),
        )
    }
}

impl DiagramView {
    /// Over the canvas: "Loading… n/N" while a database diagram loads, or its error with Retry.
    fn render_load_state(&self, cx: &mut Context<'_, Self>) -> Option<impl IntoElement> {
        let theme = self.theme;
        let overlay = || {
            div()
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_3()
                .occlude()
                .bg(rgb(theme.editor_bg))
                .text_size(px(13.0))
                .text_color(rgb(theme.text_muted))
        };
        if let Some((done, total)) = self.loading {
            return Some(
                overlay()
                    .child(t!("diagram.loading", done = done, total = total).to_string())
                    .into_any_element(),
            );
        }
        let error = self.load_error.clone()?;
        Some(
            overlay()
                .child(
                    svg()
                        .path("icons/warning.svg")
                        .size(px(24.0))
                        .text_color(rgb(theme.warning)),
                )
                .child(
                    div()
                        .max_w(px(520.0))
                        .text_center()
                        .text_color(rgb(theme.text))
                        .child(error),
                )
                .child(ui::button(
                    "diagram-retry",
                    t!("diagram.retry").to_string(),
                    ButtonKind::Default,
                    theme,
                    cx.listener(|this, _, _, cx| this.request_source_action(true, cx)),
                ))
                .into_any_element(),
        )
    }
}

impl Render for DiagramView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        if let Some(app) = self.app.upgrade() {
            self.theme = app.read(cx).theme;
        }
        let source_ready = self.source_ready;
        let theme = self.theme;
        let input = PaintInput {
            diagram: self.diagram.clone(),
            sizes: self.sizes.clone(),
            edges: self.edges.clone(),
            viewport: self.viewport,
            selection: self.selection.clone(),
            hover: self.hover,
            marquee: match &self.drag {
                Some(DragOp::Marquee { start, current, .. }) => {
                    Some(rect_from_points(*start, *current))
                }
                _ => None,
            },
            handles: self.diagram.is_editable(),
            connect: match &self.drag {
                Some(DragOp::Connect {
                    start,
                    current,
                    target,
                    ..
                }) => Some((*start, *current, *target)),
                _ => None,
            },
            theme,
        };
        let bounds_cell = self.canvas_bounds.clone();
        // The key context covers the canvas only, so the panel's fields keep their own keys
        // (Delete, arrows, Escape, Space). Save is bound on the tab root (`DIAGRAM_TAB_CONTEXT`).
        let host = div()
            .id("diagram-view")
            .key_context(DIAGRAM_CONTEXT)
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .on_action(cx.listener(|this, _: &DiagramUndo, _, cx| this.undo(cx)))
            .on_action(cx.listener(|this, _: &DiagramRedo, _, cx| this.redo(cx)))
            .on_action(cx.listener(|this, _: &DiagramDelete, _, cx| this.delete_selection(cx)))
            .on_action(cx.listener(|this, _: &DiagramSelectAll, _, cx| this.select_all(cx)))
            .on_action(cx.listener(|this, _: &DiagramFit, _, cx| this.fit(cx)))
            .on_action(cx.listener(|this, _: &DiagramZoomIn, _, cx| this.zoom_by(ZOOM_STEP, cx)))
            .on_action(
                cx.listener(|this, _: &DiagramZoomOut, _, cx| this.zoom_by(1.0 / ZOOM_STEP, cx)),
            )
            .on_action(cx.listener(|this, _: &DiagramNudgeLeft, _, cx| this.nudge(-NUDGE, 0.0, cx)))
            .on_action(cx.listener(|this, _: &DiagramNudgeRight, _, cx| this.nudge(NUDGE, 0.0, cx)))
            .on_action(cx.listener(|this, _: &DiagramNudgeUp, _, cx| this.nudge(0.0, -NUDGE, cx)))
            .on_action(cx.listener(|this, _: &DiagramNudgeDown, _, cx| this.nudge(0.0, NUDGE, cx)))
            .on_action(
                cx.listener(|this, _: &DiagramNudgeLeftFine, _, cx| {
                    this.nudge(-NUDGE_FINE, 0.0, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &DiagramNudgeRightFine, _, cx| {
                    this.nudge(NUDGE_FINE, 0.0, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &DiagramNudgeUpFine, _, cx| this.nudge(0.0, -NUDGE_FINE, cx)),
            )
            .on_action(
                cx.listener(|this, _: &DiagramNudgeDownFine, _, cx| {
                    this.nudge(0.0, NUDGE_FINE, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &DiagramCancel, _, cx| this.escape(cx)))
            // Space only marks "pan with the left button"; the keystroke keeps propagating.
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, _| {
                if event.keystroke.key == "space" {
                    this.space_down = true;
                }
            }))
            .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, _| {
                if event.keystroke.key == "space" {
                    this.space_down = false;
                }
            }))
            .child(
                div()
                    .id("diagram-canvas")
                    .relative()
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_hidden()
                    .bg(rgb(theme.diagram_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event, window, cx| this.left_down(event, window, cx)),
                    )
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(|this, event, window, cx| this.middle_down(event, window, cx)),
                    )
                    .on_mouse_move(cx.listener(|this, event, _, cx| this.hover_move(event, cx)))
                    .on_scroll(cx.listener(|this, event, _, cx| this.wheel(event, cx)))
                    .child(
                        canvas(
                            move |bounds, _window, _cx| bounds_cell.set(bounds),
                            move |bounds, (), window, cx| paint_diagram(&input, bounds, window, cx),
                        )
                        .size_full(),
                    )
                    .children(self.render_load_state(cx)),
            );
        let mut root = div()
            .key_context(DIAGRAM_TAB_CONTEXT)
            .on_action(cx.listener(|this, _: &DiagramSave, _, cx| {
                this.request_file_action(DiagramFileAction::Save, cx)
            }))
            .flex()
            .flex_col()
            .flex_1()
            .size_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .child(self.render_toolbar(source_ready, cx))
            .children(self.render_banner(cx))
            .child(div().flex().flex_row().flex_1().min_h(px(0.0)).child(host));
        // A drag listens at the window level (capture phase), so it keeps following the pointer
        // outside the canvas and never misses the release — the grid fill handle's pattern.
        if self.drag.is_some() {
            let weak = cx.weak_entity();
            root = root.child(
                canvas(
                    |_bounds, _window, _cx| {},
                    move |_bounds, (), window, _cx| {
                        let move_weak = weak.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _window, cx| {
                            if phase != DispatchPhase::Capture {
                                return;
                            }
                            let _ = move_weak
                                .update(cx, |view, cx| view.drag_moved(event.position, cx));
                        });
                        let up_weak = weak.clone();
                        window.on_mouse_event(move |_event: &MouseUpEvent, phase, _window, cx| {
                            if phase != DispatchPhase::Capture {
                                return;
                            }
                            let _ = up_weak.update(cx, |view, cx| view.end_drag(cx));
                        });
                    },
                )
                .absolute()
                .inset_0(),
            );
        }
        root
    }
}

/// What one frame of the canvas paints.
struct PaintInput {
    diagram: Rc<Diagram>,
    sizes: Rc<HashMap<u64, DSize>>,
    edges: Rc<EdgeLines>,
    viewport: Viewport,
    selection: BTreeSet<u64>,
    hover: Option<Hit>,
    marquee: Option<DRect>,
    /// Row side handles are shown on hover (free diagrams).
    handles: bool,
    /// A relationship drag: the guide line's ends (world) and what it is over.
    connect: Option<(DPoint, DPoint, Hit)>,
    theme: Theme,
}

fn hsla(color: u32) -> Hsla {
    rgb(color).into()
}

/// `shape_line` refuses newlines (a debug assertion), so every control character becomes a space.
fn shapeable_text(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

fn shape_text(text: &str, size: f32, color: u32, bold: bool, window: &Window) -> ShapedLine {
    let text = shapeable_text(text);
    let mut font = window.text_style().font();
    if bold {
        font.weight = FontWeight::BOLD;
    }
    let run = TextRun {
        len: text.len(),
        font,
        color: hsla(color),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(SharedString::from(text), px(size), &[run], None)
}

/// The crow's-foot mark at an edge end: `tip` is the port on the box, `next` the following route
/// point. A "many" end gets a crow's foot and a bar, a "one" end a bar.
fn end_mark(
    builder: &mut PathBuilder,
    tip: DPoint,
    next: DPoint,
    many: bool,
    to_px: &impl Fn(DPoint) -> Point<Pixels>,
) {
    let (dx, dy) = (next.x - tip.x, next.y - tip.y);
    let length = (dx * dx + dy * dy).sqrt();
    if length < 1e-3 {
        return;
    }
    let (ux, uy) = (dx / length, dy / length);
    let (px_, py_) = (-uy, ux);
    let at = |along: f32, across: f32| DPoint {
        x: tip.x + ux * along + px_ * across,
        y: tip.y + uy * along + py_ * across,
    };
    let mut line = |a: DPoint, b: DPoint| {
        builder.move_to(to_px(a));
        builder.line_to(to_px(b));
    };
    if many {
        let base = at(12.0, 0.0);
        line(base, at(0.0, 6.0));
        line(base, at(0.0, -6.0));
        line(at(16.0, 6.0), at(16.0, -6.0));
    } else {
        line(at(8.0, 6.0), at(8.0, -6.0));
    }
}

/// Paint the visible part of the diagram: edges first, then the boxes, then the marquee.
/// World units between two minor grid lines.
const GRID_STEP: f32 = 20.0;
/// Every this many minor lines is a major line.
const GRID_MAJOR_EVERY: i64 = 5;
/// Minor lines closer than this many pixels are not drawn (zoomed far out).
const GRID_MIN_SPACING: f32 = 8.0;

/// The grid lines crossing the screen span `0..extent` along one axis: each line's screen
/// coordinate and whether it is a major line. Minor lines are left out when the zoom packs them
/// closer than `GRID_MIN_SPACING`, so a zoomed-out canvas keeps only the major lines.
fn grid_lines(offset: f32, zoom: f32, extent: f32) -> Vec<(f32, bool)> {
    let spacing = GRID_STEP * zoom;
    if spacing <= 0.0 || extent <= 0.0 {
        return Vec::new();
    }
    let minor = spacing >= GRID_MIN_SPACING;
    let first = (offset / GRID_STEP).floor() as i64;
    let last = ((offset + extent / zoom) / GRID_STEP).ceil() as i64;
    (first..=last)
        .filter_map(|index| {
            let major = index.rem_euclid(GRID_MAJOR_EVERY) == 0;
            if !major && !minor {
                return None;
            }
            let screen = (index as f32 * GRID_STEP - offset) * zoom;
            (0.0..extent).contains(&screen).then_some((screen, major))
        })
        .collect()
}

/// The canvas's square grid, painted under everything else and moving with the viewport.
fn paint_grid(viewport: Viewport, bounds: Bounds<Pixels>, theme: &Theme, window: &mut Window) {
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    let color = |major: bool| {
        hsla(if major {
            theme.diagram_grid_major
        } else {
            theme.diagram_grid
        })
    };
    for (x, major) in grid_lines(viewport.offset.x, viewport.zoom, width) {
        window.paint_quad(gpui::fill(
            Bounds::new(
                point(bounds.origin.x + px(x.floor()), bounds.origin.y),
                size(px(1.0), bounds.size.height),
            ),
            color(major),
        ));
    }
    for (y, major) in grid_lines(viewport.offset.y, viewport.zoom, height) {
        window.paint_quad(gpui::fill(
            Bounds::new(
                point(bounds.origin.x, bounds.origin.y + px(y.floor())),
                size(bounds.size.width, px(1.0)),
            ),
            color(major),
        ));
    }
}

fn paint_diagram(input: &PaintInput, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let theme = input.theme;
    let viewport = input.viewport;
    let origin = bounds.origin;
    let to_px = |world: DPoint| {
        let screen = world_to_screen(viewport, world);
        point(origin.x + px(screen.x), origin.y + px(screen.y))
    };
    let visible = rect_from_points(
        screen_to_world(viewport, DPoint::default()),
        screen_to_world(
            viewport,
            DPoint {
                x: f32::from(bounds.size.width),
                y: f32::from(bounds.size.height),
            },
        ),
    );
    // Crow's feet stick out of an edge's bounds by a few world units.
    let visible_edges = DRect {
        origin: DPoint {
            x: visible.origin.x - 20.0,
            y: visible.origin.y - 20.0,
        },
        size: DSize {
            width: visible.size.width + 40.0,
            height: visible.size.height + 40.0,
        },
    };
    let cardinality: HashMap<u64, Cardinality> = input
        .diagram
        .relations
        .iter()
        .map(|relation| (relation.id, relation.cardinality))
        .collect();
    let foreign_keys: HashSet<(u64, &str)> = input
        .diagram
        .relations
        .iter()
        .flat_map(|relation| {
            relation
                .from
                .columns
                .iter()
                .map(move |column| (relation.from.table, column.as_str()))
        })
        .collect();

    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        paint_grid(viewport, bounds, &theme, window);
        for (relation, points) in input.edges.iter() {
            if points.len() < 2 || !intersects(polyline_bounds(points), visible_edges) {
                continue;
            }
            let selected = input.selection.contains(relation);
            let mut builder = PathBuilder::stroke(px(if selected { 2.0 } else { 1.25 }));
            builder.move_to(to_px(points[0]));
            for point in &points[1..] {
                builder.line_to(to_px(*point));
            }
            let (from_many, to_many) = match cardinality.get(relation) {
                Some(Cardinality::OneToOne) => (false, false),
                Some(Cardinality::ManyToMany) => (true, true),
                _ => (true, false),
            };
            let last = points.len() - 1;
            end_mark(&mut builder, points[0], points[1], from_many, &to_px);
            end_mark(
                &mut builder,
                points[last],
                points[last - 1],
                to_many,
                &to_px,
            );
            if let Ok(path) = builder.build() {
                window.paint_path(
                    path,
                    hsla(if selected {
                        theme.brand
                    } else {
                        theme.text_muted
                    }),
                );
            }
        }

        for table in input.diagram.tables.iter() {
            let size = input.sizes.get(&table.id).copied().unwrap_or_default();
            if !intersects(
                DRect {
                    origin: table.pos,
                    size,
                },
                visible,
            ) {
                continue;
            }
            paint_table(input, table, size, &foreign_keys, &to_px, window, cx);
        }

        // Notes sit above the tables (hit-testing checks them first).
        for note in input.diagram.notes.iter() {
            if intersects(note_rect(note), visible) {
                paint_note(input, note, &to_px, window, cx);
            }
        }

        if let Some((start, end, _)) = input.connect {
            let mut builder = PathBuilder::stroke(px(1.5));
            builder.move_to(to_px(start));
            builder.line_to(to_px(end));
            if let Ok(path) = builder.build() {
                window.paint_path(path, hsla(theme.brand));
            }
        }

        if let Some(marquee) = input.marquee {
            let bounds = Bounds::from_corners(
                to_px(marquee.origin),
                to_px(DPoint {
                    x: marquee.origin.x + marquee.size.width,
                    y: marquee.origin.y + marquee.size.height,
                }),
            );
            let mut fill = hsla(theme.brand);
            fill.a = 0.12;
            window.paint_quad(quad(
                bounds,
                px(0.0),
                fill,
                px(1.0),
                hsla(theme.brand),
                BorderStyle::Solid,
            ));
        }
    });
}

/// One note: its box and (from 40% zoom up) its text, one shaped line per text line, clipped to
/// the box.
fn paint_note(
    input: &PaintInput,
    note: &DiagramNote,
    to_px: &impl Fn(DPoint) -> Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let theme = input.theme;
    let zoom = input.viewport.zoom;
    let top_left = to_px(note.pos);
    let box_bounds = Bounds {
        origin: top_left,
        size: gpui::size(px(note.size.width * zoom), px(note.size.height * zoom)),
    };
    let selected = input.selection.contains(&note.id);
    let radius = px((4.0 * zoom).min(6.0));
    window.paint_quad(quad(
        box_bounds,
        radius,
        hsla(theme.note_bg),
        px(if selected { 2.0 } else { 1.0 }),
        hsla(if selected { theme.brand } else { theme.border }),
        BorderStyle::Solid,
    ));
    if zoom < LOD_ZOOM {
        return;
    }
    let padding = px(TEXT_PADDING * zoom);
    let line_height = px(ROW_HEIGHT * zoom);
    let bottom = top_left.y + box_bounds.size.height;
    window.with_content_mask(Some(ContentMask { bounds: box_bounds }), |window| {
        for (index, text) in note.text.split('\n').enumerate() {
            let top = top_left.y + px(TEXT_PADDING / 2.0 * zoom) + line_height * index as f32;
            if top >= bottom {
                break;
            }
            if text.is_empty() {
                continue;
            }
            let line = shape_text(text, FONT_SIZE * zoom, theme.text, false, window);
            let _ = line.paint(
                point(top_left.x + padding, top),
                line_height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
    });
}

/// One table box: header with the name, then (from 40% zoom up) a row per column with its key
/// marker, name and type.
#[allow(clippy::too_many_arguments)]
fn paint_table(
    input: &PaintInput,
    table: &DiagramTable,
    size: DSize,
    foreign_keys: &HashSet<(u64, &str)>,
    to_px: &impl Fn(DPoint) -> Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let theme = input.theme;
    let zoom = input.viewport.zoom;
    let top_left = to_px(table.pos);
    let box_bounds = Bounds {
        origin: top_left,
        size: gpui::size(px(size.width * zoom), px(size.height * zoom)),
    };
    let selected = input.selection.contains(&table.id);
    let radius = px((4.0 * zoom).min(6.0));
    window.paint_quad(quad(
        box_bounds,
        radius,
        hsla(theme.dialog_bg),
        px(0.0),
        hsla(theme.border),
        BorderStyle::Solid,
    ));
    let header = Bounds {
        origin: top_left,
        size: gpui::size(box_bounds.size.width, px(HEADER_HEIGHT * zoom)),
    };
    window.paint_quad(quad(
        header,
        Corners {
            top_left: radius,
            top_right: radius,
            bottom_right: px(0.0),
            bottom_left: px(0.0),
        },
        hsla(theme.header_bg),
        px(0.0),
        hsla(theme.border),
        BorderStyle::Solid,
    ));
    let padding = px(TEXT_PADDING * zoom);
    window.with_content_mask(Some(ContentMask { bounds: box_bounds }), |window| {
        let title = table_title(table);
        if zoom < LOD_ZOOM {
            let font = (FONT_SIZE * 2.0 * zoom).clamp(5.0, FONT_SIZE);
            let line = shape_text(&title, font, theme.text, true, window);
            let _ = line.paint(
                point(top_left.x + padding, top_left.y),
                header.size.height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
            return;
        }
        let font = FONT_SIZE * zoom;
        let line = shape_text(&title, font, theme.text, true, window);
        let _ = line.paint(
            point(top_left.x + padding, top_left.y),
            header.size.height,
            TextAlign::Left,
            None,
            window,
            cx,
        );
        let row_height = px(ROW_HEIGHT * zoom);
        let right = top_left.x + box_bounds.size.width;
        for (row_index, (index, column)) in table.shown_columns().enumerate() {
            let top = top_left.y + px((HEADER_HEIGHT + ROW_HEIGHT * row_index as f32) * zoom);
            let hovered = matches!(
                input.hover,
                Some(Hit::Row { table: id, column: row } | Hit::Handle { table: id, column: row })
                    if id == table.id && row == index
            );
            let targeted = matches!(
                input.connect,
                Some((_, _, Hit::Row { table: id, column: row })) if id == table.id && row == index
            );
            if hovered || targeted {
                let mut fill = hsla(theme.tree_hover_bg);
                if targeted {
                    fill = hsla(theme.brand);
                    fill.a = 0.18;
                }
                window.paint_quad(gpui::fill(
                    Bounds {
                        origin: point(top_left.x, top),
                        size: gpui::size(box_bounds.size.width, row_height),
                    },
                    fill,
                ));
            }
            let marker = if column.primary_key {
                Some(("PK", theme.brand))
            } else if foreign_keys.contains(&(table.id, column.name.as_str())) {
                Some(("FK", theme.text_muted))
            } else {
                None
            };
            if let Some((marker, color)) = marker {
                let line = shape_text(marker, font * 0.8, color, true, window);
                let _ = line.paint(
                    point(top_left.x + padding, top),
                    row_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
            let name = shape_text(&column.name, font, theme.text, column.not_null, window);
            let _ = name.paint(
                point(top_left.x + padding + px(KEY_WIDTH * zoom), top),
                row_height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
            if !column.data_type.is_empty() {
                let kind = shape_text(&column.data_type, font, theme.text_muted, false, window);
                let _ = kind.paint(
                    point(right - padding - kind.width(), top),
                    row_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
        }
    });
    let header_target = matches!(
        input.connect,
        Some((_, _, Hit::Header { table: id })) if id == table.id
    );
    let highlighted = selected || header_target;
    window.paint_quad(quad(
        box_bounds,
        radius,
        gpui::transparent_black(),
        px(if highlighted { 2.0 } else { 1.0 }),
        hsla(if highlighted {
            theme.brand
        } else {
            theme.border
        }),
        BorderStyle::Solid,
    ));
    // The hovered row's side handle, outside the clip so it shows over the border.
    if input.handles
        && input.connect.is_none()
        && zoom >= LOD_ZOOM
        && let Some(Hit::Row { table: id, column } | Hit::Handle { table: id, column }) =
            input.hover
        && id == table.id
    {
        let row = table.row_of(column).unwrap_or(0);
        let centre_y = top_left.y + px((HEADER_HEIGHT + ROW_HEIGHT * (row as f32 + 0.5)) * zoom);
        let right = top_left.x + box_bounds.size.width;
        let handle = Bounds {
            origin: point(right - px(HANDLE_RADIUS), centre_y - px(HANDLE_RADIUS)),
            size: gpui::size(px(2.0 * HANDLE_RADIUS), px(2.0 * HANDLE_RADIUS)),
        };
        window.paint_quad(quad(
            handle,
            px(HANDLE_RADIUS),
            hsla(theme.dialog_bg),
            px(1.5),
            hsla(theme.brand),
            BorderStyle::Solid,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustgrid_diagram::{DiagramColumn, Origin};

    fn close(a: DPoint, b: DPoint) -> bool {
        (a.x - b.x).abs() < 1e-3 && (a.y - b.y).abs() < 1e-3
    }

    #[test]
    fn diagram_grid_lines_follow_the_viewport() {
        // 100% zoom, no offset: a line every 20px, every fifth one major.
        let lines = grid_lines(0.0, 1.0, 100.0);
        assert_eq!(
            lines,
            vec![
                (0.0, true),
                (20.0, false),
                (40.0, false),
                (60.0, false),
                (80.0, false)
            ]
        );
        // Panning by half a cell shifts every line by half a cell.
        let shifted = grid_lines(10.0, 1.0, 60.0);
        assert_eq!(shifted.first(), Some(&(10.0, false)));
        // A negative offset still marks world multiples of 100 as major.
        assert!(grid_lines(-100.0, 1.0, 10.0).contains(&(0.0, true)));
        // Zoomed far out, the minor lines are dropped and only major ones remain.
        let far = grid_lines(0.0, 0.2, 400.0);
        assert!(!far.is_empty());
        assert!(far.iter().all(|(_, major)| *major));
        assert!(far.iter().all(|(x, _)| (0.0..400.0).contains(x)));
    }

    #[test]
    fn diagram_shaped_text_is_one_line() {
        assert_eq!(shapeable_text("plain"), "plain");
        assert_eq!(shapeable_text("a\nb\r\nc\td\u{7}"), "a b  c d ");
        assert!(!shapeable_text("x\ny\u{85}").chars().any(char::is_control));
    }

    #[test]
    fn diagram_world_screen_round_trips_at_every_zoom() {
        let world = DPoint {
            x: 123.5,
            y: -47.25,
        };
        for zoom in [0.1, 0.4, 1.0, 2.5, 4.0] {
            let viewport = Viewport {
                offset: DPoint { x: -30.0, y: 80.0 },
                zoom,
            };
            let screen = world_to_screen(viewport, world);
            assert!(
                close(screen_to_world(viewport, screen), world),
                "zoom {zoom}"
            );
        }
        let viewport = Viewport {
            offset: DPoint { x: 10.0, y: 20.0 },
            zoom: 2.0,
        };
        assert!(close(
            world_to_screen(viewport, DPoint { x: 15.0, y: 20.0 }),
            DPoint { x: 10.0, y: 0.0 }
        ));
    }

    #[test]
    fn diagram_zoom_keeps_the_point_under_the_pointer() {
        let viewport = Viewport {
            offset: DPoint { x: 50.0, y: -20.0 },
            zoom: 1.0,
        };
        let anchor = DPoint { x: 300.0, y: 200.0 };
        let under = screen_to_world(viewport, anchor);
        for zoom in [0.1, 0.5, 2.0, 4.0] {
            let zoomed = zoom_about(viewport, anchor, zoom);
            assert_eq!(zoomed.zoom, zoom);
            assert!(close(screen_to_world(zoomed, anchor), under), "zoom {zoom}");
        }
        // Out-of-range zooms are clamped and still anchored.
        let zoomed = zoom_about(viewport, anchor, 10.0);
        assert_eq!(zoomed.zoom, MAX_ZOOM);
        assert!(close(screen_to_world(zoomed, anchor), under));
        assert_eq!(zoom_about(viewport, anchor, 0.01).zoom, MIN_ZOOM);
    }

    #[test]
    fn diagram_fit_shows_the_whole_diagram_centred() {
        let bounds = DRect {
            origin: DPoint { x: 100.0, y: 100.0 },
            size: DSize {
                width: 2000.0,
                height: 500.0,
            },
        };
        let canvas = DSize {
            width: 1080.0,
            height: 800.0,
        };
        let viewport = fit_viewport(bounds, canvas);
        assert!((viewport.zoom - 0.5).abs() < 1e-3);
        let top_left = world_to_screen(viewport, bounds.origin);
        let bottom_right = world_to_screen(
            viewport,
            DPoint {
                x: 2100.0,
                y: 600.0,
            },
        );
        assert!(
            top_left.x >= FIT_MARGIN - 1e-3 && bottom_right.x <= canvas.width - FIT_MARGIN + 1e-3
        );
        assert!((top_left.y + bottom_right.y - canvas.height).abs() < 1e-3);
        // A small diagram is never blown up past 100%.
        let small = DRect {
            origin: DPoint::default(),
            size: DSize {
                width: 50.0,
                height: 50.0,
            },
        };
        assert_eq!(fit_viewport(small, canvas).zoom, 1.0);
    }

    #[test]
    fn diagram_edge_scroll_only_near_the_edges() {
        let canvas = DSize {
            width: 400.0,
            height: 300.0,
        };
        assert_eq!(
            edge_scroll(canvas, DPoint { x: 200.0, y: 150.0 }),
            (0.0, 0.0)
        );
        let (dx, dy) = edge_scroll(canvas, DPoint { x: 2.0, y: 299.0 });
        assert!(dx < 0.0 && dy > 0.0);
        let (far, _) = edge_scroll(
            canvas,
            DPoint {
                x: -100.0,
                y: 150.0,
            },
        );
        assert!(far < dx && far >= -2.0 * AUTOSCROLL_STEP);
    }

    /// Two tables side by side, joined by one straight edge between them.
    fn fixture() -> (Diagram, HashMap<u64, DSize>, EdgeLines) {
        let column = |name: &str| DiagramColumn {
            name: name.into(),
            data_type: "integer".into(),
            primary_key: false,
            not_null: false,
            hidden: false,
        };
        let mut diagram = Diagram::new("d", Origin::Free);
        diagram.tables.push(DiagramTable {
            id: 1,
            name: "a".into(),
            schema: None,
            columns: vec![column("id"), column("b_id")],
            pos: DPoint { x: 0.0, y: 0.0 },
        });
        diagram.tables.push(DiagramTable {
            id: 2,
            name: "b".into(),
            schema: None,
            columns: vec![column("id")],
            pos: DPoint { x: 400.0, y: 0.0 },
        });
        let sizes = table_sizes(&diagram);
        let width = sizes[&1].width;
        let edges = vec![(
            3,
            vec![DPoint { x: width, y: 300.0 }, DPoint { x: 400.0, y: 300.0 }],
        )];
        (diagram, sizes, edges)
    }

    #[test]
    fn a_hidden_column_has_no_row_and_the_rows_below_move_up() {
        let (mut diagram, _, _) = fixture();
        diagram.tables[0].columns[0].hidden = true;
        let table = &diagram.tables[0];
        assert_eq!(table.row_of(0), None);
        assert_eq!(table.row_of(1), Some(0));
        assert_eq!(table.column_at_row(0), Some(1));
        assert_eq!(table.column_at_row(1), None);
        assert!(table_size(table).height < table_size(&fixture().0.tables[0]).height);
        let sizes = table_sizes(&diagram);
        let index = GridIndex::build(&diagram, &sizes, &Vec::new());
        // The first row now shows `b_id`.
        let hit = hit_test(
            &diagram,
            &sizes,
            &Vec::new(),
            &index,
            DPoint {
                x: 5.0,
                y: HEADER_HEIGHT + ROW_HEIGHT * 0.5,
            },
            1.0,
            false,
        );
        assert_eq!(
            hit,
            Hit::Row {
                table: 1,
                column: 1
            }
        );
    }

    #[test]
    fn a_database_diagram_only_takes_column_visibility_edits() {
        let (mut diagram, _, _) = fixture();
        diagram.origin = Origin::Database {
            profile_id: "p".into(),
            database: "d".into(),
            schema: None,
        };
        let before = diagram.clone();
        // Not editable: the panel's other edits are refused by the view; the model edit itself
        // is what the view lets through for a database diagram.
        super::super::diagram_panel::apply_edit(
            &mut diagram,
            super::super::diagram_panel::DiagramEdit::ToggleColumnHidden {
                table: 1,
                column: 1,
            },
        );
        assert!(diagram.tables[0].columns[1].hidden);
        assert_ne!(diagram, before);
    }

    #[test]
    fn diagram_hit_test_finds_handle_row_header_edge_and_empty() {
        let (diagram, sizes, edges) = fixture();
        let index = GridIndex::build(&diagram, &sizes, &edges);
        let hit = |x: f32, y: f32, zoom: f32, handles: bool| {
            hit_test(
                &diagram,
                &sizes,
                &edges,
                &index,
                DPoint { x, y },
                zoom,
                handles,
            )
        };
        let width = sizes[&1].width;
        let second_row = HEADER_HEIGHT + ROW_HEIGHT * 1.5;

        assert_eq!(
            hit(width - 2.0, second_row, 1.0, true),
            Hit::Handle {
                table: 1,
                column: 1
            }
        );
        // Without handles (or away from the side) the same row is a plain row hit.
        assert_eq!(
            hit(width - 2.0, second_row, 1.0, false),
            Hit::Row {
                table: 1,
                column: 1
            }
        );
        assert_eq!(
            hit(20.0, HEADER_HEIGHT + 5.0, 1.0, true),
            Hit::Row {
                table: 1,
                column: 0
            }
        );
        assert_eq!(hit(20.0, 10.0, 1.0, true), Hit::Header { table: 1 });
        assert_eq!(hit(410.0, 10.0, 1.0, true), Hit::Header { table: 2 });
        // Within 4 screen px of the edge, which is 40 world units at 10% zoom.
        assert_eq!(hit(300.0, 303.0, 1.0, true), Hit::Edge { relation: 3 });
        assert_eq!(hit(300.0, 310.0, 1.0, true), Hit::Empty);
        assert_eq!(hit(300.0, 330.0, 0.1, true), Hit::Edge { relation: 3 });
        assert_eq!(hit(1000.0, 1000.0, 1.0, true), Hit::Empty);
    }

    #[test]
    fn diagram_hit_test_prefers_the_topmost_box() {
        let (mut diagram, _, _) = fixture();
        diagram.tables[1].pos = DPoint { x: 10.0, y: 10.0 };
        let sizes = table_sizes(&diagram);
        let index = GridIndex::build(&diagram, &sizes, &[]);
        let hit = hit_test(
            &diagram,
            &sizes,
            &[],
            &index,
            DPoint { x: 20.0, y: 15.0 },
            1.0,
            false,
        );
        assert_eq!(hit, Hit::Header { table: 2 });
    }

    #[test]
    fn diagram_marquee_selects_touched_tables() {
        let (diagram, sizes, _) = fixture();
        let rect = rect_from_points(DPoint { x: 410.0, y: 5.0 }, DPoint { x: 300.0, y: -50.0 });
        assert_eq!(items_in_rect(&diagram, &sizes, rect), vec![2]);
    }

    fn note(id: u64, x: f32, y: f32) -> DiagramNote {
        DiagramNote {
            id,
            text: "first\nsecond".into(),
            pos: DPoint { x, y },
            size: DEFAULT_NOTE_SIZE,
        }
    }

    #[test]
    fn diagram_hit_test_finds_notes_above_tables() {
        let (mut diagram, sizes, edges) = fixture();
        // Note 5 overlaps table 1's header; note 6 stands alone.
        diagram.notes = vec![note(5, 10.0, 5.0), note(6, 0.0, 600.0)];
        let index = GridIndex::build(&diagram, &sizes, &edges);
        let hit =
            |x: f32, y: f32| hit_test(&diagram, &sizes, &edges, &index, DPoint { x, y }, 1.0, true);
        assert_eq!(hit(20.0, 10.0), Hit::Note { note: 5 });
        assert_eq!(hit(100.0, 650.0), Hit::Note { note: 6 });
        assert_eq!(hit(5.0, 2.0), Hit::Header { table: 1 });
        // A note is never a relationship's drop target.
        assert_eq!(drop_target(&diagram, Hit::Note { note: 5 }), None);
        // The marquee picks notes up too.
        let rect = rect_from_points(DPoint { x: 50.0, y: 590.0 }, DPoint { x: 60.0, y: 610.0 });
        assert_eq!(items_in_rect(&diagram, &sizes, rect), vec![6]);
    }

    #[test]
    fn diagram_moving_a_note_is_one_history_entry() {
        let (mut diagram, _, _) = fixture();
        diagram.notes = vec![note(5, 10.0, 600.0)];
        let original = diagram.clone();
        let mut history = History::new();
        // A drag: every pointer move re-applies the offset from the press, then one record.
        let selection = BTreeSet::from([5, 2]);
        let origins = item_origins(&diagram, &selection);
        for step in 1..=5 {
            move_items(&mut diagram, &origins, step as f32 * 10.0, 3.0);
        }
        history.record(original.clone());
        assert_eq!(diagram.notes[0].pos, DPoint { x: 60.0, y: 603.0 });
        assert_eq!(diagram.tables[1].pos, DPoint { x: 450.0, y: 3.0 });
        assert_eq!(history.undo(diagram).as_ref(), Some(&original));
        assert!(!history.can_undo());
    }

    #[test]
    fn diagram_deleting_a_note_is_one_history_entry() {
        for origin in [
            Origin::Free,
            Origin::Database {
                profile_id: "p".into(),
                database: "db".into(),
                schema: None,
            },
        ] {
            let (mut diagram, _, _) = fixture();
            diagram.origin = origin;
            diagram.notes = vec![note(5, 0.0, 600.0), note(6, 300.0, 600.0)];
            let original = diagram.clone();
            let mut history = History::new();
            delete_items(&mut diagram, &BTreeSet::from([5]));
            history.record(original.clone());
            assert_eq!(diagram.notes.len(), 1);
            assert_eq!(diagram.notes[0].id, 6);
            assert_eq!(diagram.tables.len(), 2);
            assert_eq!(history.undo(diagram).as_ref(), Some(&original));
            assert!(!history.can_undo());
        }
    }

    #[test]
    fn diagram_drop_target_row_header_and_empty() {
        let (mut diagram, _, _) = fixture();
        diagram.tables[1].columns[0].primary_key = true;
        assert_eq!(
            drop_target(
                &diagram,
                Hit::Row {
                    table: 1,
                    column: 1
                }
            ),
            Some(Endpoint {
                table: 1,
                columns: vec!["b_id".into()]
            })
        );
        assert_eq!(
            drop_target(&diagram, Hit::Header { table: 2 }),
            Some(Endpoint {
                table: 2,
                columns: vec!["id".into()]
            })
        );
        // No primary key to target, nothing under the pointer, or an edge: cancel.
        assert_eq!(drop_target(&diagram, Hit::Header { table: 1 }), None);
        assert_eq!(drop_target(&diagram, Hit::Empty), None);
        assert_eq!(drop_target(&diagram, Hit::Edge { relation: 3 }), None);
    }

    #[test]
    fn diagram_delete_table_removes_its_relations() {
        let (mut diagram, _, _) = fixture();
        diagram.relations.push(rustgrid_diagram::Relation {
            id: 3,
            from: Endpoint {
                table: 1,
                columns: vec!["b_id".into()],
            },
            to: Endpoint {
                table: 2,
                columns: vec!["id".into()],
            },
            ..Default::default()
        });
        delete_items(&mut diagram, &BTreeSet::from([2]));
        assert_eq!(diagram.tables.len(), 1);
        assert!(diagram.relations.is_empty());
    }
}
