//! Orthogonal, obstacle-avoiding edge routing (R14).
//!
//! Every relationship leaves the side of its FK column's row and enters the side of the
//! referenced column's row; boxes stacked above one another are joined through the bottom of the
//! upper box and the top of the lower one instead, the ports spread along that side. The route steps straight out of each box by `margin` (the "stub"),
//! then an A* search over a sparse grid — the edges of the inflated boxes plus the stub
//! coordinates — joins the two stubs, paying extra for every bend and for crossing or running
//! along an earlier route. Segments that still lie on top of another route are moved apart
//! afterwards. Relations are routed in id order, so the result is deterministic.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

use crate::model::{Diagram, DiagramTable, Point, Rect, Relation, Size};

/// Each relationship's routed polyline, keyed by relation id, from its `from` port to its `to`
/// port.
pub type Routes = HashMap<u64, Vec<Point>>;

/// Row metrics and routing costs. The header and row heights must match how the app draws a
/// table, so the ports land on the column rows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RouteOptions {
    /// Height of a table box's header (the name), above the first column row.
    pub header_height: f32,
    /// Height of one column row.
    pub row_height: f32,
    /// How far routes keep clear of every box; also the length of the port stubs.
    pub margin: f32,
    /// Extra cost of one bend, in world units of length.
    pub bend_penalty: f32,
    /// Extra cost of crossing, or running along, an earlier route.
    pub crossing_penalty: f32,
    /// Distance between two parallel segments that would otherwise overlap.
    pub parallel_gap: f32,
}

impl Default for RouteOptions {
    fn default() -> Self {
        Self {
            header_height: 30.0,
            row_height: 18.0,
            margin: 16.0,
            bend_penalty: 40.0,
            crossing_penalty: 60.0,
            parallel_gap: 6.0,
        }
    }
}

const EPS: f32 = 1e-3;

/// A port: a point on a box's side, and the side's outward direction.
#[derive(Debug, Clone, Copy)]
struct Port {
    point: Point,
    /// The table the port sits on.
    table: u64,
    /// The outward direction: `(-1, 0)` on the left side, `(1, 0)` on the right, `(0, -1)` on
    /// the top and `(0, 1)` on the bottom.
    dir: (f32, f32),
}

impl Port {
    /// The search orientation of the stub: 0 for a left or right port, 1 for a top or bottom one.
    fn axis(self) -> usize {
        usize::from(self.dir.1 != 0.0)
    }
}

fn size_of(sizes: &HashMap<u64, Size>, id: u64) -> Size {
    sizes.get(&id).copied().unwrap_or_default()
}

/// The y of a column's row centre; the header's centre when the column is unknown or hidden.
fn row_y(table: &DiagramTable, column: Option<&String>, options: &RouteOptions) -> f32 {
    let row = column
        .and_then(|name| table.columns.iter().position(|c| &c.name == name))
        .and_then(|index| table.row_of(index));
    match row {
        Some(index) => {
            table.pos.y + options.header_height + options.row_height * (index as f32 + 0.5)
        }
        None => table.pos.y + options.header_height / 2.0,
    }
}

