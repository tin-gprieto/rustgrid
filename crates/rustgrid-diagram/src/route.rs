use std::collections::HashMap;

use crate::model::Point;

/// Each relationship's routed polyline, keyed by relation id, from its `from` port to its `to`
/// port.
pub type Routes = HashMap<u64, Vec<Point>>;
