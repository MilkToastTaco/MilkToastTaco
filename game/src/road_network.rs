//! Road network graph (`road_network`).
//!
//! The Map Editor welds road endpoints onto other roads as
//! [`crate::map_data::RoadLink`] connections — that metadata is everything
//! future AI traffic needs to route across hand-drawn maps. This module
//! turns a saved map into a plain undirected graph ready for pathfinding:
//!
//! - every connection is a NODE (roads meeting at an intersection),
//! - every open road end with no connection is a dead-end NODE,
//! - each road contributes EDGES along its own path between those nodes
//!   (a road passing through several junctions splits into segments).
//!
//! Links whose endpoint drifted off its host road's line (the host was
//! dragged and the link never re-welded) are IGNORED: stale data degrades
//! into disconnected roads instead of bogus intersections. Nodes merge
//! when closer than [`NODE_MERGE_RADIUS`], so junctions the editor snapped
//! slightly apart (or several roads ending on the same host spline)
//! become one intersection node.
//!
//! Pure map math — no Bevy systems yet. Traffic AI lands later; the
//! roundabout tool (`to_do.md`) will reuse the same node/edge ideas.

use crate::map_data::MapData;
use crate::roads::{sample_spline, RoadSpline};
use bevy::prelude::*;

// Two junction positions closer than this are ONE intersection (world px).
// Roughly half a road tile's band width — snapped endpoints land within a
// pixel of each other, hand-made maps stay well apart.
pub const NODE_MERGE_RADIUS: f32 = 24.0;

// A link is only "live" while its endpoint sits this close to its host
// road's sampled line. Farther = the link is stale (host moved and never
// re-welded) and must not create a phantom intersection.
pub const LINK_DRIFT_RADIUS: f32 = 40.0;

// A plain undirected road graph: node positions (world px) + edge pairs
// (indexes into `nodes`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RoadGraph {
    pub nodes: Vec<Vec2>,
    pub edges: Vec<(usize, usize)>,
}

impl RoadGraph {
    // Neighbors of `node` (edge endpoints from every edge touching it).
    pub fn neighbors(&self, node: usize) -> Vec<usize> {
        self.edges
            .iter()
            .filter(|(a, b)| *a == node || *b == node)
            .map(|(a, b)| if *a == node { *b } else { *a })
            .collect()
    }