/// The relation's `from` and `to` ports. Boxes side by side face each other; boxes that overlap
/// horizontally (one above the other, or a self reference) both use their right side.
fn ports(
    diagram: &Diagram,
    sizes: &HashMap<u64, Size>,
    options: &RouteOptions,
    relation: &Relation,
) -> Option<(Port, Port)> {
    let from = diagram.table(relation.from.table)?;
    let to = diagram.table(relation.to.table)?;
    let (from_size, to_size) = (
        size_of(sizes, relation.from.table),
        size_of(sizes, relation.to.table),
    );
    let (from_left, from_right) = (from.pos.x, from.pos.x + from_size.width);
    let (to_left, to_right) = (to.pos.x, to.pos.x + to_size.width);
    let (from_top, from_bottom) = (from.pos.y, from.pos.y + from_size.height);
    let (to_top, to_bottom) = (to.pos.y, to.pos.y + to_size.height);
    // How far apart the boxes are on each axis; negative when they overlap on it.
    let gap_x = from_left.max(to_left) - from_right.min(to_right);
    let gap_y = from_top.max(to_top) - from_bottom.min(to_bottom);
    let side = |table: &DiagramTable, size: Size, dir: (f32, f32), column: Option<&String>| {
        let point = if dir.1 != 0.0 {
            // Top or bottom: the middle of the side (the routing spreads shared sides).
            Point {
                x: table.pos.x + size.width / 2.0,
                y: if dir.1 > 0.0 {
                    table.pos.y + size.height
                } else {
                    table.pos.y
                },
            }
        } else {
            Point {
                x: if dir.0 > 0.0 {
                    table.pos.x + size.width
                } else {
                    table.pos.x
                },
                y: row_y(table, column, options),
            }
        };
        Port {
            point,
            table: table.id,
            dir,
        }
    };
    let (from_dir, to_dir) = if from.id == to.id {
        ((1.0, 0.0), (1.0, 0.0))
    } else if gap_y > 0.0 && gap_y > gap_x {
        // Stacked: join the facing top and bottom sides.
        if to_top > from_top {
            ((0.0, 1.0), (0.0, -1.0))
        } else {
            ((0.0, -1.0), (0.0, 1.0))
        }
    } else if gap_x <= 0.0 {
        // Overlapping in both directions: both leave by the right side.
        ((1.0, 0.0), (1.0, 0.0))
    } else if to_left + to_right > from_left + from_right {
        ((1.0, 0.0), (-1.0, 0.0))
    } else {
        ((-1.0, 0.0), (1.0, 0.0))
    };
    Some((
        side(from, from_size, from_dir, relation.from.columns.first()),
        side(to, to_size, to_dir, relation.to.columns.first()),
    ))
}

/// A straight line between the relation's two ports, drawn while a table is dragged. `None`
/// when one of its tables is missing.
pub fn straight(
    diagram: &Diagram,
    sizes: &HashMap<u64, Size>,
    options: &RouteOptions,
    relation: &Relation,
) -> Option<Vec<Point>> {
    let (from, to) = ports(diagram, sizes, options, relation)?;
    Some(
        self_loop(diagram, sizes, options, relation, from, to)
            .unwrap_or_else(|| vec![from.point, to.point]),
    )
}

/// The route of a relation whose two ports coincide (a column referencing itself): out to the
/// stub, one row down (up on the box's last row), and back in to the side, so the route is
/// visible and both of its ends have a direction. `None` when the ports are distinct.
fn self_loop(
    diagram: &Diagram,
    sizes: &HashMap<u64, Size>,
    options: &RouteOptions,
    relation: &Relation,
    from: Port,
    to: Port,
) -> Option<Vec<Point>> {
    if (from.point.x - to.point.x).abs() >= EPS || (from.point.y - to.point.y).abs() >= EPS {
        return None;
    }
    let table = diagram.table(relation.to.table)?;
    let bottom = table.pos.y + size_of(sizes, table.id).height;
    let p = from.point;
    let dy = if p.y + options.row_height < bottom {
        options.row_height
    } else {
        -options.row_height
    };
    let x = p.x + from.dir.0 * options.margin;
    Some(vec![
        p,
        Point { x, y: p.y },
        Point { x, y: p.y + dy },
        Point {
            x: p.x,
            y: p.y + dy,
        },
    ])
}

