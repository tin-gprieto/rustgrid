//! Diagram ("Design") tabs: the ribbon's Design menu actions, the tab lifecycle and the files
//! (save / open / Recent / export). The canvas, its toolbar and its undo history live in
//! [`DiagramView`].
//!
//! Unsaved rule (close / quit prompt): a tab is unsaved when its history is dirty, when it was
//! restored from a session's unsaved text, or when it was never saved and holds something. A
//! fresh "Untitled Design N" nobody touched therefore closes silently.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gpui::point;
use gpui_kit::component::WindowExt;
use gpui_kit::component::dialog::DialogButtonProps;
use rustgrid_diagram::graphml::{self, ReadResult, ReadWarning};
use rustgrid_diagram::{Diagram, Origin, Routes, SvgColors, SvgFont, SvgStyle};

use super::diagram_view::{DiagramView, route_options, table_sizes};
use super::diagram_wizard::{
    DiagramLoadRequest, apply_table_membership, join_table, related_tables, split_table,
};
use super::dialogs::{DIALOG_ENTRANCE, take_dialog_focus};
use super::*;
use rustgrid_core::TableSchema;
use rustgrid_diagram::{LayoutOptions, SchemaEntry};

/// How many table definitions a database diagram loads at once.
const SCHEMA_CONCURRENCY: usize = 4;

/// How many files the Design menu's Recent section lists.
pub(super) const RECENT_DIAGRAMS: usize = 8;
/// The largest PNG side an export writes, in pixels.
pub(super) const PNG_MAX_SIDE: u32 = 16384;
/// The PNG scale factors offered.
const PNG_SCALES: [u32; 3] = [1, 2, 3];

/// One open diagram tab.
pub(super) struct DiagramTab {
    /// Stable for the tab's lifetime (tab order, close by id).
    pub(super) id: u64,
    /// The `.graphml` file the tab is bound to; `None` until it is first saved.
    pub(super) path: Option<PathBuf>,
    pub(super) view: Entity<DiagramView>,
}

impl DiagramTab {
    /// The tab title: the file name (or the diagram's name), the kind, and `*` when unsaved.
    pub(super) fn title(&self, cx: &App) -> String {
        let view = self.view.read(cx);
        let name = self
            .path
            .as_ref()
            .and_then(|path| path.file_stem())
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| view.diagram().name.clone());
        let mut title = format!("{name} - {}", t!("diagram.kind"));
        if self.is_unsaved(cx) {
            title.push_str(" *");
        }
        title
    }

    /// Whether closing the tab loses work (see the module's unsaved rule).
    pub(super) fn is_unsaved(&self, cx: &App) -> bool {
        let view = self.view.read(cx);
        let diagram = view.diagram();
        needs_save(view.is_dirty(), self.path.is_some(), is_blank(diagram))
    }
}

/// Whether `diagram` holds nothing: no tables, relations or notes.
pub(super) fn is_blank(diagram: &Diagram) -> bool {
    diagram.tables.is_empty() && diagram.relations.is_empty() && diagram.notes.is_empty()
}

/// The unsaved rule: a dirty history always counts; a diagram never saved counts once it holds
/// anything.
pub(super) fn needs_save(history_dirty: bool, has_path: bool, is_empty: bool) -> bool {
    history_dirty || (!has_path && !is_empty)
}

/// Move `path` to the top of the Recent list, without duplicates, keeping at most
/// [`RECENT_DIAGRAMS`].
pub(super) fn push_recent(recent: &mut Vec<PathBuf>, path: PathBuf) {
    // `settings.json` cannot store a path that is not valid UTF-8; such a file still opens.
    if path.to_str().is_none() {
        return;
    }
    recent.retain(|listed| *listed != path);
    recent.insert(0, path);
    recent.truncate(RECENT_DIAGRAMS);
}

/// Write `bytes` to `path` atomically: a temporary file in the same folder, then a rename over
/// the target, so a failed write never leaves a half-written file behind.
pub(super) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let temporary = temporary_path(path);
    std::fs::write(&temporary, bytes)
        .and_then(|()| std::fs::rename(&temporary, path))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&temporary);
        })
}

/// A temporary file beside `path`, unique per call (process id plus a process-wide counter).
fn temporary_path(path: &Path) -> PathBuf {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let folder = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let serial = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    folder.join(format!(".{name}.{}.{serial}.tmp", std::process::id()))
}

/// The selected tables and notes, and the relationships between two of the tables (Export →
/// selection).
pub(super) fn subset(diagram: &Diagram, tables: &HashSet<u64>) -> Diagram {
    Diagram {
        name: diagram.name.clone(),
        origin: diagram.origin.clone(),
        tables: diagram
            .tables
            .iter()
            .filter(|table| tables.contains(&table.id))
            .cloned()
            .collect(),
        relations: diagram
            .relations
            .iter()
            .filter(|relation| {
                tables.contains(&relation.from.table) && tables.contains(&relation.to.table)
            })
            .cloned()
            .collect(),
        notes: diagram
            .notes
            .iter()
            .filter(|note| tables.contains(&note.id))
            .cloned()
            .collect(),
    }
}

fn hex(color: u32) -> String {
    format!("#{:06x}", color & 0x00ff_ffff)
}

/// The SVG colours of `palette`, matching how the canvas paints, on `background` (`None`:
/// transparent).
pub(super) fn svg_style(palette: Theme, background: Option<u32>) -> SvgStyle {
    let routing = route_options();
    SvgStyle {
        colors: SvgColors {
            table_fill: hex(palette.dialog_bg),
            header_fill: hex(palette.header_bg),
            header_text: hex(palette.text),
            border: hex(palette.border),
            text: hex(palette.text),
            muted_text: hex(palette.text_muted),
            primary_key: hex(palette.brand),
            edge: hex(palette.text_muted),
            note_fill: hex(palette.note_bg),
        },
        background: background.map(hex),
        font: SvgFont {
            family: "sans-serif".into(),
            size: 12.0,
        },
        header_height: routing.header_height,
        row_height: routing.row_height,
    }
}

/// The diagram as SVG (only the `only` tables when given), with the canvas' box sizes.
pub(super) fn export_svg(
    diagram: &Diagram,
    routes: &Routes,
    only: Option<&HashSet<u64>>,
    style: &SvgStyle,
) -> String {
    rustgrid_diagram::to_svg(diagram, routes, &table_sizes(diagram), style, only)
}

/// The pixel size of a `width` × `height` drawing at `scale`; `Err` carries the size when a side
/// is over [`PNG_MAX_SIDE`].
pub(super) fn png_size(width: f32, height: f32, scale: u32) -> Result<(u32, u32), (u32, u32)> {
    let side = |length: f32| (length * scale as f32).ceil().max(1.0) as u32;
    let size = (side(width), side(height));
    if size.0 > PNG_MAX_SIDE || size.1 > PNG_MAX_SIDE {
        Err(size)
    } else {
        Ok(size)
    }
}

