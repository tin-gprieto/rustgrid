//! Deterministic layered auto-layout (R13).
//!
//! Layers run left to right: a referenced table sits in an earlier layer than the tables whose
//! foreign keys point at it. Each connected component is laid out on its own (cycles broken by a
//! DFS, ranks by longest path, order by barycenter sweeps), then the components are packed in a
//! grid. Every order that reaches the output is sorted by table name and id, so the result does
//! not depend on the order of `Diagram::tables` / `Diagram::relations`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::model::{Diagram, Point, Rect, Size};

/// Spacing for [`layout`]. Sizes are world units, like the table sizes the app measures.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutOptions {
    /// Horizontal gap between two layers; the edges are routed through it.
    pub layer_gap: f32,
    /// Vertical gap between two boxes of a layer.
    pub node_gap: f32,
    /// Gap between two packed components (or two cells of the no-relation grid).
    pub component_gap: f32,
    /// Barycenter ordering sweeps, alternating downwards and upwards.
    pub sweeps: usize,
}

impl Default for LayoutOptions {
    fn default() -> Self {
        Self {
            layer_gap: 120.0,
            node_gap: 40.0,
            component_gap: 80.0,
            sweeps: 8,
        }
    }
}

/// Lays out every table of the diagram, with its top-left corner at the origin. `sizes` holds
/// each table's measured box size; a missing size counts as empty.
pub fn layout(diagram: &mut Diagram, sizes: &HashMap<u64, Size>, options: &LayoutOptions) {
    let positions = compute(diagram, sizes, options);
    for table in &mut diagram.tables {
        if let Some(pos) = positions.get(&table.id) {
            table.pos = *pos;
        }
    }
}

/// Lays out only the tables `new_ids` (by their relationships among themselves) and places the
/// result right of `existing` (the bounds of the tables already shown), top-aligned with it.
/// Every other table keeps its position. Used by Add Tables.
pub fn place_right_of(
    diagram: &mut Diagram,
    existing: Option<Rect>,
    new_ids: &[u64],
    sizes: &HashMap<u64, Size>,
    options: &LayoutOptions,
) {
    let new: BTreeSet<u64> = new_ids.iter().copied().collect();
    let mut subset = Diagram::new(diagram.name.clone(), diagram.origin.clone());
    subset.tables = diagram
        .tables
        .iter()
        .filter(|table| new.contains(&table.id))
        .cloned()
        .collect();
    subset.relations = diagram
        .relations
        .iter()
        .filter(|relation| new.contains(&relation.from.table) && new.contains(&relation.to.table))
        .cloned()
        .collect();
    let offset = existing.map_or(Point::default(), |bounds| Point {
        x: bounds.origin.x + bounds.size.width + options.component_gap,
        y: bounds.origin.y,
    });
    let positions = compute(&subset, sizes, options);
    for table in &mut diagram.tables {
        if let Some(pos) = positions.get(&table.id) {
            table.pos = Point {
                x: pos.x + offset.x,
                y: pos.y + offset.y,
            };
        }
    }
}

fn size_of(sizes: &HashMap<u64, Size>, id: u64) -> Size {
    sizes.get(&id).copied().unwrap_or_default()
}

