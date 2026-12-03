//! Entity-relationship diagrams: an engine-agnostic diagram model, its import from table
//! schemas, a snapshot undo/redo history and GraphML files.
//!
//! No GPUI, driver or OS dependencies live here.

mod error;
mod from_schema;
pub mod graphml;
mod history;
mod model;
mod route;

pub use error::{Error, Result};
pub use from_schema::{SchemaEntry, add_schemas, from_schemas};
pub use history::{HISTORY_CAP, History};
pub use model::{
    Cardinality, Diagram, DiagramColumn, DiagramTable, Endpoint, Origin, Point, Rect, Relation,
    Size,
};
pub use route::Routes;
