use crate::arch::{self, Arch};
use crate::bg::{self, Task};
use crate::graph::{BuildOptions, EdgeKind, Graph, NodeKind};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Key, Pos2, Rect, Sense, Shape, Stroke, StrokeKind,
    Vec2, epaint::CubicBezierShape, pos2, vec2,
};
use std::collections::HashSet;
use std::path::PathBuf;

pub struct VizApp {
    path: Option<PathBuf>,
    arch: Option<Arch>,
    graph: Graph,
    error: Option<String>,
    opts: BuildOptions,
    show_edge_labels: bool,
    offset: Vec2,
    zoom: f32,
    fit_pending: bool,
    selected: Option<usize>,
    drag_node: Option<usize>,
    search: String,
    status: String,
    /// Background work: an open-file dialog, a file being parsed, a save.
    dialog: Option<Task<Option<PathBuf>>>,
    loading: Option<(PathBuf, Task<Result<(Arch, Graph), String>>)>,
    saving: Option<Task<Option<String>>>,
}

fn node_color(kind: NodeKind) -> Color32 {
    match kind {
        NodeKind::Tile => Color32::from_rgb(70, 120, 220),
        NodeKind::SubTile => Color32::from_rgb(40, 160, 140),
        NodeKind::Site => Color32::from_rgb(225, 140, 40),
        NodeKind::UndefinedSite => Color32::from_rgb(210, 60, 60),
        NodeKind::UnusedBlock => Color32::from_rgb(120, 120, 120),
    }
}

impl VizApp {
    pub fn new(ctx: &egui::Context, path: Option<PathBuf>) -> Self {
        let mut app = Self {
            path: None,
            arch: None,
            graph: Graph::default(),
            error: None,
            opts: BuildOptions::default(),
            show_edge_labels: true,
            offset: Vec2::ZERO,
            zoom: 1.0,
            fit_pending: true,
            selected: None,
            drag_node: None,
            search: String::new(),
            status: String::new(),
            dialog: None,
            loading: None,
            saving: None,
        };
        if let Some(p) = path {
            app.load(ctx, p);
        }
        app
    }

    /// Parse the file (and lay out its graph) on a background thread.
    fn load(&mut self, ctx: &egui::Context, path: PathBuf) {
        let opts = self.opts;
        let p = path.clone();
        self.loading = Some((
            path,
            Task::spawn(ctx, move || {
                let arch = arch::parse_file(&p)?;
                let graph = Graph::build(&arch, opts);
                Ok((arch, graph))
            }),
        ));
    }

    fn busy(&self) -> bool {
        self.dialog.is_some() || self.loading.is_some()
    }

    /// Collect the results of finished background tasks.
    fn poll_tasks(&mut self, ctx: &egui::Context) {
        if let Some(r) = self.dialog.as_ref().and_then(Task::poll) {
            self.dialog = None;
            match r {
                Ok(Some(p)) => self.load(ctx, p),
                Ok(None) => {}
                Err(e) => self.error = Some(e),
            }
        }
        if let Some(r) = self.loading.as_ref().and_then(|(_, t)| t.poll()) {
            let (path, _) = self.loading.take().unwrap();
            match r.and_then(|x| x) {
                Ok((arch, graph)) => {
                    self.arch = Some(arch);
                    self.graph = graph;
                    self.path = Some(path);
                    self.error = None;
                    self.selected = None;
                    self.drag_node = None;
                    self.fit_pending = true;
                }
                Err(e) => self.error = Some(e),
            }
        }
        if let Some(r) = self.saving.as_ref().and_then(Task::poll) {
            self.saving = None;
            match r {
                Ok(Some(msg)) => self.status = msg,
                Ok(None) => {}
                Err(e) => self.status = e,
            }
        }
    }

    fn rebuild(&mut self) {
        if let Some(a) = &self.arch {
            self.graph = Graph::build(a, self.opts);
            self.selected = None;
            self.drag_node = None;
            self.fit_pending = true;
        }
    }

    fn open_dialog(&mut self, ctx: &egui::Context) {
        if self.busy() {
            return;
        }
        let mut dlg = rfd::AsyncFileDialog::new()
            .add_filter("VTR architecture", &["xml"])
            .add_filter("All files", &["*"]);
        if let Some(dir) = self.path.as_ref().and_then(|p| p.parent()) {
            dlg = dlg.set_directory(dir);
        }
        self.dialog = Some(bg::pick_file(ctx, dlg));
    }