/// Every table's new position, keyed by id.
fn compute(
    diagram: &Diagram,
    sizes: &HashMap<u64, Size>,
    options: &LayoutOptions,
) -> BTreeMap<u64, Point> {
    // Nodes in (name, id) order: the stable tie-break for everything below.
    let mut ids: Vec<(&str, u64)> = diagram
        .tables
        .iter()
        .map(|table| (table.name.as_str(), table.id))
        .collect();
    ids.sort();
    ids.dedup_by_key(|(_, id)| *id);
    let ids: Vec<u64> = ids.into_iter().map(|(_, id)| id).collect();
    let index: BTreeMap<u64, usize> = ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();

    // Edges run from the referenced table to the referencing one; self references are ignored.
    let mut edges = BTreeSet::new();
    for relation in &diagram.relations {
        if let (Some(&from), Some(&to)) = (
            index.get(&relation.from.table),
            index.get(&relation.to.table),
        ) && from != to
        {
            edges.insert((to, from));
        }
    }

    let components = components(ids.len(), &edges);
    let laid_out: Vec<(Vec<(usize, Point)>, Size)> = components
        .iter()
        .map(|nodes| layered(nodes, &edges, &ids, sizes, options))
        .collect();

    // Pack the components in a grid whose columns and rows fit their widest/tallest cell.
    let columns = (laid_out.len() as f32).sqrt().ceil().max(1.0) as usize;
    let mut column_widths = vec![0.0f32; columns];
    let mut row_heights = vec![0.0f32; laid_out.len().div_ceil(columns)];
    for (i, (_, size)) in laid_out.iter().enumerate() {
        column_widths[i % columns] = column_widths[i % columns].max(size.width);
        row_heights[i / columns] = row_heights[i / columns].max(size.height);
    }
    let offsets = |sizes: &[f32]| {
        let mut at = 0.0;
        sizes
            .iter()
            .map(|size| {
                let start = at;
                at += size + options.component_gap;
                start
            })
            .collect::<Vec<f32>>()
    };
    let (xs, ys) = (offsets(&column_widths), offsets(&row_heights));

    let mut positions = BTreeMap::new();
    for (i, (nodes, _)) in laid_out.into_iter().enumerate() {
        let (dx, dy) = (xs[i % columns], ys[i / columns]);
        for (node, pos) in nodes {
            positions.insert(
                ids[node],
                Point {
                    x: pos.x + dx,
                    y: pos.y + dy,
                },
            );
        }
    }
    positions
}