/// Routes every relationship whose two tables are in the diagram. Notes (with their own size)
/// are obstacles like the table boxes.
pub fn route_all(diagram: &Diagram, sizes: &HashMap<u64, Size>, options: &RouteOptions) -> Routes {
    let margin = options.margin;
    let obstacles: Vec<(u64, Rect)> = diagram
        .tables
        .iter()
        .map(|table| (table.id, table.pos, size_of(sizes, table.id)))
        .chain(
            diagram
                .notes
                .iter()
                .map(|note| (note.id, note.pos, note.size)),
        )
        .map(|(id, pos, size)| {
            let rect = Rect {
                origin: Point {
                    x: pos.x - margin,
                    y: pos.y - margin,
                },
                size: Size {
                    width: size.width + 2.0 * margin,
                    height: size.height + 2.0 * margin,
                },
            };
            (id, rect)
        })
        .collect();

    let mut relations: Vec<&Relation> = diagram.relations.iter().collect();
    relations.sort_by_key(|relation| relation.id);
    let stub = |port: Port| Point {
        x: port.point.x + port.dir.0 * margin,
        y: port.point.y + port.dir.1 * margin,
    };
    let mut jobs: Vec<(&Relation, Port, Port)> = relations
        .into_iter()
        .filter_map(|relation| {
            let (from, to) = ports(diagram, sizes, options, relation)?;
            Some((relation, from, to))
        })
        .collect();

    spread_vertical_ports(diagram, sizes, &mut jobs);

    let mut xs = Vec::with_capacity(obstacles.len() * 2 + jobs.len() * 2);
    let mut ys = Vec::with_capacity(xs.capacity());
    for (_, rect) in &obstacles {
        xs.extend([rect.origin.x, rect.origin.x + rect.size.width]);
        ys.extend([rect.origin.y, rect.origin.y + rect.size.height]);
    }
    for (_, from, to) in &jobs {
        for point in [stub(*from), stub(*to)] {
            xs.push(point.x);
            ys.push(point.y);
        }
    }
    let mut grid = Grid::new(xs, ys, &obstacles);
    let mut search = Search::new(grid.xs.len() * grid.ys.len());

    let mut routed: Vec<(u64, u64, u64, Vec<Point>)> = Vec::with_capacity(jobs.len());
    for (relation, from, to) in jobs {
        if let Some(points) = self_loop(diagram, sizes, options, relation, from, to) {
            routed.push((relation.id, relation.from.table, relation.to.table, points));
            continue;
        }
        let (start, goal) = (stub(from), stub(to));
        let path = grid
            .node_at(start)
            .zip(grid.node_at(goal))
            .and_then(|(start, goal)| {
                search.find(&grid, start, goal, (from.axis(), to.axis()), options)
            });
        let points = match path {
            Some(path) => {
                grid.mark_used(&path);
                let mut points = vec![from.point];
                points.extend(path.iter().map(|&node| grid.point(node)));
                points.push(to.point);
                simplify(points)
            }
            // No path: a single bend from one port to the other.
            None => vec![
                from.point,
                Point {
                    x: to.point.x,
                    y: from.point.y,
                },
                to.point,
            ],
        };
        routed.push((relation.id, relation.from.table, relation.to.table, points));
    }
    separate_parallel(&mut routed, &obstacles, options.parallel_gap);
    routed
        .into_iter()
        .map(|(id, _, _, points)| (id, points))
        .collect()
}

/// Spreads the ports that share a top or bottom side evenly along it, ordered by where the other
/// end lies so the routes do not cross needlessly. A side with one port keeps the middle.
fn spread_vertical_ports(
    diagram: &Diagram,
    sizes: &HashMap<u64, Size>,
    jobs: &mut [(&Relation, Port, Port)],
) {
    // (table, bottom side) -> (job, end, x of the other end)
    // (table, bottom side) -> the (job, end, other end's x) of every port on that side.
    type SideGroups = HashMap<(u64, bool), Vec<(usize, usize, f32)>>;
    let mut groups: SideGroups = HashMap::new();
    for (index, (_, from, to)) in jobs.iter().enumerate() {
        for (end, port, other) in [(0, from, to), (1, to, from)] {
            if port.dir.1 != 0.0 {
                groups
                    .entry((port.table, port.dir.1 > 0.0))
                    .or_default()
                    .push((index, end, other.point.x));
            }
        }
    }
    for ((table, _), mut ports) in groups {
        let Some(table) = diagram.table(table) else {
            continue;
        };
        let width = size_of(sizes, table.id).width;
        ports.sort_by(|a, b| a.2.total_cmp(&b.2).then(a.0.cmp(&b.0)).then(a.1.cmp(&b.1)));
        let count = ports.len() as f32;
        for (rank, (index, end, _)) in ports.into_iter().enumerate() {
            let x = table.pos.x + width * (rank as f32 + 1.0) / (count + 1.0);
            let port = if end == 0 {
                &mut jobs[index].1
            } else {
                &mut jobs[index].2
            };
            port.point.x = x;
        }
    }
}

/// Drops repeated points and the middle point of three collinear ones.
fn simplify(points: Vec<Point>) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::with_capacity(points.len());
    for point in points {
        if let Some(last) = out.last()
            && (last.x - point.x).abs() < EPS
            && (last.y - point.y).abs() < EPS
        {
            continue;
        }
        if let [.., a, b] = out.as_slice()
            && ((a.x - b.x).abs() < EPS && (b.x - point.x).abs() < EPS
                || (a.y - b.y).abs() < EPS && (b.y - point.y).abs() < EPS)
        {
            out.pop();
        }
        out.push(point);
    }
    out
}

