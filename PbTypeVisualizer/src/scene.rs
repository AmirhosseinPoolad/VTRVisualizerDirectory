//! One "level" of a pb_type hierarchy as a schematic: the parent pb_type is a
//! frame with its ports on the edges, the children of the selected mode are
//! boxes inside it, interconnect blocks (complete/mux) are small symbols, and
//! every connection is routed orthogonally on a grid.
//!
//! Coordinates are integer grid cells; multiply by [`G`] for world units.

use crate::arch::{IcKind, PbType, PortKind, parse_ref};
use crate::router::{self, Cell, EAST, Grid};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// World units per grid cell.
pub const G: f32 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Owner {
    Parent,
    Node(usize),
}

#[derive(Debug, Clone)]
pub struct Pin {
    pub owner: Owner,
    pub label: String,
    pub clock: bool,
    /// Sinks receive signals (child inputs, parent outputs, interconnect
    /// inputs); sources drive them.
    pub sink: bool,
    /// Row offset from the owner's top (nodes only).
    off: i32,
    pub cell: Cell,
}

#[derive(Debug, Clone)]
pub enum NodeKind {
    Child {
        child: usize,
        lo: u32,
        hi: u32,
        primitive: bool,
        class: Option<String>,
    },
    Ic {
        kind: IcKind,
        ics: Vec<usize>,
    },
}

#[derive(Debug, Clone)]
pub struct SNode {
    pub kind: NodeKind,
    pub title: String,
    pub subtitle: String,
    pub left: Vec<usize>,
    pub right: Vec<usize>,
    port_pin: Vec<Option<usize>>,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub layer: usize,
}