/// The connected components (ignoring direction), each sorted, largest first, then by their
/// first node.
fn components(count: usize, edges: &BTreeSet<(usize, usize)>) -> Vec<Vec<usize>> {
    let mut parent: Vec<usize> = (0..count).collect();
    fn root(parent: &mut [usize], mut node: usize) -> usize {
        while parent[node] != node {
            parent[node] = parent[parent[node]];
            node = parent[node];
        }
        node
    }
    for &(a, b) in edges {
        let (ra, rb) = (root(&mut parent, a), root(&mut parent, b));
        if ra != rb {
            parent[ra.max(rb)] = ra.min(rb);
        }
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for node in 0..count {
        let r = root(&mut parent, node);
        groups.entry(r).or_default().push(node);
    }
    let mut groups: Vec<Vec<usize>> = groups.into_values().collect();
    groups.sort_by(|a, b| b.len().cmp(&a.len()).then(a[0].cmp(&b[0])));
    groups
}

/// Lays out one component with its top-left corner at the origin. Returns each node's position
/// and the component's size.
fn layered(
    nodes: &[usize],
    edges: &BTreeSet<(usize, usize)>,
    ids: &[u64],
    sizes: &HashMap<u64, Size>,
    options: &LayoutOptions,
) -> (Vec<(usize, Point)>, Size) {
    let local: BTreeMap<usize, usize> = nodes.iter().enumerate().map(|(i, n)| (*n, i)).collect();
    let n = nodes.len();
    let mut out = vec![Vec::new(); n];
    for &(a, b) in edges {
        if let (Some(&a), Some(&b)) = (local.get(&a), local.get(&b)) {
            out[a].push(b);
        }
    }

    // 1. Break cycles: a DFS reverses every edge that points back to a node on its stack.
    let mut dag = BTreeSet::new();
    let mut state = vec![0u8; n]; // 0 = new, 1 = on the stack, 2 = done
    for start in 0..n {
        if state[start] != 0 {
            continue;
        }
        let mut stack = vec![(start, 0usize)];
        state[start] = 1;
        while let Some(top) = stack.last_mut() {
            let node = top.0;
            if let Some(&target) = out[node].get(top.1) {
                top.1 += 1;
                match state[target] {
                    1 => {
                        dag.insert((target, node));
                    }
                    0 => {
                        dag.insert((node, target));
                        state[target] = 1;
                        stack.push((target, 0));
                    }
                    _ => {
                        dag.insert((node, target));
                    }
                }
            } else {
                state[node] = 2;
                stack.pop();
            }
        }
    }

    // 2. Rank by longest path (Kahn's algorithm, smallest node first).
    let mut successors = vec![Vec::new(); n];
    let mut neighbors = vec![Vec::new(); n];
    let mut in_degree = vec![0usize; n];
    for &(a, b) in &dag {
        successors[a].push(b);
        neighbors[a].push(b);
        neighbors[b].push(a);
        in_degree[b] += 1;
    }
    let mut ready: BTreeSet<usize> = (0..n).filter(|&v| in_degree[v] == 0).collect();
    let mut rank = vec![0usize; n];
    while let Some(v) = ready.pop_first() {
        for &w in &successors[v] {
            rank[w] = rank[w].max(rank[v] + 1);
            in_degree[w] -= 1;
            if in_degree[w] == 0 {
                ready.insert(w);
            }
        }
    }
    let layer_count = rank.iter().max().map_or(0, |max| max + 1);
    let mut layers: Vec<Vec<usize>> = vec![Vec::new(); layer_count];
    for v in 0..n {
        layers[rank[v]].push(v);
    }

    // 3. Barycenter sweeps: order each layer by the mean position of its neighbours in the
    // layers already ordered (earlier layers going down, later layers going up).
    let mut order = vec![0usize; n];
    for layer in &layers {
        for (i, &v) in layer.iter().enumerate() {
            order[v] = i;
        }
    }
    for sweep in 0..options.sweeps {
        let down = sweep % 2 == 0;
        let sequence: Vec<usize> = if down {
            (1..layer_count).collect()
        } else {
            (0..layer_count.saturating_sub(1)).rev().collect()
        };
        for l in sequence {
            let mut keyed: Vec<(f32, usize, usize)> = layers[l]
                .iter()
                .map(|&v| {
                    let fixed: Vec<usize> = neighbors[v]
                        .iter()
                        .copied()
                        .filter(|&w| if down { rank[w] < l } else { rank[w] > l })
                        .collect();
                    let bary = if fixed.is_empty() {
                        order[v] as f32
                    } else {
                        fixed.iter().map(|&w| order[w] as f32).sum::<f32>() / fixed.len() as f32
                    };
                    (bary, order[v], v)
                })
                .collect();
            keyed.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            layers[l] = keyed.into_iter().map(|(_, _, v)| v).collect();
            for (i, &v) in layers[l].iter().enumerate() {
                order[v] = i;
            }
        }
    }

    // 4. Place: layers left to right, boxes stacked with their real heights, each layer
    // centred vertically on the tallest one.
    let size = |v: usize| size_of(sizes, ids[nodes[v]]);
    let heights: Vec<f32> = layers
        .iter()
        .map(|layer| {
            let boxes: f32 = layer.iter().map(|&v| size(v).height).sum();
            boxes + options.node_gap * layer.len().saturating_sub(1) as f32
        })
        .collect();
    let tallest = heights.iter().copied().fold(0.0, f32::max);
    let mut positions = Vec::with_capacity(n);
    let mut x = 0.0;
    for (layer, height) in layers.iter().zip(&heights) {
        let mut y = (tallest - height) / 2.0;
        let mut widest = 0.0f32;
        for &v in layer {
            let s = size(v);
            positions.push((nodes[v], Point { x, y }));
            y += s.height + options.node_gap;
            widest = widest.max(s.width);
        }
        x += widest + options.layer_gap;
    }
    let width = (x - options.layer_gap).max(0.0);
    (
        positions,
        Size {
            width,
            height: tallest,
        },
    )
}