    fn export_dot(&mut self, ctx: &egui::Context) {
        if self.saving.is_some() {
            return;
        }
        let stem = self
            .path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| format!("{}_equivalent_sites.dot", s.to_string_lossy()))
            .unwrap_or_else(|| "equivalent_sites.dot".into());
        let dlg = rfd::AsyncFileDialog::new()
            .add_filter("Graphviz", &["dot", "gv"])
            .set_file_name(stem);
        self.saving = Some(bg::save_file(ctx, dlg, self.graph.to_dot()));
    }

    fn to_screen(&self, rect: Rect, p: Pos2) -> Pos2 {
        rect.center() + self.offset + p.to_vec2() * self.zoom
    }

    fn to_world(&self, rect: Rect, p: Pos2) -> Pos2 {
        ((p - rect.center() - self.offset) / self.zoom).to_pos2()
    }

    fn fit(&mut self, rect: Rect) {
        let b = self.graph.bounds().expand(40.0);
        self.zoom = (rect.width() / b.width())
            .min(rect.height() / b.height())
            .clamp(0.05, 1.5);
        self.offset = -b.center().to_vec2() * self.zoom;
    }

    fn focus_node(&mut self, n: usize) {
        self.selected = Some(n);
        self.offset = -self.graph.nodes[n].pos.to_vec2() * self.zoom;
    }

    fn hit_test(&self, rect: Rect, p: Pos2) -> Option<usize> {
        let w = self.to_world(rect, p);
        self.graph.nodes.iter().rposition(|n| n.rect().contains(w))
    }

    // ---------------------------------------------------------------- panels

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            let busy = self.busy();
            if ui.add_enabled(!busy, egui::Button::new("📂 Open…")).clicked() {
                self.open_dialog(ui.ctx());
            }
            if ui
                .add_enabled(self.path.is_some() && !busy, egui::Button::new("⟳ Reload"))
                .clicked()
            {
                if let Some(p) = self.path.clone() {
                    self.load(ui.ctx(), p);
                }
            }
            ui.separator();
            let before = self.opts;
            ui.checkbox(&mut self.opts.show_sub_tiles, "Sub-tiles");
            ui.checkbox(&mut self.opts.show_unused_blocks, "Unused complex blocks");
            ui.checkbox(&mut self.show_edge_labels, "Edge labels");
            if before != self.opts {
                self.rebuild();
            }
            ui.separator();
            if ui.button("Re-layout").clicked() {
                self.graph.layout();
                self.fit_pending = true;
            }
            if ui.button("Fit (F)").clicked() {
                self.fit_pending = true;
            }
            if ui
                .add_enabled(!self.graph.nodes.is_empty() && self.saving.is_none(), egui::Button::new("Export DOT…"))
                .clicked()
            {
                self.export_dot(ui.ctx());
            }
            ui.separator();
            ui.label("🔍");
            ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("search nodes").desired_width(160.0));
        });
    }

    fn side_panel(&mut self, ui: &mut egui::Ui) {
        let Some(arch) = &self.arch else {
            ui.label("No architecture loaded.");
            ui.label("Use Open…, drop an XML file on the window, or pass a path on the command line.");
            return;
        };
        let mut focus: Option<usize> = None;

        if let Some(p) = &self.path {
            ui.label(egui::RichText::new(p.file_name().unwrap_or_default().to_string_lossy()).strong())
                .on_hover_text(p.display().to_string());
        }
        let n_sites: HashSet<&str> = arch
            .tiles
            .iter()
            .flat_map(|t| t.sub_tiles.iter())
            .flat_map(|s| s.sites.iter().map(|x| x.pb_type.as_str()))
            .collect();
        ui.label(format!(
            "{} tiles · {} sub-tiles · {} distinct sites · {} complex blocks",
            arch.tiles.len(),
            arch.sub_tile_count(),
            n_sites.len(),
            arch.complex_blocks.len()
        ));
        if !arch.warnings.is_empty() {
            egui::CollapsingHeader::new(
                egui::RichText::new(format!("⚠ {} warnings", arch.warnings.len()))
                    .color(Color32::from_rgb(230, 170, 60)),
            )
            .show(ui, |ui| {
                for w in &arch.warnings {
                    ui.label(w);
                }
            });
        }
        ui.separator();

        // Legend
        ui.horizontal_wrapped(|ui| {
            for k in [
                NodeKind::Tile,
                NodeKind::SubTile,
                NodeKind::Site,
                NodeKind::UndefinedSite,
                NodeKind::UnusedBlock,
            ] {
                ui.label(egui::RichText::new("■").color(node_color(k)));
                ui.label(k.name());
            }
        });
        ui.separator();

        egui::ScrollArea::vertical().show(ui, |ui| {
            // Selection details
            if let Some(sel) = self.selected {
                let n = &self.graph.nodes[sel];
                ui.heading(&n.label);
                ui.label(egui::RichText::new(n.kind.name()).color(node_color(n.kind)));
                match n.kind {
                    NodeKind::Tile => {
                        let t = &arch.tiles[n.tile.unwrap()];
                        ui.label(format!("Size: {} x {}", t.width, t.height));
                        for (si, st) in t.sub_tiles.iter().enumerate() {
                            ui.collapsing(format!("{}  (capacity {})", st.name, st.capacity), |ui| {
                                for (pi, s) in st.sites.iter().enumerate() {
                                    if ui
                                        .link(format!("#{} {} [{}]", pi + 1, s.pb_type, s.pin_mapping))
                                        .clicked()
                                    {
                                        focus = self.graph.find_site(&s.pb_type);
                                    }
                                }
                            })
                            .header_response
                            .on_hover_text(format!("sub-tile index {si}"));
                        }
                    }
                    NodeKind::SubTile => {
                        let t = &arch.tiles[n.tile.unwrap()];
                        let st = &t.sub_tiles[n.sub_tile.unwrap()];
                        ui.label(format!("In tile: {}", t.name));
                        ui.label(format!("Capacity: {}", st.capacity));
                        if st.implicit {
                            ui.label("Implicit (tile has no <sub_tile>)");
                        }
                        ui.label("Equivalent sites (priority order):");
                        for (pi, s) in st.sites.iter().enumerate() {
                            ui.collapsing(format!("#{} {} [{}]", pi + 1, s.pb_type, s.pin_mapping), |ui| {
                                if ui.link("Go to site").clicked() {
                                    focus = self.graph.find_site(&s.pb_type);
                                }
                                if s.directs.is_empty() {
                                    ui.label("Direct pin mapping (pins mapped in order).");
                                } else {
                                    egui::Grid::new(("directs", sel, pi)).striped(true).show(ui, |ui| {
                                        for d in &s.directs {
                                            ui.monospace(&d.from);
                                            ui.label("→");
                                            ui.monospace(&d.to);
                                            ui.end_row();
                                        }
                                    });
                                }
                            });
                        }
                    }
                    NodeKind::Site | NodeKind::UndefinedSite | NodeKind::UnusedBlock => {
                        let hosts = arch.hosts_of(&n.label);
                        if n.kind == NodeKind::UndefinedSite {
                            ui.colored_label(node_color(n.kind), "Not defined in <complexblocklist>!");
                        }
                        if hosts.is_empty() {
                            ui.label("Not referenced by any tile's equivalent_sites.");
                        } else {
                            ui.label(format!("Can be placed in {} location(s):", hosts.len()));
                            for (ti, si, pi) in hosts {
                                let t = &arch.tiles[ti];
                                let st = &t.sub_tiles[si];
                                let txt = format!(
                                    "{} / {}  (priority #{} of {}, {})",
                                    t.name,
                                    st.name,
                                    pi + 1,
                                    st.sites.len(),
                                    st.sites[pi].pin_mapping
                                );
                                if ui.link(txt).clicked() {
                                    focus = self
                                        .graph
                                        .find_node(NodeKind::SubTile, Some(ti), Some(si))
                                        .or_else(|| self.graph.find_node(NodeKind::Tile, Some(ti), None));
                                }
                            }
                        }
                    }
                }
                ui.separator();
            } else {
                ui.label("Click a node to see details. Drag nodes to move them, drag the background to pan, scroll to zoom.");
                ui.separator();
            }

            ui.heading("Tiles");
            for (ti, t) in arch.tiles.iter().enumerate() {
                let resp = egui::CollapsingHeader::new(&t.name).id_salt(("tile", ti)).show(ui, |ui| {
                    for (si, st) in t.sub_tiles.iter().enumerate() {
                        let sites: Vec<&str> = st.sites.iter().map(|s| s.pb_type.as_str()).collect();
                        if ui.link(format!("{} x{}: {}", st.name, st.capacity, sites.join(", "))).clicked() {
                            focus = self.graph.find_node(NodeKind::SubTile, Some(ti), Some(si));
                        }
                    }
                });
                if resp.header_response.double_clicked() {
                    focus = self.graph.find_node(NodeKind::Tile, Some(ti), None);
                }
            }
        });

        if let Some(f) = focus {
            self.focus_node(f);
        }
    }

    // ---------------------------------------------------------------- canvas

    fn canvas(&mut self, ui: &mut egui::Ui) {
        let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        let rect = resp.rect;
        painter.rect_filled(rect, CornerRadius::ZERO, Color32::from_rgb(24, 26, 30));

        if self.graph.nodes.is_empty() {
            let msg = match (&self.error, &self.arch) {
                (Some(e), _) => e.clone(),
                (None, Some(_)) => "No tiles found in this architecture.".into(),
                (None, None) => "Open a VTR architecture XML (or drop it here)".into(),
            };
            painter.text(rect.center(), Align2::CENTER_CENTER, msg, FontId::proportional(18.0), Color32::GRAY);
            return;
        }

        if self.fit_pending {
            self.fit(rect);
            self.fit_pending = false;
        }

        // ---- input
        let pointer = resp.hover_pos();
        if resp.hovered() {
            let (scroll, pinch) = ui.input(|i| (i.raw_scroll_delta.y, i.zoom_delta()));
            let factor = (scroll * 0.0015).exp() * pinch;
            if factor != 1.0 {
                if let Some(p) = pointer {
                    let w = self.to_world(rect, p);
                    self.zoom = (self.zoom * factor).clamp(0.03, 6.0);
                    self.offset = p - rect.center() - w.to_vec2() * self.zoom;
                }
            }
        }
        if resp.drag_started() {
            self.drag_node = resp.interact_pointer_pos().and_then(|p| self.hit_test(rect, p));
        }
        if resp.dragged() {
            let d = resp.drag_delta();
            match self.drag_node {
                Some(n) => self.graph.nodes[n].pos += d / self.zoom,
                None => self.offset += d,
            }
        }
        if resp.drag_stopped() {
            self.drag_node = None;
        }
        if resp.clicked() {
            self.selected = pointer.and_then(|p| self.hit_test(rect, p));
        }
        let hovered = if resp.dragged() { self.drag_node } else { pointer.and_then(|p| self.hit_test(rect, p)) };
        if hovered.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        // ---- highlight sets
        let focus = self.selected.or(hovered);
        let related = focus.map(|f| self.graph.related(f));
        let node_active = |i: usize| related.as_ref().is_none_or(|(n, _)| n.contains(&i));
        let edge_active = |i: usize| related.as_ref().is_none_or(|(_, e)| e.contains(&i));
        let needle = self.search.trim().to_lowercase();

        let z = self.zoom;
        let font_px = 13.0 * z;
        let show_text = font_px >= 5.0;

        // ---- edges
        for (ei, e) in self.graph.edges.iter().enumerate() {
            let a = &self.graph.nodes[e.from];
            let b = &self.graph.nodes[e.to];
            let p0 = self.to_screen(rect, pos2(a.rect().right(), a.pos.y));
            let p3 = self.to_screen(rect, pos2(b.rect().left(), b.pos.y));
            let dx = ((p3.x - p0.x).abs() * 0.5).max(30.0 * z);
            let p1 = p0 + vec2(dx, 0.0);
            let p2 = p3 - vec2(dx, 0.0);
            let active = edge_active(ei);
            let base = match e.kind {
                EdgeKind::Contains => Color32::from_rgb(150, 160, 175),
                EdgeKind::EquivalentSite => Color32::from_rgb(235, 175, 90),
            };
            let (color, width) = match (related.is_some(), active) {
                (true, true) => (base, 2.5),
                (true, false) => (base.gamma_multiply(0.12), 1.0),
                _ => (base.gamma_multiply(0.7), 1.4),
            };
            let bez = CubicBezierShape::from_points_stroke(
                [p0, p1, p2, p3],
                false,
                Color32::TRANSPARENT,
                Stroke::new(width, color),
            );
            let mid = bez.sample(0.62);
            painter.add(bez);

            // Arrowhead
            let dir = (p3 - p2).normalized();
            let perp = vec2(-dir.y, dir.x);
            let len = (9.0 * z).clamp(4.0, 14.0);
            let tip = p3;
            let back = tip - dir * len;
            painter.add(Shape::convex_polygon(
                vec![tip, back + perp * len * 0.45, back - perp * len * 0.45],
                color,
                Stroke::NONE,
            ));

            if self.show_edge_labels && show_text && !e.label.is_empty() && (related.is_none() || active) {
                let galley = painter.layout_no_wrap(
                    e.label.clone(),
                    FontId::proportional(11.0 * z),
                    if active { Color32::WHITE } else { Color32::LIGHT_GRAY },
                );
                let r = Align2::CENTER_CENTER.anchor_size(mid, galley.size()).expand(2.0);
                painter.rect_filled(r, CornerRadius::same(3), Color32::from_rgba_unmultiplied(24, 26, 30, 220));
                painter.galley(r.min + vec2(2.0, 2.0), galley, Color32::WHITE);
            }
        }

        // ---- nodes
        for (i, n) in self.graph.nodes.iter().enumerate() {
            let r = Rect::from_min_max(self.to_screen(rect, n.rect().min), self.to_screen(rect, n.rect().max));
            if !r.intersects(rect) {
                continue;
            }
            let active = node_active(i);
            let mut fill = node_color(n.kind);
            if !active {
                fill = fill.gamma_multiply(0.25);
            }
            let rounding = match n.kind {
                NodeKind::Tile | NodeKind::SubTile => CornerRadius::same((4.0 * z).min(255.0) as u8),
                _ => CornerRadius::same((r.height() / 2.0).min(255.0) as u8),
            };
            painter.rect_filled(r, rounding, fill);

            let matched = !needle.is_empty() && n.label.to_lowercase().contains(&needle);
            let stroke = if Some(i) == self.selected {
                Stroke::new(3.0, Color32::WHITE)
            } else if matched {
                Stroke::new(3.0, Color32::YELLOW)
            } else if Some(i) == hovered {
                Stroke::new(2.0, Color32::from_gray(220))
            } else {
                Stroke::new(1.0, Color32::from_black_alpha(120))
            };
            painter.rect_stroke(r, rounding, stroke, StrokeKind::Outside);

            if show_text {
                let tc = if active { Color32::WHITE } else { Color32::from_gray(120) };
                painter.text(r.center(), Align2::CENTER_CENTER, &n.label, FontId::proportional(font_px), tc);
            }
        }

        // ---- column headers
        if show_text {
            let mut seen = HashSet::new();
            for n in &self.graph.nodes {
                if seen.insert(n.column) {
                    let title = match n.kind {
                        NodeKind::Tile => "TILES",
                        NodeKind::SubTile => "SUB-TILES",
                        _ => "EQUIVALENT SITES (pb_types)",
                    };
                    let x = self
                        .graph
                        .nodes
                        .iter()
                        .filter(|m| m.column == n.column)
                        .map(|m| m.rect().center().x)
                        .sum::<f32>()
                        / self.graph.nodes.iter().filter(|m| m.column == n.column).count() as f32;
                    let sx = self.to_screen(rect, pos2(x, 0.0)).x;
                    painter.text(
                        pos2(sx, rect.top() + 8.0),
                        Align2::CENTER_TOP,
                        title,
                        FontId::proportional(12.0),
                        Color32::from_gray(150),
                    );
                }
            }
        }

        if let Some(h) = hovered {
            let n = &self.graph.nodes[h];
            resp.on_hover_text_at_pointer(format!("{}\n{}", n.label, n.kind.name()));
        }
    }
}

