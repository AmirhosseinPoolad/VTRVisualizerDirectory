//! Directed graph of tiles -> sub-tiles -> equivalent sites, plus a simple
//! layered (Sugiyama-style) layout.

use crate::arch::Arch;
use eframe::egui::{Pos2, Rect, Vec2, pos2, vec2};
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    Tile,
    SubTile,
    /// A pb_type referenced by at least one `<site>`.
    Site,
    /// A `<site>` whose pb_type is not in `<complexblocklist>`.
    UndefinedSite,
    /// A complex block that no tile references.
    UnusedBlock,
}

impl NodeKind {
    pub fn name(self) -> &'static str {
        match self {
            NodeKind::Tile => "Tile",
            NodeKind::SubTile => "Sub-tile",
            NodeKind::Site => "Site (pb_type)",
            NodeKind::UndefinedSite => "Undefined pb_type",
            NodeKind::UnusedBlock => "Unused complex block",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeKind {
    Contains,
    EquivalentSite,
}

#[derive(Debug, Clone)]
pub struct Node {
    pub label: String,
    pub kind: NodeKind,
    /// Center, in world coordinates.
    pub pos: Pos2,
    pub size: Vec2,
    pub column: usize,
    pub tile: Option<usize>,
    pub sub_tile: Option<usize>,
}

impl Node {
    pub fn rect(&self) -> Rect {
        Rect::from_center_size(self.pos, self.size)
    }
}

#[derive(Debug, Clone)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub label: String,
    pub kind: EdgeKind,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BuildOptions {
    pub show_sub_tiles: bool,
    pub show_unused_blocks: bool,
}

impl Default for BuildOptions {
    fn default() -> Self {
        Self {
            show_sub_tiles: true,
            show_unused_blocks: true,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

const NODE_H: f32 = 30.0;
const V_GAP: f32 = 14.0;
const H_GAP: f32 = 170.0;

fn node_width(label: &str) -> f32 {
    (label.chars().count() as f32 * 7.4 + 26.0).max(80.0)
}

impl Graph {
    fn add_node(&mut self, label: String, kind: NodeKind, column: usize) -> usize {
        self.nodes.push(Node {
            size: vec2(node_width(&label), NODE_H),
            label,
            kind,
            pos: Pos2::ZERO,
            column,
            tile: None,
            sub_tile: None,
        });
        self.nodes.len() - 1
    }

    pub fn build(arch: &Arch, opts: BuildOptions) -> Graph {
        let mut g = Graph::default();
        let site_col = if opts.show_sub_tiles { 2 } else { 1 };
        let mut site_nodes: HashMap<&str, usize> = HashMap::new();
        let check_defined = !arch.complex_blocks.is_empty();

        for (ti, t) in arch.tiles.iter().enumerate() {
            let label = if t.width > 1 || t.height > 1 {
                format!("{}  [{}x{}]", t.name, t.width, t.height)
            } else {
                t.name.clone()
            };
            let tn = g.add_node(label, NodeKind::Tile, 0);
            g.nodes[tn].tile = Some(ti);

            for (si, st) in t.sub_tiles.iter().enumerate() {
                let src = if opts.show_sub_tiles {
                    let mut label = st.name.clone();
                    if st.implicit {
                        label.push_str(" (implicit)");
                    }
                    if st.capacity != 1 {
                        label.push_str(&format!("  x{}", st.capacity));
                    }
                    let n = g.add_node(label, NodeKind::SubTile, 1);
                    g.nodes[n].tile = Some(ti);
                    g.nodes[n].sub_tile = Some(si);
                    g.edges.push(Edge {
                        from: tn,
                        to: n,
                        label: String::new(),
                        kind: EdgeKind::Contains,
                    });
                    n
                } else {
                    tn
                };

                for (pi, site) in st.sites.iter().enumerate() {
                    let sn = match site_nodes.get(site.pb_type.as_str()) {
                        Some(&n) => n,
                        None => {
                            let kind = if !check_defined || arch.is_defined(&site.pb_type) {
                                NodeKind::Site
                            } else {
                                NodeKind::UndefinedSite
                            };
                            let n = g.add_node(site.pb_type.clone(), kind, site_col);
                            site_nodes.insert(&site.pb_type, n);
                            n
                        }
                    };
                    let custom = if site.pin_mapping == "custom" { " custom" } else { "" };
                    let label = if opts.show_sub_tiles {
                        format!("#{}{custom}", pi + 1)
                    } else {
                        format!("{}#{}{custom}", st.name, pi + 1)
                    };
                    // Merge parallel edges (only possible when sub-tiles are collapsed).
                    if let Some(e) = g.edges.iter_mut().find(|e| e.from == src && e.to == sn) {
                        e.label.push_str(", ");
                        e.label.push_str(&label);
                    } else {
                        g.edges.push(Edge {
                            from: src,
                            to: sn,
                            label,
                            kind: EdgeKind::EquivalentSite,
                        });
                    }
                }
            }
        }

        if opts.show_unused_blocks {
            for cb in &arch.complex_blocks {
                if !site_nodes.contains_key(cb.as_str()) {
                    g.add_node(cb.clone(), NodeKind::UnusedBlock, site_col);
                }
            }
        }

        g.layout();
        g
    }

    /// Layered layout: columns by node kind, rows ordered by the barycenter
    /// heuristic to reduce edge crossings.
    pub fn layout(&mut self) {
        let ncols = self.nodes.iter().map(|n| n.column + 1).max().unwrap_or(0);
        let mut cols: Vec<Vec<usize>> = vec![Vec::new(); ncols];
        for (i, n) in self.nodes.iter().enumerate() {
            cols[n.column].push(i);
        }

        let mut preds: Vec<Vec<usize>> = vec![Vec::new(); self.nodes.len()];
        let mut succs: Vec<Vec<usize>> = vec![Vec::new(); self.nodes.len()];
        for e in &self.edges {
            succs[e.from].push(e.to);
            preds[e.to].push(e.from);
        }

        let mut rank = vec![0.0f32; self.nodes.len()];
        let set_ranks = |cols: &Vec<Vec<usize>>, rank: &mut Vec<f32>| {
            for col in cols {
                for (r, &n) in col.iter().enumerate() {
                    rank[n] = r as f32;
                }
            }
        };
        set_ranks(&cols, &mut rank);

        let reorder = |col: &mut Vec<usize>, nbrs: &Vec<Vec<usize>>, rank: &mut Vec<f32>| {
            let keyed: Vec<(f32, usize)> = col
                .iter()
                .map(|&n| {
                    let ns = &nbrs[n];
                    let key = if ns.is_empty() {
                        // No neighbours: keep near current slot, after connected nodes.
                        rank[n] + 1e6
                    } else {
                        ns.iter().map(|&m| rank[m]).sum::<f32>() / ns.len() as f32
                    };
                    (key, n)
                })
                .collect();
            let mut keyed = keyed;
            keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
            *col = keyed.into_iter().map(|(_, n)| n).collect();
            for (r, &n) in col.iter().enumerate() {
                rank[n] = r as f32;
            }
        };

        for _ in 0..6 {
            for c in 1..ncols {
                reorder(&mut cols[c], &preds, &mut rank);
            }
            for c in (0..ncols.saturating_sub(1)).rev() {
                reorder(&mut cols[c], &succs, &mut rank);
            }
        }

        let mut x = 0.0;
        for col in &cols {
            let w = col.iter().map(|&n| self.nodes[n].size.x).fold(0.0, f32::max);
            let total_h = col.len() as f32 * (NODE_H + V_GAP) - V_GAP;
            let mut y = -total_h / 2.0 + NODE_H / 2.0;
            for &n in col {
                self.nodes[n].pos = pos2(x + w / 2.0, y);
                y += NODE_H + V_GAP;
            }
            x += w + H_GAP;
        }
    }

    pub fn bounds(&self) -> Rect {
        self.nodes
            .iter()
            .map(Node::rect)
            .reduce(|a, b| a.union(b))
            .unwrap_or(Rect::from_center_size(Pos2::ZERO, vec2(100.0, 100.0)))
    }

    /// All nodes/edges reachable from `start` going forwards *and* backwards
    /// (i.e. everything that can host it and everything it can host).
    pub fn related(&self, start: usize) -> (HashSet<usize>, HashSet<usize>) {
        let mut nodes = HashSet::from([start]);
        let mut edges = HashSet::new();
        for forward in [true, false] {
            let mut q = VecDeque::from([start]);
            let mut seen = HashSet::from([start]);
            while let Some(n) = q.pop_front() {
                for (ei, e) in self.edges.iter().enumerate() {
                    let (a, b) = if forward { (e.from, e.to) } else { (e.to, e.from) };
                    if a == n {
                        edges.insert(ei);
                        nodes.insert(b);
                        if seen.insert(b) {
                            q.push_back(b);
                        }
                    }
                }
            }
        }
        (nodes, edges)
    }

    pub fn find_node(&self, kind: NodeKind, tile: Option<usize>, sub_tile: Option<usize>) -> Option<usize> {
        self.nodes
            .iter()
            .position(|n| n.kind == kind && n.tile == tile && n.sub_tile == sub_tile)
    }

    pub fn find_site(&self, pb_type: &str) -> Option<usize> {
        self.nodes.iter().position(|n| {
            matches!(n.kind, NodeKind::Site | NodeKind::UndefinedSite | NodeKind::UnusedBlock)
                && n.label == pb_type
        })
    }

    pub fn to_dot(&self) -> String {
        let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let mut out = String::from("digraph equivalent_sites {\n  rankdir=LR;\n  node [fontname=\"Helvetica\"];\n");
        for (i, n) in self.nodes.iter().enumerate() {
            let (shape, color) = match n.kind {
                NodeKind::Tile => ("box", "#5b8def"),
                NodeKind::SubTile => ("box", "#3fb5a3"),
                NodeKind::Site => ("ellipse", "#f0a040"),
                NodeKind::UndefinedSite => ("ellipse", "#e05555"),
                NodeKind::UnusedBlock => ("ellipse", "#999999"),
            };
            out += &format!(
                "  n{i} [label=\"{}\", shape={shape}, style=filled, fillcolor=\"{color}\"];\n",
                esc(&n.label)
            );
        }
        for e in &self.edges {
            let style = if e.kind == EdgeKind::Contains { ", style=dashed" } else { "" };
            out += &format!("  n{} -> n{} [label=\"{}\"{style}];\n", e.from, e.to, esc(&e.label));
        }
        out.push_str("}\n");
        out
    }
}