/// The sparse routing grid: every distinct x and y of the inflated boxes and the stubs.
struct Grid {
    xs: Vec<f32>,
    ys: Vec<f32>,
    /// Edge `(i, j)`–`(i + 1, j)` runs through a box, indexed `j * nx + i`.
    h_blocked: Vec<bool>,
    /// Edge `(i, j)`–`(i, j + 1)` runs through a box, indexed `j * nx + i`.
    v_blocked: Vec<bool>,
    /// Which directions earlier routes used through each node: bit 0 horizontal, bit 1 vertical.
    used: Vec<u8>,
}

fn sorted_unique(mut values: Vec<f32>) -> Vec<f32> {
    values.sort_by(f32::total_cmp);
    values.dedup_by(|a, b| (*a - *b).abs() < EPS);
    values
}

impl Grid {
    fn new(xs: Vec<f32>, ys: Vec<f32>, obstacles: &[(u64, Rect)]) -> Self {
        let (xs, ys) = (sorted_unique(xs), sorted_unique(ys));
        let (nx, ny) = (xs.len(), ys.len());
        let mut h_blocked = vec![false; nx * ny];
        let mut v_blocked = vec![false; nx * ny];
        // Box edges are grid lines, so a grid edge either lies inside a box's open interior or
        // outside it entirely.
        let first_after = |values: &[f32], v: f32| values.partition_point(|c| *c <= v + EPS);
        let first_from = |values: &[f32], v: f32| values.partition_point(|c| *c < v - EPS);
        for (_, rect) in obstacles {
            let (left, right) = (rect.origin.x, rect.origin.x + rect.size.width);
            let (top, bottom) = (rect.origin.y, rect.origin.y + rect.size.height);
            // Grid lines strictly inside the box.
            let inner_x = first_after(&xs, left)..first_from(&xs, right);
            let inner_y = first_after(&ys, top)..first_from(&ys, bottom);
            // Grid lines on or inside the box's sides.
            let span_x = first_from(&xs, left)..first_after(&xs, right);
            let span_y = first_from(&ys, top)..first_after(&ys, bottom);
            for j in inner_y.clone() {
                for i in span_x.start..span_x.end.saturating_sub(1) {
                    h_blocked[j * nx + i] = true;
                }
            }
            for j in span_y.start..span_y.end.saturating_sub(1) {
                for i in inner_x.clone() {
                    v_blocked[j * nx + i] = true;
                }
            }
        }
        Self {
            xs,
            ys,
            h_blocked,
            v_blocked,
            used: vec![0; nx * ny],
        }
    }

    fn nx(&self) -> usize {
        self.xs.len()
    }

    fn node_at(&self, point: Point) -> Option<usize> {
        let find = |values: &[f32], v: f32| {
            let i = values.partition_point(|c| *c < v - EPS);
            (i < values.len() && (values[i] - v).abs() < EPS).then_some(i)
        };
        Some(find(&self.ys, point.y)? * self.nx() + find(&self.xs, point.x)?)
    }

    fn point(&self, node: usize) -> Point {
        Point {
            x: self.xs[node % self.nx()],
            y: self.ys[node / self.nx()],
        }
    }

    fn mark_used(&mut self, path: &[usize]) {
        for pair in path.windows(2) {
            let bit = if pair[0] / self.nx() == pair[1] / self.nx() {
                1
            } else {
                2
            };
            self.used[pair[0]] |= bit;
            self.used[pair[1]] |= bit;
        }
    }
}

/// A* frontier entry; the heap pops the lowest `f`, then the deepest `g`, then the lowest state.
#[derive(Clone, Copy, PartialEq)]
struct Entry {
    f: f32,
    g: f32,
    state: u32,
}

impl Eq for Entry {}

impl Ord for Entry {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .f
            .total_cmp(&self.f)
            .then(self.g.total_cmp(&other.g))
            .then(other.state.cmp(&self.state))
    }
}

impl PartialOrd for Entry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Reusable A* buffers. A search state is `node * 2 + orientation` (0 horizontal, 1 vertical);
/// `stamp` marks which entries belong to the current search, so nothing is cleared between
/// routes.
struct Search {
    g: Vec<f32>,
    parent: Vec<u32>,
    seen: Vec<u32>,
    closed: Vec<u32>,
    stamp: u32,
    heap: BinaryHeap<Entry>,
}

impl Search {
    fn new(nodes: usize) -> Self {
        Self {
            g: vec![0.0; nodes * 2],
            parent: vec![0; nodes * 2],
            seen: vec![0; nodes * 2],
            closed: vec![0; nodes * 2],
            stamp: 0,
            heap: BinaryHeap::new(),
        }
    }