/// Why a PNG could not be rendered.
#[derive(Debug)]
pub(super) enum PngError {
    TooLarge { width: u32, height: u32 },
    Render(String),
}

/// Rasterise `svg` at `scale` into PNG bytes. Runs on the blocking pool.
pub(super) fn render_png(
    svg: &str,
    scale: u32,
    options: &resvg::usvg::Options<'_>,
) -> Result<Vec<u8>, PngError> {
    use resvg::tiny_skia::{Pixmap, Transform};
    let tree = resvg::usvg::Tree::from_str(svg, options)
        .map_err(|error| PngError::Render(error.to_string()))?;
    let size = tree.size();
    let (width, height) = png_size(size.width(), size.height(), scale)
        .map_err(|(width, height)| PngError::TooLarge { width, height })?;
    let mut pixmap =
        Pixmap::new(width, height).ok_or_else(|| PngError::Render("empty image".into()))?;
    resvg::render(
        &tree,
        Transform::from_scale(scale as f32, scale as f32),
        &mut pixmap.as_mut(),
    );
    pixmap
        .encode_png()
        .map_err(|error| PngError::Render(error.to_string()))
}

/// A user-facing message for a file that could not be read.
fn read_error_message(error: &rustgrid_diagram::Error) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    match error {
        rustgrid_diagram::Error::TooLarge { size, max } => t!(
            "diagram.too_large",
            size = format!("{:.1}", *size as f64 / MB),
            max = format!("{:.0}", *max as f64 / MB)
        )
        .to_string(),
        rustgrid_diagram::Error::NoTables => t!("diagram.no_tables").to_string(),
        rustgrid_diagram::Error::Xml { position, message } => t!(
            "diagram.malformed",
            position = position.to_string(),
            message = message.clone()
        )
        .to_string(),
        rustgrid_diagram::Error::Invalid(message) => message.clone(),
    }
}

/// Read a `.graphml` file: size cap first, then the parse. Runs on the blocking pool.
fn read_diagram_file(path: &Path) -> Result<ReadResult, String> {
    let size = std::fs::metadata(path)
        .map_err(|error| error.to_string())?
        .len();
    graphml::check_file_size(size).map_err(|error| read_error_message(&error))?;
    let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    graphml::read(&text).map_err(|error| read_error_message(&error))
}

fn warning_text(warning: &ReadWarning) -> String {
    match warning {
        ReadWarning::MissingEndpoint {
            edge,
            source,
            target,
        } => t!(
            "diagram.warning_missing_endpoint",
            edge = edge.clone(),
            source = source.clone(),
            target = target.clone()
        )
        .to_string(),
        ReadWarning::NoteEdge { edge } => {
            t!("diagram.warning_note_edge", edge = edge.clone()).to_string()
        }
    }
}

/// A toolbar request from a diagram tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DiagramFileAction {
    Save,
    SaveAs,
    Export,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExportFormat {
    Graphml,
    Svg,
    Png,
}

