//! Entity-relationship diagrams: an engine-agnostic diagram model, its import from table
//! schemas, a snapshot undo/redo history and GraphML files.
//!
//! No GPUI, driver or OS dependencies live here.

mod error;
mod from_schema;
pub mod graphml;
mod history;
mod layout;
mod model;
mod route;
mod svg;

pub use error::{Error, Result};
pub use from_schema::{SchemaEntry, add_schemas, from_schemas};
pub use history::{HISTORY_CAP, History};
pub use layout::{LayoutOptions, layout, place_right_of};
pub use model::{
    Cardinality, DEFAULT_NOTE_SIZE, Diagram, DiagramColumn, DiagramNote, DiagramTable, Endpoint,
    Origin, Point, Rect, Relation, Size, clean_note_text,
};
pub use route::{RouteOptions, Routes, route_all, straight};
pub use svg::{SvgColors, SvgFont, SvgStyle, to_svg};