    /// The grid nodes from `start` to `goal`. A stub leaves its box along its port's axis, so the
    /// search starts in `axes.0` and must end in `axes.1` (0 horizontal, 1 vertical).
    fn find(
        &mut self,
        grid: &Grid,
        start: usize,
        goal: usize,
        axes: (usize, usize),
        options: &RouteOptions,
    ) -> Option<Vec<usize>> {
        self.stamp += 1;
        self.heap.clear();
        let nx = grid.nx();
        let ny = grid.ys.len();
        let target = grid.point(goal);
        let heuristic = |node: usize| {
            let p = grid.point(node);
            (p.x - target.x).abs() + (p.y - target.y).abs()
        };
        let start_state = (start * 2 + axes.0) as u32;
        let goal_state = (goal * 2 + axes.1) as u32;
        self.g[start_state as usize] = 0.0;
        self.seen[start_state as usize] = self.stamp;
        self.parent[start_state as usize] = start_state;
        self.heap.push(Entry {
            f: heuristic(start),
            g: 0.0,
            state: start_state,
        });

        while let Some(Entry { g, state, .. }) = self.heap.pop() {
            let s = state as usize;
            if self.closed[s] == self.stamp {
                continue;
            }
            self.closed[s] = self.stamp;
            if state == goal_state {
                return Some(self.path(start_state, goal_state));
            }
            let (node, orientation) = (s / 2, s % 2);
            let (i, j) = (node % nx, node / nx);
            let mut moves: [Option<(usize, usize, f32)>; 3] = [None; 3];
            // Turning in place costs a bend.
            moves[0] = Some((node, 1 - orientation, options.bend_penalty));
            if orientation == 0 {
                if i > 0 && !grid.h_blocked[j * nx + i - 1] {
                    moves[1] = Some((node - 1, 0, grid.xs[i] - grid.xs[i - 1]));
                }
                if i + 1 < nx && !grid.h_blocked[j * nx + i] {
                    moves[2] = Some((node + 1, 0, grid.xs[i + 1] - grid.xs[i]));
                }
            } else {
                if j > 0 && !grid.v_blocked[(j - 1) * nx + i] {
                    moves[1] = Some((node - nx, 1, grid.ys[j] - grid.ys[j - 1]));
                }
                if j + 1 < ny && !grid.v_blocked[j * nx + i] {
                    moves[2] = Some((node + nx, 1, grid.ys[j + 1] - grid.ys[j]));
                }
            }
            for (next, next_orientation, mut cost) in moves.into_iter().flatten() {
                if next != node {
                    let (same, other) = (1u8 << orientation, 1u8 << (1 - orientation));
                    if grid.used[next] & other != 0 {
                        cost += options.crossing_penalty;
                    }
                    if grid.used[next] & same != 0 && grid.used[node] & same != 0 {
                        cost += options.crossing_penalty;
                    }
                }
                let next_state = next * 2 + next_orientation;
                let next_g = g + cost;
                if self.closed[next_state] == self.stamp
                    || self.seen[next_state] == self.stamp && self.g[next_state] <= next_g
                {
                    continue;
                }
                self.seen[next_state] = self.stamp;
                self.g[next_state] = next_g;
                self.parent[next_state] = state;
                self.heap.push(Entry {
                    f: next_g + heuristic(next),
                    g: next_g,
                    state: next_state as u32,
                });
            }
        }
        None
    }

    fn path(&self, start_state: u32, goal_state: u32) -> Vec<usize> {
        let mut nodes = vec![goal_state as usize / 2];
        let mut state = goal_state;
        while state != start_state {
            state = self.parent[state as usize];
            let node = state as usize / 2;
            if nodes.last() != Some(&node) {
                nodes.push(node);
            }
        }
        nodes.reverse();
        nodes
    }
}

/// Whether an axis-aligned segment runs through the open interior of `rect`.
fn crosses(a: Point, b: Point, rect: &Rect) -> bool {
    let (left, right) = (rect.origin.x, rect.origin.x + rect.size.width);
    let (top, bottom) = (rect.origin.y, rect.origin.y + rect.size.height);
    let (x1, x2) = (a.x.min(b.x), a.x.max(b.x));
    let (y1, y2) = (a.y.min(b.y), a.y.max(b.y));
    let inside_x = left + EPS < x1 && x2 < right - EPS;
    let inside_y = top + EPS < y1 && y2 < bottom - EPS;
    let spans_x = x1.max(left) < x2.min(right) - EPS;
    let spans_y = y1.max(top) < y2.min(bottom) - EPS;
    inside_x && spans_y || inside_y && spans_x
}