impl ExportFormat {
    fn extension(self) -> &'static str {
        match self {
            Self::Graphml => "graphml",
            Self::Svg => "svg",
            Self::Png => "png",
        }
    }

    fn filter_name(self) -> &'static str {
        match self {
            Self::Graphml => "GraphML",
            Self::Svg => "SVG",
            Self::Png => "PNG",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExportBackground {
    Light,
    Dark,
    Transparent,
}

/// The Export dialog's choices.
pub(super) struct DiagramExportDialog {
    tab_id: u64,
    format: ExportFormat,
    scale: u32,
    background: ExportBackground,
    selection_only: bool,
    /// Whether any table is selected (otherwise "Selection" is not offered).
    has_selection: bool,
}

/// The name prompt of Save on a tab without a file.
pub(super) struct DiagramNameDialog {
    tab_id: u64,
    name: String,
    error: Option<String>,
}

impl AppView {
    /// Design → New Design: an empty, unsaved free diagram named "Untitled Design N".
    pub(super) fn open_new_diagram(&mut self, cx: &mut Context<'_, Self>) {
        self.design_menu_open = false;
        self.untitled_diagrams += 1;
        let name = t!("diagram.untitled", n = self.untitled_diagrams).to_string();
        self.push_diagram_tab(None, Diagram::new(name, Origin::Free), cx);
        self.activate_diagram(self.diagrams.len() - 1, cx);
    }

    /// Add a (not shown) tab for `diagram` and return its view.
    pub(super) fn push_diagram_tab(
        &mut self,
        path: Option<PathBuf>,
        diagram: Diagram,
        cx: &mut Context<'_, Self>,
    ) -> Entity<DiagramView> {
        let id = self.next_diagram_id;
        self.next_diagram_id += 1;
        let app = cx.weak_entity();
        let runtime = self.runtime.clone();
        let theme = self.theme;
        let view = cx.new(|cx| DiagramView::new(app, runtime, theme, diagram, cx));
        self.diagrams.push(DiagramTab {
            id,
            path,
            view: view.clone(),
        });
        view
    }

    /// Show the diagram at `index` in the content pane.
    pub(super) fn activate_diagram(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        if index >= self.diagrams.len() {
            return;
        }
        self.active_diagram = Some(index);
        self.active_query = None;
        self.active_design = None;
        self.active_grid = None;
        self.active_notebook = None;
        cx.notify();
    }

    /// Close diagram `id`, keeping the shown tab in place (or settling on a neighbour when this
    /// one was shown). Unsaved changes are the caller's to confirm.
    pub(super) fn close_diagram(&mut self, id: u64, cx: &mut Context<'_, Self>) {
        let Some(position) = self.diagrams.iter().position(|tab| tab.id == id) else {
            return;
        };
        self.diagrams.remove(position);
        match self.active_diagram {
            Some(active) if active == position => {
                self.active_diagram = if self.diagrams.is_empty() {
                    None
                } else {
                    Some(position.min(self.diagrams.len() - 1))
                };
            }
            Some(active) if active > position => self.active_diagram = Some(active - 1),
            _ => {}
        }
        self.settle_after_tab_closed(cx);
        cx.notify();
    }

    /// Close the diagram at `index` from its tab (✕, middle click, Ctrl+W), asking first when it
    /// is unsaved.
    pub(super) fn request_close_diagram(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let Some(tab) = self.diagrams.get(index) else {
            return;
        };
        let id = tab.id;
        if tab.is_unsaved(cx) {
            self.unsaved_confirm = Some(PendingAction::CloseDiagram { id });
            cx.notify();
            return;
        }
        self.close_diagram(id, cx);
    }

    /// Close every diagram tab (Close Other / Close All Tabs).
    pub(super) fn close_all_diagrams(&mut self, cx: &mut Context<'_, Self>) {
        while let Some(id) = self.diagrams.last().map(|tab| tab.id) {
            self.close_diagram(id, cx);
        }
    }

    fn diagram_position(&self, tab_id: u64) -> Option<usize> {
        self.diagrams.iter().position(|tab| tab.id == tab_id)
    }

    /// A diagram tab's toolbar asked for Save / Save As / Export.
    pub(super) fn diagram_file_action(
        &mut self,
        view: &Entity<DiagramView>,
        action: DiagramFileAction,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(index) = self.diagrams.iter().position(|tab| &tab.view == view) else {
            return;
        };
        match action {
            DiagramFileAction::Save => self.save_diagram(index, false, cx),
            DiagramFileAction::SaveAs => self.save_diagram(index, true, cx),
            DiagramFileAction::Export => self.open_diagram_export(index, cx),
        }
    }

    // -----------------------------------------------------------------------------------------
    // Database diagrams
    // -----------------------------------------------------------------------------------------

    /// The connection-tree index of a database diagram's source, while its profile exists and
    /// the connection is open. `None` disables Add/Remove Tables.
    pub(super) fn diagram_source_connection(&self, origin: &Origin) -> Option<usize> {
        let Origin::Database { profile_id, .. } = origin else {
            return None;
        };
        let index = self
            .connections
            .iter()
            .position(|node| &node.profile.id == profile_id)?;
        self.connection_arc(index).map(|_| index)
    }

    /// The wizard's Create: open the tab right away (with the loading overlay) and load it.
    pub(super) fn create_database_diagram(
        &mut self,
        request: DiagramLoadRequest,
        cx: &mut Context<'_, Self>,
    ) {
        let source = match &request.schema {
            Some(schema) => format!("{}.{schema}", request.database),
            None => request.database.clone(),
        };
        let name = t!("diagram.database_title", source = source).to_string();
        let origin = Origin::Database {
            profile_id: request.profile_id.clone(),
            database: request.database.clone(),
            schema: request.schema.clone(),
        };
        let view = self.push_diagram_tab(None, Diagram::new(name, origin), cx);
        self.activate_diagram(self.diagrams.len() - 1, cx);
        self.load_database_diagram(view, request, false, cx);
    }

    /// Add/Remove Tables confirmed: apply the new membership as one undo step.
    pub(super) fn update_database_diagram(
        &mut self,
        view: Entity<DiagramView>,
        request: DiagramLoadRequest,
        cx: &mut Context<'_, Self>,
    ) {
        self.load_database_diagram(view, request, true, cx);
    }

    /// The error state's Retry: load the tab's last request again.
    pub(super) fn retry_database_diagram(
        &mut self,
        view: &Entity<DiagramView>,
        cx: &mut Context<'_, Self>,
    ) {
        if let Some(request) = view.read(cx).load_request().cloned() {
            self.load_database_diagram(view.clone(), request, false, cx);
        }
    }

    /// Load the requested table definitions (four at a time, on the runtime) and build the
    /// diagram from them: a new tab gets a laid-out diagram (or the error state when nothing
    /// loaded), Add/Remove Tables (`edit`) one history entry. Failed tables go to the banner.
    fn load_database_diagram(
        &mut self,
        view: Entity<DiagramView>,
        request: DiagramLoadRequest,
        edit: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let connection = self
            .connections
            .iter()
            .position(|node| node.profile.id == request.profile_id)
            .and_then(|index| self.connection_arc(index));
        if !edit {
            view.update(cx, |view, _| view.set_load_request(request.clone()));
        }
        let Some(connection) = connection else {
            if !edit {
                view.update(cx, |view, cx| {
                    view.set_load_error(Some(t!("diagram.not_connected").to_string()), cx)
                });
            }
            return;
        };
        let schema_engine = request.schema_engine;
        let keep_of = move |names: &[String]| -> BTreeSet<(Option<String>, String)> {
            names
                .iter()
                .map(|name| split_table(name, schema_engine))
                .collect()
        };
        if edit {
            // Removals alone need no definition: apply them right away.
            let current: BTreeSet<String> = view
                .read(cx)
                .diagram()
                .tables
                .iter()
                .map(|table| {
                    if request.schema_engine {
                        join_table(table.schema.as_deref(), &table.name)
                    } else {
                        table.name.clone()
                    }
                })
                .collect();
            if !request.include_related && request.tables.iter().all(|name| current.contains(name))
            {
                let keep = keep_of(&request.tables);
                view.update(cx, |view, cx| {
                    let next = apply_table_membership(view.diagram(), &keep, Vec::new());
                    view.apply_membership(next, cx);
                });
                return;
            }
        }

        let runtime = self.runtime.clone();
        let weak_view = view.downgrade();
        let names = request.tables.clone();
        view.update(cx, |view, cx| {
            view.set_load_error(None, cx);
            view.set_loading(Some((0, names.len())), cx);
        });
        cx.spawn(async move |_this, cx| {
            let total = names.len();
            let mut results = load_table_schemas(
                &runtime,
                &connection,
                &request.database,
                names,
                (0, total),
                &weak_view,
                cx,
            )
            .await;
            if request.include_related {
                let loaded: Vec<(String, TableSchema)> = results
                    .iter()
                    .filter_map(|(name, result)| {
                        result
                            .as_ref()
                            .ok()
                            .map(|schema| (name.clone(), schema.clone()))
                    })
                    .collect();
                let selected: BTreeSet<String> =
                    results.iter().map(|(name, _)| name.clone()).collect();
                let extra = related_tables(
                    &loaded,
                    request.schema_engine,
                    &request.available,
                    &selected,
                );
                if !extra.is_empty() {
                    let progress = (total, total + extra.len());
                    let more = load_table_schemas(
                        &runtime,
                        &connection,
                        &request.database,
                        extra,
                        progress,
                        &weak_view,
                        cx,
                    )
                    .await;
                    results.extend(more);
                }
            }

            let attempted: Vec<String> = results.iter().map(|(name, _)| name.clone()).collect();
            let mut entries: Vec<SchemaEntry> = Vec::new();
            let mut failures: Vec<(String, String)> = Vec::new();
            for (name, result) in results {
                match result {
                    Ok(definition) => {
                        let (schema, table) = split_table(&name, request.schema_engine);
                        entries.push((schema, table, definition));
                    }
                    Err(error) => failures.push((name, error)),
                }
            }

            if edit {
                let keep = keep_of(&attempted);
                let _ = weak_view.update(cx, |view, cx| {
                    view.set_loading(None, cx);
                    let next = apply_table_membership(view.diagram(), &keep, entries);
                    view.apply_membership(next, cx);
                    view.set_load_failures(&failures, cx);
                });
                return;
            }

            if entries.is_empty() {
                let error = failures
                    .first()
                    .map(|(_, error)| error.clone())
                    .unwrap_or_default();
                let _ = weak_view.update(cx, |view, cx| {
                    view.set_loading(None, cx);
                    view.set_load_error(
                        Some(t!("diagram.load_failed", error = error).to_string()),
                        cx,
                    );
                });
                return;
            }

            let Ok(Some((name, origin))) = weak_view.update(cx, |view, _| {
                let diagram = view.diagram();
                Some((diagram.name.clone(), diagram.origin.clone()))
            }) else {
                return;
            };
            let built = runtime
                .spawn_blocking(move || {
                    let mut diagram = rustgrid_diagram::from_schemas(origin, entries);
                    diagram.name = name;
                    let sizes = table_sizes(&diagram);
                    rustgrid_diagram::layout(&mut diagram, &sizes, &LayoutOptions::default());
                    diagram
                })
                .await;
            let _ = weak_view.update(cx, |view, cx| {
                view.set_loading(None, cx);
                match built {
                    Ok(diagram) => {
                        view.install_loaded(diagram, cx);
                        view.set_load_failures(&failures, cx);
                    }
                    Err(error) => view.set_load_error(
                        Some(t!("diagram.load_failed", error = error.to_string()).to_string()),
                        cx,
                    ),
                }
            });
        })
        .detach();
    }

    // -----------------------------------------------------------------------------------------
    // Recent
    // -----------------------------------------------------------------------------------------

    /// Put `path` at the top of the Design menu's Recent list and remember it.
    fn push_recent_diagram(&mut self, path: &Path) {
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        push_recent(&mut self.recent_diagrams, path);
        self.persist_settings();
    }

    /// Drop Recent entries whose file is gone (when the Design menu opens).
    pub(super) fn prune_recent_diagrams(&mut self) {
        let before = self.recent_diagrams.len();
        self.recent_diagrams.retain(|path| path.is_file());
        if self.recent_diagrams.len() != before {
            self.persist_settings();
        }
    }

    // -----------------------------------------------------------------------------------------
    // Save
    // -----------------------------------------------------------------------------------------

    /// Save: to the bound file without asking; a tab without one asks for a name (saved under
    /// the diagrams folder). Save As always asks where.
    pub(super) fn save_diagram(&mut self, index: usize, save_as: bool, cx: &mut Context<'_, Self>) {
        let Some(tab) = self.diagrams.get(index) else {
            return;
        };
        let tab_id = tab.id;
        match (&tab.path, save_as) {
            (Some(path), false) => {
                let path = path.clone();
                self.write_diagram(tab_id, path, false, cx);
            }
            (None, false) => {
                let name = tab.view.read(cx).diagram().name.clone();
                self.open_diagram_name_prompt(tab_id, name, cx);
            }
            (_, true) => {
                let default_dir = tab
                    .path
                    .as_ref()
                    .and_then(|path| path.parent())
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| self.config.diagram_dir());
                let stem = tab
                    .path
                    .as_ref()
                    .and_then(|path| path.file_stem())
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_else(|| tab.view.read(cx).diagram().name.clone());
                let title = t!("diagram.save_as").to_string();
                cx.spawn(async move |this, cx| {
                    let mut dialog = rfd::AsyncFileDialog::new()
                        .set_title(title)
                        .add_filter("GraphML", &["graphml"])
                        .set_file_name(format!("{stem}.graphml"));
                    if default_dir.is_dir() {
                        dialog = dialog.set_directory(&default_dir);
                    }
                    let Some(handle) = dialog.save_file().await else {
                        return;
                    };
                    let mut path = handle.path().to_path_buf();
                    if path.extension().is_none() {
                        path.set_extension("graphml");
                    }
                    let _ = this.update(cx, |app, cx| app.write_diagram(tab_id, path, false, cx));
                })
                .detach();
            }
        }
    }

    /// Write tab `tab_id` to `path` (atomically, on the blocking pool), then bind the tab to it
    /// and mark it saved. A failure shows an error and leaves the tab unsaved.
    fn write_diagram(
        &mut self,
        tab_id: u64,
        path: PathBuf,
        create_dir: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(position) = self.diagram_position(tab_id) else {
            return;
        };
        let view = self.diagrams[position].view.clone();
        let (snapshot, text) = {
            let view = view.read(cx);
            (view.diagram().clone(), view.graphml())
        };
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let write_path = path.clone();
            let result = runtime
                .spawn_blocking(move || {
                    if create_dir && let Some(parent) = write_path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    write_atomic(&write_path, text.as_bytes())
                })
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result.map_err(|error| error.to_string()));
            let _ = this.update(cx, |app, cx| {
                if let Err(error) = result {
                    app.error_dialog = Some(
                        t!(
                            "diagram.save_failed",
                            path = path.display().to_string(),
                            error = error
                        )
                        .to_string(),
                    );
                    cx.notify();
                    return;
                }
                if let Some(position) = app.diagram_position(tab_id) {
                    app.diagrams[position].path = Some(path.clone());
                    view.update(cx, |view, cx| view.mark_saved(&snapshot, cx));
                }
                app.push_recent_diagram(&path);
                app.toast(
                    ToastKind::Success,
                    t!("diagram.saved", path = path.display().to_string()).to_string(),
                    cx,
                );
                cx.notify();
            });
        })
        .detach();
    }

    fn open_diagram_name_prompt(&mut self, tab_id: u64, name: String, cx: &mut Context<'_, Self>) {
        let weak = cx.weak_entity();
        let change = weak.clone();
        let submit = weak.clone();
        let cancel = weak;
        let theme = self.theme;
        let initial = name.clone();
        let input = cx.new(move |cx| {
            TextInput::new(theme, initial, TextInputOptions::default(), cx)
                .on_change(Rc::new(move |text, _window, cx| {
                    let _ = change.update(cx, |app, cx| {
                        if let Some(dialog) = app.diagram_name_dialog.as_mut() {
                            dialog.name = text.to_string();
                        }
                        cx.notify();
                    });
                }))
                .on_submit(Rc::new(move |_window, cx| {
                    let _ = submit.update(cx, |app, cx| app.submit_diagram_name(cx));
                }))
                .on_cancel(Rc::new(move |_window, cx| {
                    let _ = cancel.update(cx, |app, cx| app.cancel_diagram_name(cx));
                }))
        });
        self.diagram_name_input = Some(input);
        self.diagram_name_dialog = Some(DiagramNameDialog {
            tab_id,
            name,
            error: None,
        });
        cx.notify();
    }

    pub(super) fn cancel_diagram_name(&mut self, cx: &mut Context<'_, Self>) {
        self.diagram_name_dialog = None;
        self.diagram_name_input = None;
        cx.notify();
    }

    /// Save under the diagrams folder with the entered name, never over another file.
    pub(super) fn submit_diagram_name(&mut self, cx: &mut Context<'_, Self>) {
        let Some(dialog) = self.diagram_name_dialog.as_mut() else {
            return;
        };
        let name = dialog.name.trim().to_string();
        if name.is_empty() {
            dialog.error = Some(t!("diagram.name_required").to_string());
            cx.notify();
            return;
        }
        let path = self.config.diagram_file_path(&name);
        if path.exists() {
            if let Some(dialog) = self.diagram_name_dialog.as_mut() {
                dialog.error = Some(t!("diagram.name_exists", name = name).to_string());
            }
            cx.notify();
            return;
        }
        let tab_id = dialog.tab_id;
        self.cancel_diagram_name(cx);
        self.write_diagram(tab_id, path, true, cx);
    }

    /// The Save name prompt (a `Root` dialog, opened by `sync_dialog`).
    pub(super) fn open_diagram_name_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let app = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let theme = app.read(cx).theme;
            let ok_app = app.downgrade();
            let cancel_app = app.downgrade();
            let close_app = app.downgrade();
            let footer_ok = app.downgrade();
            let footer_cancel = app.downgrade();
            let content_app = app.clone();
            dialog
                .entrance(DIALOG_ENTRANCE)
                .title(t!("diagram.save").to_string())
                .w(px(420.0))
                .centered()
                .content(move |content, window, cx| {
                    let (input, error) = content_app.update(cx, |app, _cx| {
                        (
                            app.diagram_name_input.clone(),
                            app.diagram_name_dialog
                                .as_ref()
                                .and_then(|dialog| dialog.error.clone()),
                        )
                    });
                    if content_app
                        .update(cx, |app, _cx| take_dialog_focus(&mut app.dialog_focus_done))
                        && let Some(input) = input.clone()
                    {
                        input.update(cx, |input, cx| input.focus_state(window, cx));
                    }
                    let mut body = div().flex().flex_col().gap_2().child(
                        div()
                            .text_size(px(12.0))
                            .child(t!("diagram.enter_name").to_string()),
                    );
                    if let Some(input) = input {
                        body = body.child(div().w_full().h(px(26.0)).child(input));
                    }
                    if let Some(error) = error {
                        body = body.child(
                            div()
                                .text_size(px(12.0))
                                .text_color(rgb(theme.danger))
                                .child(error),
                        );
                    }
                    content.child(body)
                })
                .footer(dialog_footer(
                    "diagram-name",
                    theme,
                    move |cx| {
                        let _ = footer_cancel.update(cx, |app, cx| app.cancel_diagram_name(cx));
                    },
                    move |cx| {
                        let _ = footer_ok.update(cx, |app, cx| app.submit_diagram_name(cx));
                    },
                ))
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t!("form.ok").to_string())
                        .cancel_text(t!("form.cancel").to_string())
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            let _ = ok_app.update(cx, |app, cx| app.submit_diagram_name(cx));
                            false
                        })
                        .on_cancel(move |_, _, cx| {
                            let _ = cancel_app.update(cx, |app, cx| app.cancel_diagram_name(cx));
                            true
                        }),
                )
                .on_close(move |_, _, cx| {
                    let _ = close_app.update(cx, |app, cx| app.cancel_diagram_name(cx));
                })
        });
    }

    // -----------------------------------------------------------------------------------------
    // Open
    // -----------------------------------------------------------------------------------------

    /// Design → Open Design…: pick a `.graphml`, starting in the diagrams folder.
    pub(super) fn open_diagram_dialog(&mut self, cx: &mut Context<'_, Self>) {
        self.design_menu_open = false;
        let title = t!("diagram.open").to_string();
        let default_dir = self.config.diagram_dir();
        cx.spawn(async move |this, cx| {
            let mut dialog = super::file_dialog::open_dialog(title, "GraphML", &["graphml"]);
            if default_dir.is_dir() {
                dialog = dialog.set_directory(&default_dir);
            }
            let Some(handle) = dialog.pick_file().await else {
                return;
            };
            let path = handle.path().to_path_buf();
            let _ = this.update(cx, |app, cx| app.open_diagram_path(path, cx));
        })
        .detach();
    }

    /// Open the `.graphml` at `path` (Open Design…, Recent, a drop, the command line), or bring
    /// forward the tab that already has it. The file is read on the blocking pool.
    pub(super) fn open_diagram_path(&mut self, path: PathBuf, cx: &mut Context<'_, Self>) {
        self.design_menu_open = false;
        let canonical = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if let Some(index) = self.diagrams.iter().position(|tab| {
            tab.path.as_ref().is_some_and(|open| {
                std::fs::canonicalize(open).unwrap_or_else(|_| open.clone()) == canonical
            })
        }) {
            self.activate_diagram(index, cx);
            return;
        }
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let read_path = canonical.clone();
            let loaded = runtime
                .spawn_blocking(move || read_diagram_file(&read_path))
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result);
            let _ = this.update(cx, |app, cx| match loaded {
                Ok(result) => app.install_opened_diagram(canonical, result, cx),
                Err(error) => {
                    if !canonical.is_file() {
                        // A Recent entry whose file is gone drops out of the list.
                        app.prune_recent_diagrams();
                    }
                    app.error_dialog = Some(
                        t!(
                            "diagram.open_failed",
                            path = canonical.display().to_string(),
                            error = error
                        )
                        .to_string(),
                    );
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Add a diagram read from `path` as the shown tab: laid out when the file had no positions,
    /// with the reader's warnings in its banner. A database diagram whose connection no longer
    /// exists still opens; it keeps its origin.
    fn install_opened_diagram(
        &mut self,
        path: PathBuf,
        result: ReadResult,
        cx: &mut Context<'_, Self>,
    ) {
        let view = self.push_diagram_tab(Some(path.clone()), result.diagram, cx);
        let banner: Vec<String> = result.warnings.iter().map(warning_text).collect();
        view.update(cx, |view, cx| {
            if result.needs_layout {
                view.initial_layout(cx);
            }
            view.set_banner(banner, cx);
        });
        self.push_recent_diagram(&path);
        self.activate_diagram(self.diagrams.len() - 1, cx);
    }

    // -----------------------------------------------------------------------------------------
    // Export
    // -----------------------------------------------------------------------------------------

    fn open_diagram_export(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let Some(tab) = self.diagrams.get(index) else {
            return;
        };
        let has_selection = !tab.view.read(cx).selected_items().is_empty();
        self.diagram_export_dialog = Some(DiagramExportDialog {
            tab_id: tab.id,
            format: ExportFormat::Graphml,
            scale: 1,
            background: if self.theme.is_dark() {
                ExportBackground::Dark
            } else {
                ExportBackground::Light
            },
            selection_only: false,
            has_selection,
        });
        cx.notify();
    }

    pub(super) fn cancel_diagram_export(&mut self, cx: &mut Context<'_, Self>) {
        self.diagram_export_dialog = None;
        cx.notify();
    }

    fn edit_diagram_export(
        &mut self,
        edit: impl FnOnce(&mut DiagramExportDialog),
        cx: &mut Context<'_, Self>,
    ) {
        if let Some(dialog) = self.diagram_export_dialog.as_mut() {
            edit(dialog);
            cx.notify();
        }
    }

    /// Export with the dialog's choices: build the file (a PNG is rasterised on the blocking pool
    /// first, so a too-large image is refused before asking where), then ask where and write it.
    /// The tab stays bound to its own file.
    pub(super) fn confirm_diagram_export(&mut self, cx: &mut Context<'_, Self>) {
        let Some(choice) = self.diagram_export_dialog.take() else {
            return;
        };
        cx.notify();
        let Some(tab) = self
            .diagram_position(choice.tab_id)
            .and_then(|position| self.diagrams.get(position))
        else {
            return;
        };
        let view = tab.view.read(cx);
        let only = (choice.selection_only && choice.has_selection).then(|| view.selected_items());
        let routes = view.routes();
        let diagram = match &only {
            Some(tables) => subset(view.diagram(), tables),
            None => view.diagram().clone(),
        };
        let stem = tab
            .path
            .as_ref()
            .and_then(|path| path.file_stem())
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| diagram.name.clone());
        let default_dir = tab
            .path
            .as_ref()
            .and_then(|path| path.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.config.diagram_dir());
        let (palette, background) = match choice.background {
            ExportBackground::Light => (Theme::light(), Some(Theme::light().editor_bg)),
            ExportBackground::Dark => (Theme::dark(), Some(Theme::dark().editor_bg)),
            ExportBackground::Transparent => (self.theme, None),
        };
        let format = choice.format;
        let text = match format {
            ExportFormat::Graphml => graphml::write(&diagram, Some(&routes)),
            ExportFormat::Svg | ExportFormat::Png => {
                export_svg(&diagram, &routes, None, &svg_style(palette, background))
            }
        };
        let scale = choice.scale;
        let title = t!("diagram.export").to_string();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let bytes = match format {
                ExportFormat::Png => {
                    let rendered = runtime
                        .spawn_blocking(move || {
                            let mut options = resvg::usvg::Options::default();
                            options.fontdb_mut().load_system_fonts();
                            render_png(&text, scale, &options)
                        })
                        .await;
                    let error = match rendered {
                        Ok(Ok(bytes)) => Ok(bytes),
                        Ok(Err(PngError::TooLarge { width, height })) => Err(t!(
                            "diagram.png_too_large",
                            width = width,
                            height = height,
                            max = PNG_MAX_SIDE
                        )
                        .to_string()),
                        Ok(Err(PngError::Render(error))) => Err(error),
                        Err(error) => Err(error.to_string()),
                    };
                    match error {
                        Ok(bytes) => bytes,
                        Err(message) => {
                            let _ = this.update(cx, |app, cx| {
                                app.error_dialog = Some(message);
                                cx.notify();
                            });
                            return;
                        }
                    }
                }
                ExportFormat::Graphml | ExportFormat::Svg => text.into_bytes(),
            };
            let mut dialog = rfd::AsyncFileDialog::new()
                .set_title(title)
                .add_filter(format.filter_name(), &[format.extension()])
                .set_file_name(format!("{stem}.{}", format.extension()));
            if default_dir.is_dir() {
                dialog = dialog.set_directory(&default_dir);
            }
            let Some(handle) = dialog.save_file().await else {
                return;
            };
            let mut path = handle.path().to_path_buf();
            if path.extension().is_none() {
                path.set_extension(format.extension());
            }
            let write_path = path.clone();
            let result = runtime
                .spawn_blocking(move || write_atomic(&write_path, &bytes))
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result.map_err(|error| error.to_string()));
            let _ = this.update(cx, |app, cx| match result {
                Ok(()) => app.toast(
                    ToastKind::Success,
                    t!("diagram.exported", path = path.display().to_string()).to_string(),
                    cx,
                ),
                Err(error) => {
                    app.error_dialog = Some(
                        t!(
                            "diagram.export_failed",
                            path = path.display().to_string(),
                            error = error
                        )
                        .to_string(),
                    );
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The Export options (a `Root` dialog, opened by `sync_dialog`).
    pub(super) fn open_diagram_export_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let app = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let theme = app.read(cx).theme;
            let ok_app = app.downgrade();
            let cancel_app = app.downgrade();
            let close_app = app.downgrade();
            let footer_ok = app.downgrade();
            let footer_cancel = app.downgrade();
            let content_app = app.clone();
            dialog
                .entrance(DIALOG_ENTRANCE)
                .title(t!("diagram.export").to_string())
                .w(px(380.0))
                .centered()
                .content(move |content, _window, cx| {
                    let Some(choice) =
                        content_app
                            .read(cx)
                            .diagram_export_dialog
                            .as_ref()
                            .map(|choice| {
                                (
                                    choice.format,
                                    choice.scale,
                                    choice.background,
                                    choice.selection_only,
                                    choice.has_selection,
                                )
                            })
                    else {
                        return content;
                    };
                    let (format, scale, background, selection_only, has_selection) = choice;
                    let option =
                        |id: SharedString,
                         label: String,
                         selected: bool,
                         enabled: bool,
                         edit: Box<dyn Fn(&mut DiagramExportDialog)>| {
                            let app = content_app.clone();
                            let mut row = div()
                                .id(id)
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .h(px(22.0))
                                .text_size(px(12.0))
                                .child(ui::radio_box(selected, theme))
                                .child(label);
                            if enabled {
                                row = row.cursor_pointer().on_click(move |_event, _window, cx| {
                                    app.update(cx, |app, cx| app.edit_diagram_export(&edit, cx));
                                });
                            } else {
                                row = row.text_color(rgb(theme.text_muted));
                            }
                            row
                        };
                    let group = |label: String| {
                        div()
                            .mt_1()
                            .text_size(px(12.0))
                            .text_color(rgb(theme.text_muted))
                            .child(label)
                    };
                    let mut body = div().flex().flex_col().gap_0p5();
                    body = body.child(group(t!("diagram.export_format").to_string()));
                    for (format_option, label) in [
                        (ExportFormat::Graphml, "GraphML"),
                        (ExportFormat::Svg, "SVG"),
                        (ExportFormat::Png, "PNG"),
                    ] {
                        body = body.child(option(
                            format!("diagram-export-format-{label}").into(),
                            label.to_string(),
                            format == format_option,
                            true,
                            Box::new(move |dialog| dialog.format = format_option),
                        ));
                    }
                    if format == ExportFormat::Png {
                        body = body.child(group(t!("diagram.export_scale").to_string()));
                        for scale_option in PNG_SCALES {
                            body = body.child(option(
                                format!("diagram-export-scale-{scale_option}").into(),
                                format!("{scale_option}×"),
                                scale == scale_option,
                                true,
                                Box::new(move |dialog| dialog.scale = scale_option),
                            ));
                        }
                    }
                    if format != ExportFormat::Graphml {
                        body = body.child(group(t!("diagram.export_background").to_string()));
                        for (background_option, key) in [
                            (ExportBackground::Light, "diagram.background_light"),
                            (ExportBackground::Dark, "diagram.background_dark"),
                            (
                                ExportBackground::Transparent,
                                "diagram.background_transparent",
                            ),
                        ] {
                            body = body.child(option(
                                format!("diagram-export-background-{key}").into(),
                                t!(key).to_string(),
                                background == background_option,
                                true,
                                Box::new(move |dialog| dialog.background = background_option),
                            ));
                        }
                    }
                    body = body.child(group(t!("diagram.export_scope").to_string()));
                    body = body.child(option(
                        "diagram-export-scope-all".into(),
                        t!("diagram.scope_all").to_string(),
                        !selection_only || !has_selection,
                        true,
                        Box::new(|dialog| dialog.selection_only = false),
                    ));
                    body = body.child(option(
                        "diagram-export-scope-selection".into(),
                        t!("diagram.scope_selection").to_string(),
                        selection_only && has_selection,
                        has_selection,
                        Box::new(|dialog| dialog.selection_only = true),
                    ));
                    content.child(body)
                })
                .footer(dialog_footer(
                    "diagram-export",
                    theme,
                    move |cx| {
                        let _ = footer_cancel.update(cx, |app, cx| app.cancel_diagram_export(cx));
                    },
                    move |cx| {
                        let _ = footer_ok.update(cx, |app, cx| app.confirm_diagram_export(cx));
                    },
                ))
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t!("form.ok").to_string())
                        .cancel_text(t!("form.cancel").to_string())
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            let _ = ok_app.update(cx, |app, cx| app.confirm_diagram_export(cx));
                            true
                        })
                        .on_cancel(move |_, _, cx| {
                            let _ = cancel_app.update(cx, |app, cx| app.cancel_diagram_export(cx));
                            true
                        }),
                )
                .on_close(move |_, _, cx| {
                    let _ = close_app.update(cx, |app, cx| app.cancel_diagram_export(cx));
                })
        });
    }

    // -----------------------------------------------------------------------------------------
    // Design menu
    // -----------------------------------------------------------------------------------------

    /// The ribbon's Design menu: New Design, Relationships from a Database…, Open
    /// Design…, then the Recent files.
    pub(super) fn render_design_menu(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        let anchor = self.design_menu_anchor.borrow().bottom_left();
        let mut items = div()
            .flex()
            .flex_col()
            .w(px(260.0))
            .p_0p5()
            .child(self.context_item(
                "design-new",
                t!("diagram.new").to_string(),
                cx.listener(|this, _event, _window, cx| this.open_new_diagram(cx)),
            ))
            .child(self.context_item(
                "design-from-database",
                t!("diagram.from_database").to_string(),
                cx.listener(|this, _event, _window, cx| this.open_diagram_wizard(cx)),
            ))
            .child(self.context_item(
                "design-open",
                t!("diagram.open").to_string(),
                cx.listener(|this, _event, _window, cx| this.open_diagram_dialog(cx)),
            ));
        if !self.recent_diagrams.is_empty() {
            items = items
                .child(div().h(px(1.0)).my_1().bg(rgb(theme.border)))
                .child(
                    div()
                        .px_3()
                        .h(px(22.0))
                        .flex()
                        .items_center()
                        .text_size(px(11.0))
                        .text_color(rgb(theme.text_muted))
                        .child(t!("diagram.recent").to_string()),
                );
            for (index, path) in self.recent_diagrams.iter().enumerate() {
                let label = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                let open = path.clone();
                items = items.child(self.context_item(
                    SharedString::from(format!("design-recent-{index}")),
                    label,
                    cx.listener(move |this, _event, _window, cx| {
                        this.open_diagram_path(open.clone(), cx)
                    }),
                ));
            }
        }
        anchored()
            .position(anchor + point(px(0.0), px(2.0)))
            .anchor(Anchor::TopLeft)
            .child(
                ui::popup_panel(theme)
                    .relative()
                    .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                        // A press on the Design button itself is left to its click, which
                        // toggles the menu closed; closing here would let that click reopen it.
                        if this.design_menu_anchor.borrow().contains(&event.position) {
                            return;
                        }
                        this.design_menu_open = false;
                        cx.notify();
                    }))
                    .child(items),
            )
    }
}