    // Index of the closest node to `pos`, or `None` when none is within
    // `radius` (handy for anchoring future systems like delivery markers
    // or AI spawn points to the road network).
    pub fn nearest_node(&self, pos: Vec2, radius: f32) -> Option<usize> {
        self.nodes
            .iter()
            .enumerate()
            .filter_map(|(i, n)| {
                let d = n.distance(pos);
                (d <= radius).then_some((i, d))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }
}

// Small arc-length table over a road's sampled polyline (memoized once per
// graph build — the builder visits every road several times through links).
struct RoadLine {
    /// Dense sampled points (`crate::roads::sample_spline`).
    line: Vec<Vec2>,
    cum: Vec<f32>,
    total: f32,
}

impl RoadLine {
    // `None` for stub roads (fewer than 2 points): they drive nowhere and
    // contribute nothing to the graph.
    fn build(points: &[Vec2], closed: bool) -> Option<RoadLine> {
        if points.len() < 2 {
            return None;
        }
        let spline = RoadSpline {
            points: points.to_vec(),
            closed,
            kind: crate::map_data::RoadKind::Sealed, // kind is irrelevant here
        };
        let line = sample_spline(&spline);
        if line.len() < 2 {
            return None;
        }
        let mut cum = Vec::with_capacity(line.len());
        cum.push(0.0);
        for w in line.windows(2) {
            let last = *cum.last().expect("seeded above");
            cum.push(last + w[0].distance(w[1]));
        }
        let total = *cum.last().expect("non-empty");
        if total <= 0.0 {
            return None;
        }
        Some(RoadLine { line, cum, total })
    }

    // Shortest distance from `world` onto the sampled line.
    fn distance_to(&self, world: Vec2) -> f32 {
        distance_to_polyline(&self.line, world)
    }

    // Arc-length position of the point ON this line nearest to `world` —
    // where a welding road's endpoint crosses us as a fraction of length
    // in [0, total].
    fn arc_param_of(&self, world: Vec2) -> f32 {
        let index = nearest_line_index(&self.line, world);
        self.cum[index]
    }
}

// Builder state: node dedupe by position, edge list.
struct GraphBuilder {
    graph: RoadGraph,
}

impl GraphBuilder {
    fn new() -> Self {
        GraphBuilder {
            graph: RoadGraph::default(),
        }
    }

    // Node id for `pos`, creating one only when no existing node sits
    // within [`NODE_MERGE_RADIUS`]. This is what makes two roads welded to
    // the same host share a single intersection node.
    fn node(&mut self, pos: Vec2) -> usize {
        if let Some(i) = self.graph.nearest_node(pos, NODE_MERGE_RADIUS) {
            return i;
        }
        self.graph.nodes.push(pos);
        self.graph.nodes.len() - 1
    }

    fn edge(&mut self, a: usize, b: usize) {
        self.graph.edges.push((a, b));
    }
}

// Turn a map's roads + [`crate::map_data::RoadLink`] connections into the
// drivable graph described at the top of this file.
pub fn road_graph(map: &MapData) -> RoadGraph {
    // One sampled line per road, built once.
    let lines: Vec<Option<RoadLine>> = map
        .roads
        .iter()
        .map(|r| RoadLine::build(&r.points, r.closed))
        .collect();

    // Every link that currently resolves to a real crossing: the crossing
    // position is the LINKER road's endpoint position, validated against
    // the HOST road's line (drifted links ignored — see the module docs).
    // Result: for road index i, the crossing positions landing ON it.
    let mut inbound: Vec<Vec<Vec2>> = (0..map.roads.len()).map(|_| Vec::new()).collect();
    for road in &map.roads {
        for link in &road.links {
            let Some(host_line) = lines.get(link.other).and_then(|x| x.as_ref()) else {
                continue;
            };
            let Some(pos) = road.points.get(link.point) else {
                continue;
            };
            if link.point != 0 && link.point + 1 != road.points.len() {
                continue;
            }
            if host_line.distance_to(*pos) <= LINK_DRIFT_RADIUS {
                inbound[link.other].push(*pos);
            }
        }
    }

    let mut builder = GraphBuilder::new();
    for (ri, road) in map.roads.iter().enumerate() {
        let Some(host_line) = lines.get(ri).and_then(|x| x.as_ref()) else {
            continue;
        };

        // Own links: THIS road ends ON another road — junction at that end.
        let mut junctions: Vec<(f32, usize)> = vec![]; // (arc param, node id)
        for link in &road.links {
            let Some(other_line) = lines.get(link.other).and_then(|x| x.as_ref()) else {
                continue;
            };
            let Some(pos) = road.points.get(link.point) else {
                continue;
            };
            if link.point != 0 && link.point + 1 != road.points.len() {
                continue;
            }
            if other_line.distance_to(*pos) > LINK_DRIFT_RADIUS {
                continue;
            }
            let param = host_line.arc_param_of(*pos);
            let id = builder.node(*pos);
            junctions.push((param, id));
        }
        // Inbound crossings: other roads end ON this one — split here.
        for pos in inbound[ri].clone() {
            let param = host_line.arc_param_of(pos);
            let id = builder.node(pos);
            junctions.push((param, id));
        }

        // Open road ends without any junction: dead-end nodes so AI can
        // route ALONG the road and stop exactly where it stops.
        if !road.closed && road.points.len() >= 2 {
            let start = road.points[0];
            let ends_here =
                |id: usize| builder.graph.nodes[id].distance(start) <= NODE_MERGE_RADIUS;
            if !junctions.iter().any(|(_, id)| ends_here(*id)) {
                let id = builder.node(start);
                junctions.push((0.0, id));
            }
            let end = road.points[road.points.len() - 1];
            let ends_here = |id: usize| builder.graph.nodes[id].distance(end) <= NODE_MERGE_RADIUS;
            if !junctions.iter().any(|(_, id)| ends_here(*id)) {
                let id = builder.node(end);
                junctions.push((host_line.total, id));
            }
        }

        // Dedupe junctions that share a node (several roads welded to the
        // same spot) and order them along the road path.
        junctions.sort_by(|a, b| a.0.total_cmp(&b.0));
        junctions.dedup_by(|a, b| a.1 == b.1);

        // Consecutive junctions along the path become edges. For closed
        // loops the wrap edge (last → first) closes the ring — two
        // junctions on a loop give two parallel edges, one per arc, and a
        // single junction self-edges so the ring stays driveable from its
        // entrance.
        for window in junctions.windows(2) {
            builder.edge(window[0].1, window[1].1);
        }
        if road.closed {
            if junctions.len() >= 2 {
                builder.edge(junctions[junctions.len() - 1].1, junctions[0].1);
            } else if junctions.len() == 1 {
                builder.edge(junctions[0].1, junctions[0].1);
            }
        }
    }
    builder.graph
}

// Closest point on polyline `line` to `world` (plain segment projection,
// linear scan — polyline lengths stay in the thousands, and whole graph
// build is a one-off, not per frame).
fn distance_to_polyline(line: &[Vec2], world: Vec2) -> f32 {
    project_on_polyline(line, world).1
}

// (nearest sample index) for `world` along `line`.
fn nearest_line_index(line: &[Vec2], world: Vec2) -> usize {
    let mut best = 0usize;
    let mut best_d = f32::MAX;
    for (i, p) in line.iter().enumerate() {
        let d = p.distance_squared(world);
        if d < best_d {
            best_d = d;
            best = i;
        }
    }
    best
}

// (projection point, distance) of `world` onto `line`.
fn project_on_polyline(line: &[Vec2], world: Vec2) -> (Vec2, f32) {
    let mut best = (line.first().copied().unwrap_or(world), f32::MAX);
    for w in line.windows(2) {
        let seg = w[1] - w[0];
        let t = if seg.length_squared() <= f32::EPSILON {
            0.0
        } else {
            ((world - w[0]).dot(seg) / seg.length_squared()).clamp(0.0, 1.0)
        };
        let p = w[0] + seg * t;
        let d = p.distance(world);
        if d < best.1 {
            best = (p, d);
        }
    }
    best
}

#[cfg(test)]
mod road_network_tests {
    use super::*;
    use crate::map_data::{MapData, MapRoad, RoadLink};

    // Two straight roads, the first welded (endpoint position on the host
    // road's line) as if snapped by the editor.
    fn cross_map_with_drift(drift: f32) -> MapData {
        let mut map = MapData::new("m");
        // Road "bridge": horizontal, its LAST point welded onto "main"
        // (vertical) at (50, 0) — after drifting by `drift` in Y.
        map.roads.push(MapRoad {
            name: "bridge".into(),
            closed: false,
            kind: crate::map_data::RoadKind::Sealed,
            points: vec![Vec2::new(0.0, 0.0), Vec2::new(50.0, drift)],
            links: vec![RoadLink { point: 1, other: 1 }],
        });
        // Road "main": vertical through the crossing.
        map.roads.push(MapRoad {
            name: "main".into(),
            closed: false,
            kind: crate::map_data::RoadKind::Sealed,
            points: vec![Vec2::new(50.0, -100.0), Vec2::new(50.0, 100.0)],
            links: Vec::new(),
        });
        map
    }

    fn sorted_edges(edges: &[(usize, usize)]) -> Vec<(usize, usize)> {
        let mut out: Vec<(usize, usize)> = edges
            .iter()
            .map(|(a, b)| (*a, *b))
            .map(|(a, b)| if a <= b { (a, b) } else { (b, a) })
            .collect();
        out.sort();
        out.dedup();
        out
    }

    #[test]
    fn a_welded_road_joins_the_host_network() {
        let map = cross_map_with_drift(0.0);
        let graph = road_graph(&map);
        // Nodes: bridge start (dead end), the (50,0) junction, main's two
        // dead ends.
        assert_eq!(graph.nodes.len(), 4);
        assert!(graph
            .nodes
            .iter()
            .any(|n| n.distance(Vec2::new(50.0, 0.0)) <= NODE_MERGE_RADIUS));
        // Edges: bridge start—a junction, junction—main start, junction—main end.
        let edges = sorted_edges(&graph.edges);
        assert_eq!(edges.len(), 3, "edges: {edges:?}");
        // The junction sits on all three edges: exactly one node should be
        // shared by (route along all).
        let junction = graph
            .nodes
            .iter()
            .position(|n| n.distance(Vec2::new(50.0, 0.0)) <= NODE_MERGE_RADIUS)
            .expect("junction node");
        let neighbors = graph.neighbors(junction);
        assert_eq!(neighbors.len(), 3);
        // The junction splits "main": main's two ends remain separate nodes.
        let main_start = graph
            .nodes
            .iter()
            .position(|n| *n == Vec2::new(50.0, -100.0))
            .expect("main start");
        let main_end = graph
            .nodes
            .iter()
            .position(|n| *n == Vec2::new(50.0, 100.0))
            .expect("main end");
        assert_ne!(main_start, main_end);
    }

    #[test]
    fn drifted_links_do_not_create_fake_intersections() {
        // The endpoint was dragged away from the host's line without
        // re-attaching: the link stays in the file, but the graph ignores
        // it — the two roads read as two disconnected strips.
        let map = cross_map_with_drift(500.0);
        let graph = road_graph(&map);
        // Each road is alone: two dead-end nodes + one strip edge apiece.
        assert_eq!(graph.nodes.len(), 4);
        let edges = sorted_edges(&graph.edges);
        assert_eq!(edges.len(), 2, "edges: {edges:?}");
    }

    #[test]
    fn junctions_split_the_host_road() {
        let mut map = MapData::new("m");
        // Vertical host
        map.roads.push(MapRoad {
            name: "host".into(),
            closed: false,
            kind: crate::map_data::RoadKind::Sealed,
            points: vec![Vec2::new(50.0, 0.0), Vec2::new(50.0, 100.0)],
            links: Vec::new(),
        });
        // Two roads BOTH ending on it (at different heights).
        map.roads.push(MapRoad {
            name: "west".into(),
            closed: false,
            kind: crate::map_data::RoadKind::Sealed,
            points: vec![Vec2::new(0.0, 30.0), Vec2::new(50.0, 30.0)],
            links: vec![RoadLink { point: 1, other: 0 }],
        });
        map.roads.push(MapRoad {
            name: "east".into(),
            closed: false,
            kind: crate::map_data::RoadKind::Sealed,
            points: vec![Vec2::new(100.0, 70.0), Vec2::new(50.0, 70.0)],
            links: vec![RoadLink { point: 1, other: 0 }],
        });
        let graph = road_graph(&map);
        // Host: start, (50,30), (50,70), end → that's 4 nodes; roads west
        // and east contribute each start. 6 total.
        assert_eq!(graph.nodes.len(), 6, "nodes: {:?}", graph.nodes);
        // Host alone must be split into 3 consecutive edges. And every road
        // contributes exactly one. 5 edges total.
        let edges = sorted_edges(&graph.edges);
        assert_eq!(edges.len(), 5, "edges: {edges:?}");
    }

    #[test]
    fn closed_loops_cycle_through_their_junctions() {
        let mut map = MapData::new("m");
        // A closed square ring, its START point welded into "lane".
        map.roads.push(MapRoad {
            name: "ring".into(),
            closed: true,
            kind: crate::map_data::RoadKind::Sealed,
            points: vec![
                Vec2::new(0.0, 0.0),
                Vec2::new(100.0, 0.0),
                Vec2::new(100.0, 100.0),
                Vec2::new(0.0, 100.0),
            ],
            links: vec![RoadLink { point: 0, other: 1 }],
        });
        // A plain road ending at the ring's junction.
        map.roads.push(MapRoad {
            name: "lane".into(),
            closed: false,
            kind: crate::map_data::RoadKind::Sealed,
            points: vec![Vec2::new(-100.0, 0.0), Vec2::new(0.0, 0.0)],
            links: Vec::new(),
        });
        let graph = road_graph(&map);
        // Nodes: lane's far end, and the shared ring/lane junction.
        assert_eq!(graph.nodes.len(), 2);
        // lane→junction plus the ring's self-loop.
        let edges = sorted_edges(&graph.edges);
        assert_eq!(edges.len(), 2, "edges: {edges:?}");
        assert!(
            edges.iter().any(|(a, b)| a == b),
            "the ring keeps a driveable self-loop"
        );
    }

    #[test]
    fn unreachable_stub_roads_stay_out_of_the_graph() {
        let mut map = MapData::new("m");
        map.roads.push(MapRoad {
            name: "stub".into(),
            closed: false,
            kind: crate::map_data::RoadKind::Sealed,
            points: vec![Vec2::new(7.0, 7.0)],
            links: Vec::new(),
        });
        let graph = road_graph(&map);
        assert!(graph.nodes.is_empty() && graph.edges.is_empty());
    }

    #[test]
    fn nearest_node_finds_within_radius_only() {
        let map = cross_map_with_drift(0.0);
        let graph = road_graph(&map);
        assert_eq!(
            graph.nearest_node(Vec2::new(49.0, 1.0), 40.0),
            graph.nearest_node(Vec2::new(50.0, 0.0), 40.0)
        );
        assert_eq!(graph.nearest_node(Vec2::new(49.0, 1.0), 1.0), None);
    }
}