impl SNode {
    pub fn stacked(&self) -> bool {
        matches!(self.kind, NodeKind::Child { lo, hi, .. } if hi > lo)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Net {
    pub source: usize,
    pub sinks: Vec<usize>,
    pub ics: Vec<usize>,
    pub clock: bool,
    /// Corner points of each routed branch.
    pub paths: Vec<Vec<Cell>>,
    pub junctions: Vec<Cell>,
    pub failed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Options {
    /// Children with `num_pb` up to this are drawn one box per instance;
    /// larger ones are drawn as a single stacked box.
    pub expand_cap: u32,
    /// Merge interconnect blocks that connect exactly the same pins.
    pub bundle: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Scene {
    pub title: String,
    pub nodes: Vec<SNode>,
    pub pins: Vec<Pin>,
    pub nets: Vec<Net>,
    pub parent_left: Vec<usize>,
    pub parent_right: Vec<usize>,
    /// Frame occupies cells x in 0..w, y in 0..h.
    pub w: i32,
    pub h: i32,
    pub ic_desc: Vec<String>,
    pub warnings: Vec<String>,
    pub route_ms: f64,
}

fn cells_for(px: f32) -> i32 {
    (px / G).ceil() as i32
}

impl Scene {
    fn add_pin(&mut self, owner: Owner, label: String, clock: bool, sink: bool) -> usize {
        self.pins.push(Pin {
            owner,
            label,
            clock,
            sink,
            off: 0,
            cell: (0, 0),
        });
        self.pins.len() - 1
    }

    fn add_child(&mut self, c: &PbType, child: usize, lo: u32, hi: u32) -> usize {
        let id = self.nodes.len();
        let title = if c.num_pb <= 1 {
            c.name.clone()
        } else if lo == hi {
            format!("{}[{lo}]", c.name)
        } else {
            format!("{}[{hi}:{lo}]", c.name)
        };
        let mut sub: Vec<String> = Vec::new();
        if hi > lo {
            sub.push(format!("×{}", hi - lo + 1));
        }
        if c.is_primitive() {
            if let Some(m) = &c.blif_model {
                sub.push(m.clone());
            }
            if let Some(cl) = &c.class {
                sub.push(cl.clone());
            }
        } else if c.modes.len() > 1 {
            sub.push(format!("{} modes", c.modes.len()));
        }
        let mut port_pin = vec![None; c.ports.len()];
        let (mut left, mut right) = (Vec::new(), Vec::new());
        for kind in [PortKind::Input, PortKind::Clock, PortKind::Output] {
            for (pi, p) in c.ports.iter().enumerate().filter(|(_, p)| p.kind == kind) {
                let sink = kind != PortKind::Output;
                let pin = self.add_pin(Owner::Node(id), p.label(), kind == PortKind::Clock, sink);
                port_pin[pi] = Some(pin);
                if sink { left.push(pin) } else { right.push(pin) }
            }
        }
        for (k, &p) in left.iter().enumerate() {
            self.pins[p].off = 3 + 2 * k as i32;
        }
        for (k, &p) in right.iter().enumerate() {
            self.pins[p].off = 3 + 2 * k as i32;
        }
        let maxc = |v: &Vec<usize>| v.iter().map(|&p| self.pins[p].label.chars().count()).max().unwrap_or(0);
        let px = ((maxc(&left) + maxc(&right)) as f32 * 6.2 + 30.0)
            .max(title.chars().count() as f32 * 7.8 + 18.0)
            .max(sub.join(" · ").chars().count() as f32 * 6.2 + 18.0);
        let n = left.len().max(right.len()) as i32;
        self.nodes.push(SNode {
            kind: NodeKind::Child {
                child,
                lo,
                hi,
                primitive: c.is_primitive(),
                class: c.class.clone(),
            },
            title,
            subtitle: sub.join(" · "),
            left,
            right,
            port_pin,
            x: 0,
            y: 0,
            w: cells_for(px).max(6),
            h: (2 * n + 3).max(5),
            layer: 0,
        });
        id
    }

    fn add_ic(&mut self, kind: IcKind, ic: usize, name: &str, ins: &[usize], outs: &[usize]) -> (usize, Vec<usize>, Vec<usize>) {
        let id = self.nodes.len();
        let left: Vec<usize> = ins.iter().map(|_| self.add_pin(Owner::Node(id), String::new(), false, true)).collect();
        let right: Vec<usize> = outs.iter().map(|_| self.add_pin(Owner::Node(id), String::new(), false, false)).collect();
        let n = left.len().max(right.len()) as i32;
        for (side, len) in [(&left, left.len() as i32), (&right, right.len() as i32)] {
            for (k, &p) in side.iter().enumerate() {
                self.pins[p].off = 1 + 2 * k as i32 + (n - len);
            }
        }
        self.nodes.push(SNode {
            kind: NodeKind::Ic { kind, ics: vec![ic] },
            title: name.to_string(),
            subtitle: String::new(),
            left: left.clone(),
            right: right.clone(),
            port_pin: Vec::new(),
            x: 0,
            y: 0,
            w: match kind {
                IcKind::Complete => 4,
                IcKind::Mux => 3,
                IcKind::Direct => 2,
            },
            h: (2 * n).max(2),
            layer: 0,
        });
        (id, left, right)
    }

    /// Display name of a pin, e.g. `fle[3].in[5:0]`.
    pub fn pin_name(&self, pin: usize) -> String {
        let p = &self.pins[pin];
        match p.owner {
            Owner::Parent => format!("{}.{}", self.title, p.label),
            Owner::Node(n) => {
                let node = &self.nodes[n];
                match node.kind {
                    NodeKind::Child { .. } => format!("{}.{}", node.title, p.label),
                    NodeKind::Ic { kind, .. } => {
                        let side = if p.sink { "in" } else { "out" };
                        format!("{} '{}' ({side})", kind.name(), node.title)
                    }
                }
            }
        }
    }

    /// Build, lay out and route one level. Setting `cancel` stops routing
    /// early (the result is then incomplete and should be discarded).
    pub fn build(pb: &PbType, mode_idx: Option<usize>, opts: Options, cancel: &AtomicBool) -> Scene {
        let mut s = Scene {
            title: pb.name.clone(),
            ..Default::default()
        };

        // Parent ports: inputs + clocks on the left edge, outputs on the right.
        let mut parent_port_pin = vec![0usize; pb.ports.len()];
        for kind in [PortKind::Input, PortKind::Clock, PortKind::Output] {
            for (pi, p) in pb.ports.iter().enumerate().filter(|(_, p)| p.kind == kind) {
                let sink = kind == PortKind::Output;
                let id = s.add_pin(Owner::Parent, p.label(), kind == PortKind::Clock, sink);
                parent_port_pin[pi] = id;
                if sink { s.parent_right.push(id) } else { s.parent_left.push(id) }
            }
        }

        let mode = mode_idx.and_then(|m| pb.modes.get(m));
        let Some(mode) = mode else {
            s.layout_and_route(cancel);
            return s;
        };

        // Children (one box per instance, or a stacked box).
        let mut inst_node: Vec<Vec<usize>> = Vec::new();
        for (ci, c) in mode.children.iter().enumerate() {
            let n = c.num_pb.max(1);
            if n <= opts.expand_cap {
                inst_node.push((0..n).map(|i| s.add_child(c, ci, i, i)).collect());
            } else {
                let id = s.add_child(c, ci, 0, n - 1);
                inst_node.push(vec![id; n as usize]);
            }
        }

        let resolve = |s: &Scene, tok: &str, want_source: bool, warnings: &mut Vec<String>| -> Vec<usize> {
            let r = match parse_ref(tok) {
                Ok(r) => r,
                Err(e) => {
                    warnings.push(e);
                    return Vec::new();
                }
            };
            let role = if want_source { "input" } else { "output" };
            if r.block == pb.name {
                let Some(pi) = pb.ports.iter().position(|p| p.name == r.port) else {
                    warnings.push(format!("'{tok}': {} has no port '{}'", pb.name, r.port));
                    return Vec::new();
                };
                let is_out = pb.ports[pi].kind == PortKind::Output;
                if want_source == is_out {
                    warnings.push(format!("'{tok}' is used as an interconnect {role} but has the wrong direction"));
                    return Vec::new();
                }
                return vec![parent_port_pin[pi]];
            }
            let Some(ci) = mode.children.iter().position(|c| c.name == r.block) else {
                warnings.push(format!("'{tok}': no child pb_type '{}' in mode '{}'", r.block, mode.name));
                return Vec::new();
            };
            let c = &mode.children[ci];
            let Some(pi) = c.ports.iter().position(|p| p.name == r.port) else {
                warnings.push(format!("'{tok}': {} has no port '{}'", c.name, r.port));
                return Vec::new();
            };
            let is_out = c.ports[pi].kind == PortKind::Output;
            if want_source != is_out {
                warnings.push(format!("'{tok}' is used as an interconnect {role} but has the wrong direction"));
                return Vec::new();
            }
            let n = c.num_pb.max(1);
            let (lo, mut hi) = r.instances.unwrap_or((0, n - 1));
            if hi >= n {
                warnings.push(format!("'{tok}': instance index out of range (num_pb={n})"));
                hi = n - 1;
            }
            let mut out = Vec::new();
            for i in lo..=hi {
                let node = inst_node[ci][i as usize];
                if let Some(p) = s.nodes[node].port_pin[pi] {
                    if !out.contains(&p) {
                        out.push(p);
                    }
                }
            }
            out
        };

        // Interconnect -> edges (src pin, dst pin, interconnect index).
        let mut edges: Vec<(usize, usize, usize)> = Vec::new();
        type PinMap = Vec<(usize, usize)>;
        let mut bundles: HashMap<(IcKind, Vec<usize>, Vec<usize>), (usize, PinMap, PinMap)> = HashMap::new();
        let mut warnings = Vec::new();
        for (ii, ic) in mode.interconnect.iter().enumerate() {
            s.ic_desc.push(format!(
                "{} '{}': {} → {}",
                ic.kind.name(),
                ic.name,
                ic.inputs.join(" "),
                ic.outputs.join(" ")
            ));
            let ins: Vec<Vec<usize>> = ic.inputs.iter().map(|t| resolve(&s, t, true, &mut warnings)).collect();
            let outs: Vec<Vec<usize>> = ic.outputs.iter().map(|t| resolve(&s, t, false, &mut warnings)).collect();

            // A direct is just wiring: draw it as wires, never as a block.
            // Equal pin counts connect pairwise (bit-slice order), otherwise
            // every source is wired to every sink (bus split / merge).
            if ic.kind == IcKind::Direct {
                let (a, b) = (ins.concat(), outs.concat());
                if a.len() == b.len() {
                    edges.extend(a.iter().zip(&b).map(|(&x, &y)| (x, y, ii)));
                } else {
                    for &x in &a {
                        edges.extend(b.iter().map(|&y| (x, y, ii)));
                    }
                }
                continue;
            }

            let mut flat_in: Vec<usize> = Vec::new();
            for p in ins.concat() {
                if !flat_in.contains(&p) {
                    flat_in.push(p);
                }
            }
            let mut flat_out: Vec<usize> = Vec::new();
            for p in outs.concat() {
                if !flat_out.contains(&p) {
                    flat_out.push(p);
                }
            }
            if flat_in.is_empty() && flat_out.is_empty() {
                continue;
            }
            let mut key_in = flat_in.clone();
            key_in.sort_unstable();
            let mut key_out = flat_out.clone();
            key_out.sort_unstable();
            let key = (ic.kind, key_in, key_out);

            let (node, lmap, rmap) = match bundles.get(&key) {
                Some(b) if opts.bundle => b.clone(),
                _ => {
                    let (node, lp, rp) = s.add_ic(ic.kind, ii, &ic.name, &flat_in, &flat_out);
                    // Node pin k belongs to flat_in[k] / flat_out[k].
                    let lmap: Vec<(usize, usize)> = flat_in.iter().copied().zip(lp).collect();
                    let rmap: Vec<(usize, usize)> = flat_out.iter().copied().zip(rp).collect();
                    bundles.insert(key, (node, lmap.clone(), rmap.clone()));
                    (node, lmap, rmap)
                }
            };
            if let NodeKind::Ic { ics, .. } = &mut s.nodes[node].kind {
                if !ics.contains(&ii) {
                    ics.push(ii);
                }
            }
            // A bundled interconnect has the same pin set, so map by value.
            for &(src, lp) in &lmap {
                edges.push((src, lp, ii));
            }
            for &(dst, rp) in &rmap {
                edges.push((rp, dst, ii));
            }
        }
        s.warnings = warnings;

        // Group edges into nets by source pin.
        let mut by_src: HashMap<usize, usize> = HashMap::new();
        for (src, dst, ii) in edges {
            let ni = *by_src.entry(src).or_insert_with(|| {
                s.nets.push(Net {
                    source: src,
                    ..Default::default()
                });
                s.nets.len() - 1
            });
            let net = &mut s.nets[ni];
            if !net.sinks.contains(&dst) {
                net.sinks.push(dst);
            }
            if !net.ics.contains(&ii) {
                net.ics.push(ii);
            }
        }
        for ni in 0..s.nets.len() {
            let clock = s.pins[s.nets[ni].source].clock || s.nets[ni].sinks.iter().any(|&p| s.pins[p].clock);
            s.nets[ni].clock = clock;
        }

        s.layout_and_route(cancel);
        s
    }
}

impl Scene {
    fn layout_and_route(&mut self, cancel: &AtomicBool) {
        let n = self.nodes.len();

        // ---- connectivity between owners
        let mut preds: Vec<Vec<Owner>> = vec![Vec::new(); n];
        let mut succs: Vec<Vec<Owner>> = vec![Vec::new(); n];
        let mut succ_nodes: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut parent_fed: Vec<bool> = vec![false; n];
        let mut drivers: HashMap<usize, Vec<usize>> = HashMap::new();
        let child_info: Vec<Option<(usize, u32)>> = self
            .nodes
            .iter()
            .map(|nd| match nd.kind {
                NodeKind::Child { child, lo, .. } => Some((child, lo)),
                NodeKind::Ic { .. } => None,
            })
            .collect();
        let child_of = |v: usize| child_info[v];
        let same_child = |u: usize, v: usize| matches!((child_of(u), child_of(v)), (Some(a), Some(b)) if a.0 == b.0);
        for net in &self.nets {
            let so = self.pins[net.source].owner;
            for &sk in &net.sinks {
                drivers.entry(sk).or_default().push(net.source);
                let to = self.pins[sk].owner;
                if let Owner::Node(v) = to {
                    preds[v].push(so);
                    if so == Owner::Parent {
                        parent_fed[v] = true;
                    }
                }
                if let Owner::Node(u) = so {
                    succs[u].push(to);
                    if let Owner::Node(v) = to {
                        // Links between instances of the same child (carry
                        // chains) do not order columns: siblings stack.
                        if u != v && !same_child(u, v) && !succ_nodes[u].contains(&v) {
                            succ_nodes[u].push(v);
                        }
                    }
                }
            }
        }

        // ---- break cycles and assign layers by longest path.
        // Blocks fed most directly by the parent's inputs (e.g. an input
        // crossbar) go first, so feedback such as child.out -> crossbar ->
        // child.in is cut at the child's output.
        let parent_share = |v: usize| -> f32 {
            let left = &self.nodes[v].left;
            if left.is_empty() {
                return 0.0;
            }
            let fed = left
                .iter()
                .filter(|p| drivers.get(p).is_some_and(|ds| ds.iter().any(|&d| self.pins[d].owner == Owner::Parent)))
                .count();
            fed as f32 / left.len() as f32
        };
        // Instances of the same child form one group that is layered as a
        // unit, so they always share a column.
        let mut group = vec![0usize; n];
        let mut gid: HashMap<(bool, usize), usize> = HashMap::new();
        for v in 0..n {
            let key = match child_of(v) {
                Some((c, _)) => (true, c),
                None => (false, v),
            };
            let next = gid.len();
            group[v] = *gid.entry(key).or_insert(next);
        }
        let ng = gid.len();
        let mut gsucc: Vec<Vec<usize>> = vec![Vec::new(); ng];
        // Cycle-breaking preference: interconnect blocks first (in VTR a
        // feedback loop is almost always child.out -> crossbar -> child.in),
        // then blocks fed by the parent, then by share of parent-fed pins.
        let mut gpref: Vec<(bool, bool, f32)> = vec![(false, false, 0.0); ng];
        for v in 0..n {
            let g = group[v];
            let p = (child_of(v).is_none(), parent_fed[v], parent_share(v));
            if p.partial_cmp(&gpref[g]) == Some(std::cmp::Ordering::Greater) {
                gpref[g] = p;
            }
            for &w in &succ_nodes[v] {
                let h = group[w];
                if h != g && !gsucc[g].contains(&h) {
                    gsucc[g].push(h);
                }
            }
        }
        let order = feedback_order(&gsucc, |g| gpref[g]);
        let mut rank = vec![0usize; ng];
        for (i, &g) in order.iter().enumerate() {
            rank[g] = i;
        }
        let dag: Vec<Vec<usize>> = (0..ng)
            .map(|u| gsucc[u].iter().copied().filter(|&v| rank[v] > rank[u]).collect())
            .collect();
        let mut glayer = vec![0usize; ng];
        let mut has_pred = vec![false; ng];
        for &u in &order {
            for &v in &dag[u] {
                glayer[v] = glayer[v].max(glayer[u] + 1);
                has_pred[v] = true;
            }
        }
        // Pull pred-less groups right next to their earliest successor.
        for &u in order.iter().rev() {
            if !has_pred[u] && !dag[u].is_empty() {
                let m = dag[u].iter().map(|&v| glayer[v]).min().unwrap();
                glayer[u] = m.saturating_sub(1).max(glayer[u]);
            }
        }
        let layer: Vec<usize> = (0..n).map(|v| glayer[group[v]]).collect();
        let ncols = layer.iter().map(|&l| l + 1).max().unwrap_or(0);
        for (i, node) in self.nodes.iter_mut().enumerate() {
            node.layer = layer[i];
        }
        let mut cols: Vec<Vec<usize>> = vec![Vec::new(); ncols];
        for i in 0..n {
            cols[layer[i]].push(i);
        }

        // ---- order within columns (barycenter on normalised positions)
        let norm = |k: usize, len: usize| (k as f32 + 0.5) / len.max(1) as f32;
        let mut pos = vec![0.0f32; n];
        for col in &cols {
            for (k, &v) in col.iter().enumerate() {
                pos[v] = norm(k, col.len());
            }
        }
        let parent_left_pos: HashMap<usize, f32> = self
            .parent_left
            .iter()
            .enumerate()
            .map(|(k, &p)| (p, norm(k, self.parent_left.len())))
            .collect();
        let parent_right_pos: HashMap<usize, f32> = self
            .parent_right
            .iter()
            .enumerate()
            .map(|(k, &p)| (p, norm(k, self.parent_right.len())))
            .collect();
        // Per-node neighbour positions need pin-level info for the parent.
        let mut pred_parent: Vec<Vec<f32>> = vec![Vec::new(); n];
        let mut succ_parent: Vec<Vec<f32>> = vec![Vec::new(); n];
        for net in &self.nets {
            if let Some(&pp) = parent_left_pos.get(&net.source) {
                for &sk in &net.sinks {
                    if let Owner::Node(v) = self.pins[sk].owner {
                        pred_parent[v].push(pp);
                    }
                }
            }
            if let Owner::Node(u) = self.pins[net.source].owner {
                for &sk in &net.sinks {
                    if let Some(&pp) = parent_right_pos.get(&sk) {
                        succ_parent[u].push(pp);
                    }
                }
            }
        }
        for iter in 0..6 {
            let forward = iter % 2 == 0;
            let order: Vec<usize> = if forward { (0..ncols).collect() } else { (0..ncols).rev().collect() };
            for k in order {
                let mut keyed: Vec<(f32, usize)> = cols[k]
                    .iter()
                    .map(|&v| {
                        let mut acc: Vec<f32> = Vec::new();
                        if forward {
                            acc.extend(&pred_parent[v]);
                            for o in &preds[v] {
                                if let Owner::Node(u) = *o {
                                    if layer[u] < k {
                                        acc.push(pos[u]);
                                    }
                                }
                            }
                        } else {
                            acc.extend(&succ_parent[v]);
                            for o in &succs[v] {
                                if let Owner::Node(w) = *o {
                                    if layer[w] > k {
                                        acc.push(pos[w]);
                                    }
                                }
                            }
                        }
                        let key = if acc.is_empty() { pos[v] } else { acc.iter().sum::<f32>() / acc.len() as f32 };
                        (key, v)
                    })
                    .collect();
                keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
                let mut col: Vec<usize> = keyed.into_iter().map(|(_, v)| v).collect();
                // Keep instances of the same child in index order.
                let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
                for (slot, &v) in col.iter().enumerate() {
                    if let Some((c, _)) = child_of(v) {
                        groups.entry(c).or_default().push(slot);
                    }
                }
                for slots in groups.values() {
                    let mut members: Vec<usize> = slots.iter().map(|&s| col[s]).collect();
                    members.sort_by_key(|&v| child_of(v).map(|c| c.1));
                    for (&s, v) in slots.iter().zip(members) {
                        col[s] = v;
                    }
                }
                cols[k] = col;
                let len = cols[k].len();
                for (i, &v) in cols[k].iter().enumerate() {
                    pos[v] = norm(i, len);
                }
            }
        }

        // ---- channel sizing from how many nets need each gap / column
        let col_of = |o: Owner, sink: bool| -> i64 {
            match o {
                Owner::Parent => {
                    if sink { ncols as i64 } else { -1 }
                }
                Owner::Node(v) => layer[v] as i64,
            }
        };
        let mut gap_tracks = vec![0i32; ncols + 1];
        let mut pass = vec![0i32; ncols];
        let mut back = 0i32;
        for net in &self.nets {
            let cs = col_of(self.pins[net.source].owner, false);
            let mut gaps = vec![false; ncols + 1];
            let mut passed = vec![false; ncols];
            let mut is_back = false;
            for &sk in &net.sinks {
                let ct = col_of(self.pins[sk].owner, true);
                if ct > cs {
                    for g in (cs + 1)..=ct {
                        gaps[g as usize] = true;
                    }
                    for k in (cs + 1)..ct {
                        passed[k as usize] = true;
                    }
                } else {
                    gaps[(cs + 1) as usize] = true;
                    gaps[ct.max(0) as usize] = true;
                    is_back = true;
                }
            }
            back += is_back as i32;
            for (g, &b) in gaps.iter().enumerate() {
                gap_tracks[g] += b as i32;
            }
            for (k, &b) in passed.iter().enumerate() {
                pass[k] += b as i32;
            }
        }
        let gap_w: Vec<i32> = gap_tracks.iter().map(|&t| (t + 4).max(5)).collect();
        let vgap: Vec<i32> = (0..ncols)
            .map(|k| 3 + (pass[k] + cols[k].len() as i32) / (cols[k].len() as i32 + 1))
            .collect();
        let margin = 3 + (back + 1) / 2;

        // ---- x placement
        let mut cursor = 0;
        for k in 0..ncols {
            cursor += gap_w[k];
            let cw = cols[k].iter().map(|&v| self.nodes[v].w).max().unwrap_or(0);
            for &v in &cols[k] {
                self.nodes[v].x = cursor + (cw - self.nodes[v].w) / 2;
            }
            cursor += cw;
        }
        cursor += gap_w[ncols];
        self.w = cursor + 1;

        // ---- y placement, aligning each box with its first driver
        let mut placed = vec![false; self.pins.len()];
        for (k, &p) in self.parent_left.iter().enumerate() {
            self.pins[p].cell = (0, margin + 2 + 2 * k as i32);
            placed[p] = true;
        }
        for col in &cols {
            let mut min_top = margin;
            for &v in col {
                let mut desired = None;
                for &lp in &self.nodes[v].left {
                    if let Some(d) = drivers.get(&lp).and_then(|ds| ds.iter().find(|&&d| placed[d])) {
                        desired = Some(self.pins[*d].cell.1 - self.pins[lp].off);
                        break;
                    }
                }
                let top = desired.map_or(min_top, |d| d.max(min_top));
                let node = &mut self.nodes[v];
                node.y = top;
                min_top = top + node.h + vgap[node.layer];
                let (x0, x1, y0) = (node.x, node.x + node.w, node.y);
                for &p in &node.left {
                    self.pins[p].cell = (x0, y0 + self.pins[p].off);
                    placed[p] = true;
                }
                for &p in &node.right {
                    self.pins[p].cell = (x1, y0 + self.pins[p].off);
                    placed[p] = true;
                }
            }
        }
        let mut min_y = margin + 2;
        for &p in &self.parent_right {
            let desired = drivers
                .get(&p)
                .and_then(|ds| ds.iter().find(|&&d| placed[d]))
                .map(|&d| self.pins[d].cell.1);
            let y = desired.map_or(min_y, |d| d.max(min_y));
            self.pins[p].cell = (self.w - 1, y);
            min_y = y + 2;
        }
        let bottom = self
            .nodes
            .iter()
            .map(|n| n.y + n.h)
            .chain(self.pins.iter().filter(|p| p.owner == Owner::Parent).map(|p| p.cell.1))
            .max()
            .unwrap_or(margin + 2);
        self.h = bottom + margin + 1;

        self.route(cancel);
    }

    fn route(&mut self, cancel: &AtomicBool) {
        let t0 = Instant::now();
        let mut grid = Grid::new(self.w, self.h);
        grid.block_rect(0, 0, self.w - 1, 0, false);
        grid.block_rect(0, self.h - 1, self.w - 1, self.h - 1, false);
        grid.block_rect(0, 0, 0, self.h - 1, false);
        grid.block_rect(self.w - 1, 0, self.w - 1, self.h - 1, false);
        for n in &self.nodes {
            grid.block_rect(n.x, n.y, n.x + n.w, n.y + n.h, true);
        }

        let dist = |a: Cell, b: Cell| (a.0 - b.0).abs() + (a.1 - b.1).abs();
        let mut order: Vec<usize> = (0..self.nets.len()).collect();
        let key = |s: &Scene, ni: usize| {
            let net = &s.nets[ni];
            let src = s.pins[net.source].cell;
            let back = net.sinks.iter().any(|&k| s.pins[k].cell.0 <= src.0);
            let span = net.sinks.iter().map(|&k| dist(src, s.pins[k].cell)).max().unwrap_or(0);
            (back, net.clock, span)
        };
        order.sort_by_key(|&ni| key(self, ni));

        for ni in order {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let src = self.pins[self.nets[ni].source].cell;
            let mut sinks: Vec<Cell> = self.nets[ni].sinks.iter().map(|&k| self.pins[k].cell).collect();
            sinks.sort_by_key(|&c| dist(src, c));
            let mut tree: Vec<Cell> = Vec::new();
            let mut tree_set: HashSet<Cell> = HashSet::new();
            let (mut paths, mut junctions, mut failed) = (Vec::new(), Vec::new(), false);
            for sink in sinks {
                let mut starts: Vec<(Cell, Option<u8>)> = vec![(src, Some(EAST))];
                starts.extend(
                    tree.iter()
                        .filter(|&&c| grid.free_of_others(c, ni as i32))
                        .map(|&c| (c, None)),
                );
                match grid.route(ni as i32, &starts, sink) {
                    Some(p) => {
                        grid.commit(ni as i32, &p);
                        if p[0] != src {
                            junctions.push(p[0]);
                        }
                        for &c in &p[..p.len() - 1] {
                            if c != src && tree_set.insert(c) {
                                tree.push(c);
                            }
                        }
                        paths.push(router::corners(&p));
                    }
                    None => {
                        failed = true;
                        let mx = (src.0 + sink.0) / 2;
                        paths.push(vec![src, (mx, src.1), (mx, sink.1), sink]);
                    }
                }
            }
            let net = &mut self.nets[ni];
            net.paths = paths;
            net.junctions = junctions;
            net.failed = failed;
        }
        self.route_ms = t0.elapsed().as_secs_f64() * 1000.0;
    }
}

/// Eades–Lin–Smyth greedy feedback-arc-set ordering: a linear order of the
/// nodes such that few edges point backwards. Ties are broken by `pref`
/// (higher goes earlier).
fn feedback_order<P: PartialOrd>(succ: &[Vec<usize>], pref: impl Fn(usize) -> P) -> Vec<usize> {
    let n = succ.len();
    let mut pred: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (u, vs) in succ.iter().enumerate() {
        for &v in vs {
            pred[v].push(u);
        }
    }
    let mut alive = vec![true; n];
    let deg = |list: &Vec<usize>, alive: &[bool]| list.iter().filter(|&&x| alive[x]).count() as i64;
    let (mut head, mut tail) = (Vec::new(), Vec::new());
    let mut left = n;
    while left > 0 {
        let mut changed = true;
        while changed {
            changed = false;
            for v in 0..n {
                if alive[v] && deg(&succ[v], &alive) == 0 && deg(&pred[v], &alive) > 0 {
                    alive[v] = false;
                    left -= 1;
                    tail.push(v);
                    changed = true;
                }
            }
            for v in 0..n {
                if alive[v] && deg(&pred[v], &alive) == 0 {
                    alive[v] = false;
                    left -= 1;
                    head.push(v);
                    changed = true;
                }
            }
        }
        if left == 0 {
            break;
        }
        let best = (0..n)
            .filter(|&v| alive[v])
            .max_by(|&a, &b| {
                let ka = deg(&succ[a], &alive) - deg(&pred[a], &alive);
                let kb = deg(&succ[b], &alive) - deg(&pred[b], &alive);
                ka.cmp(&kb)
                    .then(pref(a).partial_cmp(&pref(b)).unwrap_or(std::cmp::Ordering::Equal))
                    .then(b.cmp(&a))
            })
            .unwrap();
        alive[best] = false;
        left -= 1;
        head.push(best);
    }
    head.extend(tail.into_iter().rev());
    head
}