/// Load the definitions of `names`, [`SCHEMA_CONCURRENCY`] at a time on the runtime, showing
/// `done/total` on the tab as each one lands. `progress` is where the count starts.
async fn load_table_schemas(
    runtime: &Arc<Runtime>,
    connection: &Arc<dyn Connection>,
    database: &str,
    names: Vec<String>,
    progress: (usize, usize),
    view: &WeakEntity<DiagramView>,
    cx: &mut gpui::AsyncApp,
) -> Vec<(String, Result<TableSchema, String>)> {
    let (mut done, total) = progress;
    let mut results = Vec::with_capacity(names.len());
    for chunk in names.chunks(SCHEMA_CONCURRENCY) {
        let handles: Vec<_> = chunk
            .iter()
            .map(|name| {
                let connection = connection.clone();
                let database = database.to_string();
                let table = name.clone();
                let handle =
                    runtime.spawn(async move { connection.table_schema(&database, &table).await });
                (name.clone(), handle)
            })
            .collect();
        for (name, handle) in handles {
            let result = match handle.await {
                Ok(Ok(schema)) => Ok(schema),
                Ok(Err(error)) => Err(error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            results.push((name, result));
            done += 1;
            let _ = view.update(cx, |view, cx| view.set_loading(Some((done, total)), cx));
        }
    }
    results
}

/// A dialog footer with Cancel and OK.
fn dialog_footer(
    id: &'static str,
    theme: Theme,
    on_cancel: impl Fn(&mut App) + 'static,
    on_ok: impl Fn(&mut App) + 'static,
) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .justify_end()
        .gap_2()
        .w_full()
        .child(ui::button(
            SharedString::from(format!("{id}-cancel")),
            t!("form.cancel").to_string(),
            ButtonKind::Normal,
            theme,
            move |_event, _window, cx| on_cancel(cx),
        ))
        .child(ui::button(
            SharedString::from(format!("{id}-ok")),
            t!("form.ok").to_string(),
            ButtonKind::Default,
            theme,
            move |_event, _window, cx| on_ok(cx),
        ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustgrid_diagram::{Cardinality, DiagramColumn, DiagramTable, Endpoint, Point, Relation};

    /// Two tables joined by one relationship, plus a third unrelated one.
    fn sample() -> Diagram {
        let column = |name: &str, primary_key: bool| DiagramColumn {
            name: name.into(),
            data_type: "integer".into(),
            primary_key,
            not_null: primary_key,
        };
        let mut diagram = Diagram::new("shop", Origin::Free);
        for (id, name, x) in [
            (1, "orders", 0.0),
            (2, "customers", 400.0),
            (3, "log", 800.0),
        ] {
            diagram.tables.push(DiagramTable {
                id,
                name: name.into(),
                schema: None,
                columns: vec![column("id", true), column("customer_id", false)],
                pos: Point { x, y: 0.0 },
            });
        }
        diagram.relations.push(Relation {
            id: 4,
            from: Endpoint {
                table: 1,
                columns: vec!["customer_id".into()],
            },
            to: Endpoint {
                table: 2,
                columns: vec!["id".into()],
            },
            cardinality: Cardinality::OneToMany,
            name: "fk_customer".into(),
        });
        diagram
    }

    /// The width and height a PNG's IHDR chunk declares.
    fn png_dimensions(png: &[u8]) -> (u32, u32) {
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let word = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
        (word(16), word(20))
    }

    #[test]
    fn diagram_png_dimensions_scale_with_the_factor() {
        let mut diagram = sample();
        diagram.tables.truncate(2);
        let svg = export_svg(
            &diagram,
            &Routes::new(),
            None,
            &svg_style(Theme::light(), None),
        );
        let options = resvg::usvg::Options::default();
        let one = png_dimensions(&render_png(&svg, 1, &options).expect("1x"));
        let two = png_dimensions(&render_png(&svg, 2, &options).expect("2x"));
        let three = png_dimensions(&render_png(&svg, 3, &options).expect("3x"));
        assert!(one.0 > 0 && one.1 > 0);
        assert!(two.0.abs_diff(2 * one.0) <= 1 && two.1.abs_diff(2 * one.1) <= 1);
        assert!(three.0.abs_diff(3 * one.0) <= 2 && three.1.abs_diff(3 * one.1) <= 2);
    }

    #[test]
    fn diagram_png_size_is_capped_per_side() {
        assert_eq!(png_size(100.0, 50.5, 2), Ok((200, 101)));
        assert_eq!(png_size(8192.0, 10.0, 2), Ok((16384, 20)));
        assert_eq!(png_size(8192.5, 10.0, 2), Err((16385, 20)));
        assert_eq!(png_size(10.0, 6000.0, 3), Err((30, 18000)));
    }

    #[test]
    fn diagram_recent_list_dedups_and_keeps_eight() {
        let mut recent = Vec::new();
        for index in 0..10 {
            push_recent(&mut recent, PathBuf::from(format!("/d/{index}.graphml")));
        }
        assert_eq!(recent.len(), RECENT_DIAGRAMS);
        assert_eq!(recent[0], PathBuf::from("/d/9.graphml"));
        assert_eq!(recent[7], PathBuf::from("/d/2.graphml"));

        // Reopening a listed file moves it to the top instead of listing it twice.
        push_recent(&mut recent, PathBuf::from("/d/5.graphml"));
        assert_eq!(recent.len(), RECENT_DIAGRAMS);
        assert_eq!(recent[0], PathBuf::from("/d/5.graphml"));
        assert_eq!(
            recent
                .iter()
                .filter(|path| path.as_path() == Path::new("/d/5.graphml"))
                .count(),
            1
        );
    }

    #[test]
    fn diagram_atomic_write_replaces_the_file_and_leaves_no_temp() {
        let dir = std::env::temp_dir().join(format!(
            "rustgrid-diagram-write-{}",
            crate::form::now_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("shop.graphml");
        write_atomic(&file, b"first").unwrap();
        write_atomic(&file, b"second").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"second");
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("shop.graphml")]);
        // A folder that does not exist fails instead of writing elsewhere.
        assert!(write_atomic(&dir.join("missing").join("x.graphml"), b"x").is_err());
        // A target that cannot be replaced (an existing folder) fails and leaves no temp file.
        let blocked = dir.join("blocked.graphml");
        std::fs::create_dir_all(blocked.join("inside")).unwrap();
        assert!(write_atomic(&blocked, b"x").is_err());
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn diagram_atomic_write_temp_names_are_unique_per_call() {
        let path = Path::new("/d/shop.graphml");
        assert_ne!(temporary_path(path), temporary_path(path));
    }

    #[cfg(unix)]
    #[test]
    fn diagram_recent_list_skips_non_utf8_paths() {
        use std::os::unix::ffi::OsStrExt;
        let mut recent = vec![PathBuf::from("/d/a.graphml")];
        let bad = PathBuf::from(std::ffi::OsStr::from_bytes(b"/d/\xff.graphml"));
        push_recent(&mut recent, bad);
        assert_eq!(recent, vec![PathBuf::from("/d/a.graphml")]);
    }

    #[test]
    fn diagram_selection_subset_keeps_relations_between_selected_tables() {
        let mut diagram = sample();
        diagram.notes.push(rustgrid_diagram::DiagramNote {
            id: 40,
            text: "a\nb".into(),
            ..Default::default()
        });
        let both = subset(&diagram, &HashSet::from([1, 2]));
        assert_eq!(both.tables.len(), 2);
        assert_eq!(both.relations.len(), 1);
        let one = subset(&diagram, &HashSet::from([1, 3]));
        assert_eq!(one.tables.len(), 2);
        assert!(one.relations.is_empty());
        assert!(one.notes.is_empty());
        assert_eq!(one.name, diagram.name);
        // A note goes with the selection only when it is selected.
        let with_note = subset(&diagram, &HashSet::from([40]));
        assert_eq!(with_note.notes, diagram.notes);
        assert!(with_note.tables.is_empty());
    }

    #[test]
    fn diagram_unsaved_rule() {
        // An untitled diagram nobody touched closes silently.
        assert!(!needs_save(false, false, true));
        // Never saved but holding tables (restored, imported or edited) must ask.
        assert!(needs_save(false, false, false));
        // A file-backed diagram is unsaved exactly when its history says so.
        assert!(!needs_save(false, true, false));
        assert!(needs_save(true, true, false));
        assert!(needs_save(true, false, true));
        // A never-saved diagram holding only a note is not blank, so it must ask.
        let mut notes_only = Diagram::new("d", rustgrid_diagram::Origin::Free);
        assert!(is_blank(&notes_only));
        notes_only.notes.push(rustgrid_diagram::DiagramNote {
            id: 1,
            text: "n".into(),
            ..Default::default()
        });
        assert!(!is_blank(&notes_only));
        assert!(needs_save(false, false, is_blank(&notes_only)));
    }
}