/// Whether two segments are collinear and overlap over a positive length.
fn overlaps(a: (Point, Point), b: (Point, Point)) -> bool {
    let shared = |a1: f32, a2: f32, b1: f32, b2: f32| {
        a1.min(a2).max(b1.min(b2)) < a1.max(a2).min(b1.max(b2)) - EPS
    };
    let vertical = |s: (Point, Point)| (s.0.x - s.1.x).abs() < EPS;
    let horizontal = |s: (Point, Point)| (s.0.y - s.1.y).abs() < EPS;
    vertical(a) && vertical(b) && (a.0.x - b.0.x).abs() < EPS && shared(a.0.y, a.1.y, b.0.y, b.1.y)
        || horizontal(a)
            && horizontal(b)
            && (a.0.y - b.0.y).abs() < EPS
            && shared(a.0.x, a.1.x, b.0.x, b.1.x)
}

fn overlap_count(points: &[Point], others: &[&[Point]]) -> usize {
    points
        .windows(2)
        .map(|s| {
            others
                .iter()
                .flat_map(|other| other.windows(2))
                .filter(|o| overlaps((s[0], s[1]), (o[0], o[1])))
                .count()
        })
        .sum()
}

/// Moves inner segments that lie on top of another route's segment sideways by multiples of
/// `gap`, keeping them clear of every box. The port segments stay where they are.
fn separate_parallel(
    routes: &mut [(u64, u64, u64, Vec<Point>)],
    obstacles: &[(u64, Rect)],
    gap: f32,
) {
    if gap <= 0.0 {
        return;
    }
    for k in 0..routes.len() {
        let (_, from, to, _) = routes[k];
        let mut points = routes[k].3.clone();
        for s in 1..points.len().saturating_sub(2) {
            let others: Vec<&[Point]> = routes
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != k)
                .map(|(_, route)| route.3.as_slice())
                .collect();
            let before = overlap_count(&points, &others);
            let segment = (points[s], points[s + 1]);
            if !others
                .iter()
                .flat_map(|other| other.windows(2))
                .any(|o| overlaps(segment, (o[0], o[1])))
            {
                continue;
            }
            let vertical = (segment.0.x - segment.1.x).abs() < EPS;
            for step in [1.0, -1.0, 2.0, -2.0, 3.0, -3.0] {
                let mut candidate = points.clone();
                for p in &mut candidate[s..=s + 1] {
                    if vertical {
                        p.x += step * gap;
                    } else {
                        p.y += step * gap;
                    }
                }
                // The moved segment keeps clear of every box; its neighbours (which may be the
                // port segments) of every box but the route's own two.
                let clear = obstacles.iter().all(|(id, rect)| {
                    !crosses(candidate[s], candidate[s + 1], rect)
                        && (*id == from
                            || *id == to
                            || !crosses(candidate[s - 1], candidate[s], rect)
                                && !crosses(candidate[s + 1], candidate[s + 2], rect))
                });
                if clear && overlap_count(&candidate, &others) < before {
                    points = candidate;
                    break;
                }
            }
        }
        routes[k].3 = points;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f32, y: f32) -> Point {
        Point { x, y }
    }

    #[test]
    fn simplify_drops_duplicates_and_collinear_points() {
        let points = vec![
            p(0.0, 0.0),
            p(5.0, 0.0),
            p(5.0, 0.0),
            p(10.0, 0.0),
            p(10.0, 5.0),
        ];
        assert_eq!(
            simplify(points),
            vec![p(0.0, 0.0), p(10.0, 0.0), p(10.0, 5.0)]
        );
    }

    #[test]
    fn identical_routes_are_pulled_apart() {
        let route = vec![p(0.0, 0.0), p(50.0, 0.0), p(50.0, 100.0), p(100.0, 100.0)];
        let mut routes = vec![(1, 10, 11, route.clone()), (2, 10, 11, route)];
        separate_parallel(&mut routes, &[], 6.0);
        // The inner vertical segment of the first route moved; the port segments did not.
        assert_eq!(routes[0].3[1], p(56.0, 0.0));
        assert_eq!(routes[0].3[2], p(56.0, 100.0));
        assert_eq!(routes[1].3[1], p(50.0, 0.0));
    }
}