impl eframe::App for VizApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_tasks(ctx);
        // Drag-and-drop of XML files.
        let dropped = ctx.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone()));
        if let Some(p) = dropped {
            self.load(ctx, p);
        }
        let typing = ctx.wants_keyboard_input();
        ctx.input(|i| {
            if !typing && i.key_pressed(Key::F) {
                self.fit_pending = true;
            }
            if i.key_pressed(Key::Escape) {
                self.selected = None;
            }
        });
        if ctx.input(|i| i.modifiers.command && i.key_pressed(Key::O)) {
            self.open_dialog(ctx);
        }

        egui::TopBottomPanel::top("top").show(ctx, |ui| self.top_bar(ui));
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal(|ui| {
                if let Some((p, _)) = &self.loading {
                    ui.spinner();
                    ui.label(format!("Loading {}…", p.display()));
                    ui.separator();
                } else if self.dialog.is_some() {
                    ui.spinner();
                    ui.label("Waiting for file dialog…");
                    ui.separator();
                }
                if let Some(e) = &self.error {
                    ui.colored_label(Color32::from_rgb(230, 80, 80), e);
                } else {
                    ui.label(format!(
                        "{} nodes · {} edges · zoom {:.0}%",
                        self.graph.nodes.len(),
                        self.graph.edges.len(),
                        self.zoom * 100.0
                    ));
                    if !self.status.is_empty() {
                        ui.separator();
                        ui.label(&self.status);
                    }
                }
            });
        });
        egui::SidePanel::right("details")
            .resizable(true)
            .default_width(340.0)
            .show(ctx, |ui| self.side_panel(ui));
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| self.canvas(ui));
    }
}
