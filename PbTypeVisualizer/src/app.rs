use crate::arch::{self, Arch, IcKind, PbType, PortKind};
use crate::bg::{self, Task};
use crate::scene::{G, NodeKind, Options, Owner, Scene};
use crate::style::{self, Rgb};
use crate::svg;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Key, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2,
    collapsing_header::CollapsingState, pos2, vec2,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// A path from a top-level pb_type down the hierarchy: (mode, child) pairs.
pub type HierPath = Vec<(usize, usize)>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sel {
    Node(usize),
    Net(usize),
}

struct Tab {
    path: HierPath,
    offset: Vec2,
    zoom: f32,
    fit: bool,
}

impl Default for Tab {
    fn default() -> Self {
        Self {
            path: Vec::new(),
            offset: Vec2::ZERO,
            zoom: 1.0,
            fit: true,
        }
    }
}

type SceneKey = (usize, HierPath, Option<usize>, Options);

pub struct VizApp {
    file: Option<PathBuf>,
    arch: Option<Arc<Arch>>,
    error: Option<String>,
    tab: usize,
    tabs: Vec<Tab>,
    modes: HashMap<(usize, HierPath), usize>,
    opts: Options,
    scene: Scene,
    scene_key: Option<SceneKey>,
    selected: Option<Sel>,
    status: String,
    /// Background work: an open-file dialog, a file being parsed, a scene
    /// being laid out and routed (with its cancel flag), a save.
    dialog: Option<Task<Option<PathBuf>>>,
    loading: Option<(PathBuf, Task<Result<Arch, String>>)>,
    scene_job: Option<(SceneKey, Task<Scene>, Arc<AtomicBool>)>,
    saving: Option<Task<Option<String>>>,
}

fn col(rgb: Rgb) -> Color32 {
    Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}

pub fn pb_at<'a>(arch: &'a Arch, tab: usize, path: &[(usize, usize)]) -> Option<&'a PbType> {
    let mut pb = arch.top.get(tab)?;
    for &(m, c) in path {
        pb = pb.modes.get(m)?.children.get(c)?;
    }
    Some(pb)
}

fn seg_dist(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
    (a + ab * t).distance(p)
}

impl VizApp {
    pub fn new(ctx: &egui::Context, file: Option<PathBuf>) -> Self {
        let mut app = Self {
            file: None,
            arch: None,
            error: None,
            tab: 0,
            tabs: Vec::new(),
            modes: HashMap::new(),
            opts: Options {
                expand_cap: 4,
                bundle: true,
            },
            scene: Scene::default(),
            scene_key: None,
            selected: None,
            status: String::new(),
            dialog: None,
            loading: None,
            scene_job: None,
            saving: None,
        };
        if let Some(f) = file {
            app.load(ctx, f);
        }
        app
    }

    /// Parse the file on a background thread.
    fn load(&mut self, ctx: &egui::Context, path: PathBuf) {
        let p = path.clone();
        self.loading = Some((path, Task::spawn(ctx, move || arch::parse_file(&p))));
    }

    fn loaded(&mut self, path: PathBuf, a: Arch) {
        let same_file = self.file.as_ref() == Some(&path);
        if !same_file || self.tabs.len() != a.top.len() {
            self.tab = 0;
            self.tabs = a.top.iter().map(|_| Tab::default()).collect();
            self.modes.clear();
        } else {
            // Reload: keep navigation where it is still valid.
            for (ti, t) in self.tabs.iter_mut().enumerate() {
                while !t.path.is_empty() && pb_at(&a, ti, &t.path).is_none() {
                    t.path.pop();
                }
            }
        }
        self.arch = Some(Arc::new(a));
        self.file = Some(path);
        self.error = None;
        self.scene_key = None;
        self.selected = None;
    }

    fn busy(&self) -> bool {
        self.dialog.is_some() || self.loading.is_some()
    }

    /// Collect the results of finished dialogs, loads and saves.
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
                Ok(a) => self.loaded(path, a),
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

    fn open_dialog(&mut self, ctx: &egui::Context) {
        if self.busy() {
            return;
        }
        let mut dlg = rfd::AsyncFileDialog::new()
            .add_filter("VTR architecture", &["xml"])
            .add_filter("All files", &["*"]);
        if let Some(dir) = self.file.as_ref().and_then(|p| p.parent()) {
            dlg = dlg.set_directory(dir);
        }
        self.dialog = Some(bg::pick_file(ctx, dlg));
    }

    fn path(&self) -> &HierPath {
        &self.tabs[self.tab].path
    }

    fn mode_of(&self, tab: usize, path: &HierPath, pb: &PbType) -> Option<usize> {
        (!pb.modes.is_empty()).then(|| {
            self.modes
                .get(&(tab, path.clone()))
                .copied()
                .unwrap_or(0)
                .min(pb.modes.len() - 1)
        })
    }

    fn current_pb(&self) -> Option<&PbType> {
        pb_at(self.arch.as_ref()?, self.tab, self.path())
    }

    fn breadcrumb_text(&self) -> String {
        let Some(arch) = &self.arch else { return String::new() };
        let mut parts = Vec::new();
        let mut path = Vec::new();
        let mut pb = &arch.top[self.tab];
        loop {
            let mut s = pb.name.clone();
            if let Some(m) = self.mode_of(self.tab, &path, pb) {
                if pb.modes.len() > 1 {
                    s.push_str(&format!(" (mode {})", pb.modes[m].name));
                }
            }
            parts.push(s);
            match self.path().get(path.len()) {
                Some(&(m, c)) => {
                    pb = &pb.modes[m].children[c];
                    path.push((m, c));
                }
                None => break,
            }
        }
        parts.join(" › ")
    }

    fn navigate(&mut self, path: HierPath) {
        // Make every ancestor show the mode this path goes through.
        for i in 0..path.len() {
            self.modes.insert((self.tab, path[..i].to_vec()), path[i].0);
        }
        self.tabs[self.tab].path = path;
        self.selected = None;
    }

    fn enter_child(&mut self, child: usize) {
        let Some(pb) = self.current_pb() else { return };
        let Some(m) = self.mode_of(self.tab, self.path(), pb) else { return };
        if pb.modes[m].children[child].is_primitive() {
            return;
        }
        let mut p = self.path().clone();
        p.push((m, child));
        self.navigate(p);
    }

    /// The scene the UI should currently show.
    fn wanted_key(&self) -> Option<SceneKey> {
        let arch = self.arch.as_ref()?;
        let path = self.path().clone();
        let pb = pb_at(arch, self.tab, &path)?;
        let mode = self.mode_of(self.tab, &path, pb);
        Some((self.tab, path, mode, self.opts))
    }

    /// True when `self.scene` is the one for the current view.
    fn scene_ready(&self) -> bool {
        self.scene_key.is_some() && self.scene_key == self.wanted_key()
    }

    /// Lay out and route the current view on a background thread. Quick
    /// scenes still appear in the same frame; slow ones show a spinner.
    fn ensure_scene(&mut self, ctx: &egui::Context) {
        let Some(key) = self.wanted_key() else { return };
        if self.scene_key.as_ref() == Some(&key) {
            return;
        }
        if self.scene_job.as_ref().is_none_or(|(k, _, _)| *k != key) {
            if let Some((_, _, cancel)) = self.scene_job.take() {
                cancel.store(true, Ordering::Relaxed);
            }
            let arch = Arc::clone(self.arch.as_ref().unwrap());
            let cancel = Arc::new(AtomicBool::new(false));
            let flag = Arc::clone(&cancel);
            let (tab, path, mode, opts) = key.clone();
            let task = Task::spawn(ctx, move || {
                let pb = pb_at(&arch, tab, &path).expect("view path is valid");
                Scene::build(pb, mode, opts, &flag)
            });
            self.scene_job = Some((key.clone(), task, cancel));
            self.selected = None;
        }
        let Some(r) = self.scene_job.as_ref().and_then(|(_, t, _)| t.wait(Duration::from_millis(30))) else {
            return;
        };
        self.scene_job = None;
        match r {
            Ok(scene) => {
                self.scene = scene;
                self.scene_key = Some(key);
                self.selected = None;
                self.tabs[self.tab].fit = true;
                let failed = self.scene.nets.iter().filter(|n| n.failed).count();
                self.status = format!(
                    "{} blocks · {} nets · routed in {:.0} ms{}",
                    self.scene.nodes.len(),
                    self.scene.nets.len(),
                    self.scene.route_ms,
                    if failed > 0 { format!(" · {failed} unroutable (red)") } else { String::new() }
                );
            }
            Err(e) => self.error = Some(e),
        }
    }

    fn export_svg(&mut self, ctx: &egui::Context) {
        if self.saving.is_some() || !self.scene_ready() {
            return;
        }
        let name = format!("{}.svg", self.breadcrumb_text().replace(" › ", "__").replace([' ', '(', ')'], "_"));
        let dlg = rfd::AsyncFileDialog::new().add_filter("SVG", &["svg"]).set_file_name(name);
        let doc = svg::render(&self.scene, &self.breadcrumb_text());
        self.saving = Some(bg::save_file(ctx, dlg, doc));
    }

    // ------------------------------------------------------------ panels

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            let busy = self.busy();
            if ui.add_enabled(!busy, egui::Button::new("📂 Open…")).clicked() {
                self.open_dialog(ui.ctx());
            }
            if ui.add_enabled(self.file.is_some() && !busy, egui::Button::new("⟳ Reload")).clicked() {
                if let Some(p) = self.file.clone() {
                    self.load(ui.ctx(), p);
                }
            }
            ui.separator();
            ui.label("Draw instances separately up to")
                .on_hover_text("Children with num_pb above this are drawn as one stacked box");
            ui.add(egui::DragValue::new(&mut self.opts.expand_cap).range(1..=64));
            ui.checkbox(&mut self.opts.bundle, "Bundle identical interconnect")
                .on_hover_text("Merge mux/complete blocks that connect exactly the same pins");
            ui.separator();
            if ui.button("Fit (F)").clicked() {
                self.tabs.get_mut(self.tab).map(|t| t.fit = true);
            }
            let can_export = self.scene_ready() && self.saving.is_none();
            if ui.add_enabled(can_export, egui::Button::new("Export SVG…")).clicked() {
                self.export_svg(ui.ctx());
            }
        });
        let Some(arch) = &self.arch else { return };
        ui.separator();
        let mut new_tab = None;
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("Top-level pb_types:").strong());
            for (i, pb) in arch.top.iter().enumerate() {
                if ui.selectable_label(i == self.tab, &pb.name).clicked() {
                    new_tab = Some(i);
                }
            }
        });
        if let Some(t) = new_tab {
            self.tab = t;
            self.selected = None;
        }
    }

    fn crumbs(&mut self, ui: &mut egui::Ui) {
        let Some(arch) = &self.arch else { return };
        if arch.top.is_empty() {
            return;
        }
        let mut go: Option<HierPath> = None;
        let mut set_mode: Option<usize> = None;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!self.path().is_empty(), egui::Button::new("⬆ Up"))
                .on_hover_text("Backspace")
                .clicked()
            {
                let mut p = self.path().clone();
                p.pop();
                go = Some(p);
            }
            let mut pb = &arch.top[self.tab];
            let full = self.path().clone();
            for depth in 0..=full.len() {
                if depth > 0 {
                    ui.label("›");
                    let (m, c) = full[depth - 1];
                    pb = &pb.modes[m].children[c];
                }
                let here = depth == full.len();
                if ui.selectable_label(here, egui::RichText::new(&pb.name).strong()).clicked() && !here {
                    go = Some(full[..depth].to_vec());
                }
            }
            if pb.modes.len() > 1 {
                ui.separator();
                ui.label("mode:");
                let cur = self.mode_of(self.tab, &full, pb).unwrap_or(0);
                egui::ComboBox::from_id_salt("mode")
                    .selected_text(&pb.modes[cur].name)
                    .show_ui(ui, |ui| {
                        for (i, m) in pb.modes.iter().enumerate() {
                            let mut txt = m.name.clone();
                            if m.disable_packing {
                                txt.push_str("  (packing disabled)");
                            }
                            if ui.selectable_label(i == cur, txt).clicked() {
                                set_mode = Some(i);
                            }
                        }
                    });
            }
        });
        if let Some(m) = set_mode {
            self.modes.insert((self.tab, self.path().clone()), m);
            self.selected = None;
        }
        if let Some(p) = go {
            self.navigate(p);
        }
    }

    fn hierarchy(&self, ui: &mut egui::Ui, pb: &PbType, path: &HierPath, go: &mut Option<HierPath>) {
        for (mi, m) in pb.modes.iter().enumerate() {
            let mut body = |ui: &mut egui::Ui| {
                for (ci, c) in m.children.iter().enumerate() {
                    let mut p = path.clone();
                    p.push((mi, ci));
                    let label = if c.num_pb > 1 { format!("{} ×{}", c.name, c.num_pb) } else { c.name.clone() };
                    if c.is_primitive() {
                        let extra = c.blif_model.as_deref().unwrap_or("");
                        ui.horizontal(|ui| {
                            ui.add_space(18.0);
                            ui.label(egui::RichText::new(format!("{label}  {extra}")).color(col(style::node_stroke(
                                &NodeKind::Child { child: 0, lo: 0, hi: 0, primitive: true, class: c.class.clone() },
                            ))));
                        });
                    } else {
                        let id = ui.make_persistent_id(("hier", self.tab, &p));
                        let current = *self.path() == p;
                        CollapsingState::load_with_default_open(ui.ctx(), id, self.path().starts_with(&p))
                            .show_header(ui, |ui| {
                                if ui.selectable_label(current, label).clicked() {
                                    *go = Some(p.clone());
                                }
                            })
                            .body(|ui| self.hierarchy(ui, c, &p, go));
                    }
                }
            };
            if pb.modes.len() > 1 {
                let id = ui.make_persistent_id(("mode", self.tab, path, mi));
                CollapsingState::load_with_default_open(ui.ctx(), id, false)
                    .show_header(ui, |ui| {
                        ui.label(egui::RichText::new(format!("mode: {}", m.name)).italics());
                    })
                    .body(|ui| body(ui));
            } else {
                body(ui);
            }
        }
    }

    fn ports_grid(ui: &mut egui::Ui, pb: &PbType, id: &str) {
        egui::Grid::new(id).striped(true).show(ui, |ui| {
            for p in &pb.ports {
                let kind = match p.kind {
                    PortKind::Input => "in",
                    PortKind::Output => "out",
                    PortKind::Clock => "clk",
                };
                ui.label(kind);
                ui.monospace(&p.name);
                ui.label(p.num_pins.to_string());
                let mut extra = Vec::new();
                if let Some(e) = &p.equivalent {
                    extra.push(format!("equivalent={e}"));
                }
                if let Some(c) = &p.port_class {
                    extra.push(format!("port_class={c}"));
                }
                ui.label(extra.join(" "));
                ui.end_row();
            }
        });
    }

    fn side_panel(&mut self, ui: &mut egui::Ui) {
        let Some(arch) = &self.arch else {
            ui.label("No architecture loaded.");
            ui.label("Use Open…, drop an XML file on the window, or pass a path on the command line.");
            return;
        };
        if arch.top.is_empty() {
            ui.label("The <complexblocklist> is empty.");
            return;
        }
        let mut go: Option<HierPath> = None;
        let mut enter: Option<usize> = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            if let Some(f) = &self.file {
                ui.label(egui::RichText::new(f.file_name().unwrap_or_default().to_string_lossy()).strong())
                    .on_hover_text(f.display().to_string());
            }
            for w in &arch.warnings {
                ui.colored_label(Color32::from_rgb(230, 170, 60), format!("⚠ {w}"));
            }

            ui.heading("Hierarchy");
            let top = &arch.top[self.tab];
            if ui.selectable_label(self.path().is_empty(), egui::RichText::new(&top.name).strong()).clicked() {
                go = Some(Vec::new());
            }
            ui.indent("hier_root", |ui| self.hierarchy(ui, top, &Vec::new(), &mut go));
            ui.separator();

            // Selection details
            let pb = pb_at(arch, self.tab, self.path()).unwrap();
            let mode = self.mode_of(self.tab, self.path(), pb).map(|m| &pb.modes[m]);
            let selected = if self.scene_ready() { self.selected } else { None };
            match selected {
                Some(Sel::Node(n)) => {
                    let node = &self.scene.nodes[n];
                    match &node.kind {
                        NodeKind::Child { child, .. } => {
                            let c = &mode.unwrap().children[*child];
                            ui.heading(&node.title);
                            ui.label(format!("pb_type {} · num_pb {}", c.name, c.num_pb));
                            if let Some(b) = &c.blif_model {
                                ui.label(format!("blif_model {b}"));
                            }
                            if let Some(cl) = &c.class {
                                ui.label(format!("class {cl}"));
                            }
                            if !c.modes.is_empty() {
                                let names: Vec<&str> = c.modes.iter().map(|m| m.name.as_str()).collect();
                                ui.label(format!("modes: {}", names.join(", ")));
                                if ui.button("Open ▸").clicked() {
                                    enter = Some(*child);
                                }
                            }
                            Self::ports_grid(ui, c, "sel_ports");
                            for a in &c.annotations {
                                ui.label(egui::RichText::new(a).weak());
                            }
                        }
                        NodeKind::Ic { kind, ics } => {
                            ui.heading(format!("{} {}", kind.name(), node.title));
                            if ics.len() > 1 {
                                ui.label(format!("{} identical interconnects bundled:", ics.len()));
                            }
                            for &i in ics {
                                let ic = &mode.unwrap().interconnect[i];
                                ui.group(|ui| {
                                    ui.label(egui::RichText::new(&ic.name).strong());
                                    ui.label(format!("inputs: {}", ic.inputs.join(" ")));
                                    ui.label(format!("outputs: {}", ic.outputs.join(" ")));
                                    for e in &ic.extras {
                                        ui.label(egui::RichText::new(e).weak());
                                    }
                                });
                            }
                        }
                    }
                    ui.separator();
                }
                Some(Sel::Net(ni)) => {
                    let net = &self.scene.nets[ni];
                    ui.heading("Net");
                    ui.label(format!("from {}", self.scene.pin_name(net.source)));
                    for &s in &net.sinks {
                        ui.label(format!("  → {}", self.scene.pin_name(s)));
                    }
                    ui.label("Defined by:");
                    for &i in &net.ics {
                        ui.label(egui::RichText::new(&self.scene.ic_desc[i]).monospace());
                    }
                    ui.separator();
                }
                None => {
                    ui.label("Hover or click a block or wire for details. Double-click a block to open it.");
                    ui.separator();
                }
            }

            ui.heading(&pb.name);
            if let Some(m) = mode {
                let mut s = format!("mode {}", m.name);
                if m.implicit {
                    s.push_str(" (implicit)");
                }
                ui.label(s);
                ui.label(format!(
                    "{} children · {} interconnect statements",
                    m.children.len(),
                    m.interconnect.len()
                ));
            }
            Self::ports_grid(ui, pb, "cur_ports");
            for a in &pb.annotations {
                ui.label(egui::RichText::new(a).weak());
            }
            if self.scene_ready() && !self.scene.warnings.is_empty() {
                egui::CollapsingHeader::new(
                    egui::RichText::new(format!("⚠ {} interconnect warnings", self.scene.warnings.len()))
                        .color(Color32::from_rgb(230, 170, 60)),
                )
                .show(ui, |ui| {
                    for w in &self.scene.warnings {
                        ui.label(w);
                    }
                });
            }
        });
        if let Some(p) = go {
            self.navigate(p);
        }
        if let Some(c) = enter {
            self.enter_child(c);
        }
    }

    // ------------------------------------------------------------ canvas

    fn canvas(&mut self, ui: &mut egui::Ui) {
        let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        let rect = resp.rect;
        painter.rect_filled(rect, CornerRadius::ZERO, col(style::BG));

        if !self.scene_ready() {
            if self.scene_job.is_some() || self.loading.is_some() {
                let what = if self.loading.is_some() { "Loading architecture…" } else { "Laying out and routing…" };
                painter.text(rect.center(), Align2::CENTER_CENTER, what, FontId::proportional(18.0), Color32::GRAY);
                ui.ctx().request_repaint_after(Duration::from_millis(100));
                return;
            }
            let msg = match (&self.error, &self.arch) {
                (Some(e), _) => e.clone(),
                (None, Some(_)) => "No top-level pb_types found.".into(),
                (None, None) => "Open a VTR architecture XML (or drop it here)".into(),
            };
            painter.text(rect.center(), Align2::CENTER_CENTER, msg, FontId::proportional(18.0), Color32::GRAY);
            return;
        }

        let scene = &self.scene;
        let pad_l = scene
            .parent_left
            .iter()
            .map(|&p| style::text_w(&scene.pins[p].label, 11.0))
            .fold(0.0, f32::max)
            + 20.0;
        let pad_r = scene
            .parent_right
            .iter()
            .map(|&p| style::text_w(&scene.pins[p].label, 11.0))
            .fold(0.0, f32::max)
            + 20.0;
        let frame = Rect::from_min_max(Pos2::ZERO, pos2((scene.w - 1) as f32 * G, (scene.h - 1) as f32 * G));

        let tab = &mut self.tabs[self.tab];
        if tab.fit {
            let b = Rect::from_min_max(frame.min - vec2(pad_l, 30.0), frame.max + vec2(pad_r, 20.0));
            tab.zoom = (rect.width() / b.width()).min(rect.height() / b.height()).clamp(0.02, 2.0);
            tab.offset = -b.center().to_vec2() * tab.zoom;
            tab.fit = false;
        }

        // ---- pan / zoom
        let pointer = resp.hover_pos();
        if resp.hovered() {
            let (scroll, pinch) = ui.input(|i| (i.raw_scroll_delta.y, i.zoom_delta()));
            let factor = (scroll * 0.0015).exp() * pinch;
            if factor != 1.0 {
                if let Some(p) = pointer {
                    let w = (p - rect.center() - tab.offset) / tab.zoom;
                    tab.zoom = (tab.zoom * factor).clamp(0.02, 8.0);
                    tab.offset = p - rect.center() - w * tab.zoom;
                }
            }
        }
        if resp.dragged() {
            tab.offset += resp.drag_delta();
        }
        let (z, off) = (tab.zoom, tab.offset);
        let to_s = |p: Pos2| rect.center() + off + p.to_vec2() * z;
        let cell_s = |c: (i32, i32)| to_s(pos2(c.0 as f32 * G, c.1 as f32 * G));
        let node_rect = |n: &crate::scene::SNode| {
            Rect::from_min_max(
                to_s(pos2(n.x as f32 * G, n.y as f32 * G)),
                to_s(pos2((n.x + n.w) as f32 * G, (n.y + n.h) as f32 * G)),
            )
        };

        // ---- hit testing
        let hover_node = pointer.and_then(|p| scene.nodes.iter().rposition(|n| node_rect(n).contains(p)));
        let hover_net = if hover_node.is_some() {
            None
        } else {
            pointer.and_then(|p| {
                let mut best = (6.0f32, None);
                for (ni, net) in scene.nets.iter().enumerate() {
                    for path in &net.paths {
                        for w in path.windows(2) {
                            let d = seg_dist(p, cell_s(w[0]), cell_s(w[1]));
                            if d < best.0 {
                                best = (d, Some(ni));
                            }
                        }
                    }
                }
                best.1
            })
        };
        if resp.clicked() {
            self.selected = hover_node.map(Sel::Node).or(hover_net.map(Sel::Net));
        }
        let mut enter = None;
        if resp.double_clicked() {
            if let Some(NodeKind::Child { child, primitive: false, .. }) = hover_node.map(|n| &scene.nodes[n].kind) {
                enter = Some(*child);
            }
        }

        let focus = hover_node
            .map(Sel::Node)
            .or(hover_net.map(Sel::Net))
            .or(self.selected);
        let net_hot = |ni: usize| -> bool {
            match focus {
                None => true,
                Some(Sel::Net(n)) => n == ni,
                Some(Sel::Node(v)) => {
                    let net = &scene.nets[ni];
                    std::iter::once(net.source)
                        .chain(net.sinks.iter().copied())
                        .any(|p| scene.pins[p].owner == Owner::Node(v))
                }
            }
        };
        let node_hot = |v: usize| -> bool {
            match focus {
                None => true,
                Some(Sel::Node(n)) => n == v || scene.nets.iter().enumerate().any(|(ni, net)| {
                    net_hot(ni)
                        && std::iter::once(net.source)
                            .chain(net.sinks.iter().copied())
                            .any(|p| scene.pins[p].owner == Owner::Node(v))
                }),
                Some(Sel::Net(ni)) => {
                    let net = &scene.nets[ni];
                    std::iter::once(net.source)
                        .chain(net.sinks.iter().copied())
                        .any(|p| scene.pins[p].owner == Owner::Node(v))
                }
            }
        };
        let show_text = z >= 0.35;
        let fs = |px: f32| FontId::proportional(px * z);

        // ---- frame
        let fr = Rect::from_min_max(to_s(frame.min), to_s(frame.max));
        painter.rect(
            fr,
            CornerRadius::same((6.0 * z).min(255.0) as u8),
            col(style::FRAME_FILL),
            Stroke::new(1.5, col(style::FRAME_STROKE)),
            StrokeKind::Middle,
        );
        painter.text(
            fr.left_top() - vec2(0.0, 8.0 * z),
            Align2::LEFT_BOTTOM,
            self.breadcrumb_text(),
            FontId::proportional((15.0 * z).max(10.0)),
            col(style::TEXT),
        );

        // ---- nodes
        for (v, n) in scene.nodes.iter().enumerate() {
            let r = node_rect(n);
            if !r.expand(10.0 * z).intersects(rect) {
                continue;
            }
            let hot = node_hot(v);
            let alpha = if hot { 1.0 } else { 0.3 };
            let fill = col(style::node_fill(&n.kind)).gamma_multiply(alpha);
            let mut stroke = Stroke::new(1.0, col(style::node_stroke(&n.kind)).gamma_multiply(alpha));
            if self.selected == Some(Sel::Node(v)) {
                stroke = Stroke::new(2.5, Color32::WHITE);
            } else if hover_node == Some(v) {
                stroke = Stroke::new(2.0, Color32::from_gray(220));
            }
            let cr = CornerRadius::same((4.0 * z).min(255.0) as u8);
            match &n.kind {
                NodeKind::Child { .. } => {
                    if n.stacked() {
                        for k in [2.0, 1.0] {
                            let d = vec2(4.0, -4.0) * k * z;
                            painter.rect(r.translate(d), cr, fill.gamma_multiply(0.5), Stroke::new(1.0, stroke.color.gamma_multiply(0.6)), StrokeKind::Middle);
                        }
                    }
                    painter.rect(r, cr, fill, stroke, StrokeKind::Middle);
                    if show_text {
                        let tc = col(style::TEXT).gamma_multiply(alpha);
                        painter.text(pos2(r.center().x, r.top() + 1.45 * G * z), Align2::CENTER_CENTER, &n.title, FontId::proportional(12.0 * z), tc);
                        if !n.subtitle.is_empty() {
                            painter.text(pos2(r.center().x, r.top() + 2.4 * G * z), Align2::CENTER_CENTER, &n.subtitle, fs(9.0), col(style::TEXT_DIM).gamma_multiply(alpha));
                        }
                        for &p in &n.left {
                            let pin = &scene.pins[p];
                            let ps = cell_s(pin.cell);
                            painter.text(ps + vec2(5.0 * z, 0.0), Align2::LEFT_CENTER, &pin.label, fs(10.0), tc);
                            if pin.clock {
                                let c = col(style::WIRE_CLOCK).gamma_multiply(alpha);
                                painter.add(Shape::line(
                                    vec![ps + vec2(0.0, -3.0 * z), ps + vec2(4.0 * z, 0.0), ps + vec2(0.0, 3.0 * z)],
                                    Stroke::new(1.0, c),
                                ));
                            }
                        }
                        for &p in &n.right {
                            let pin = &scene.pins[p];
                            painter.text(cell_s(pin.cell) - vec2(5.0 * z, 0.0), Align2::RIGHT_CENTER, &pin.label, fs(10.0), tc);
                        }
                    }
                }
                NodeKind::Ic { kind, ics } => {
                    match kind {
                        IcKind::Mux => {
                            let pts = vec![
                                r.left_top(),
                                pos2(r.right(), r.top() + r.height() * 0.2),
                                pos2(r.right(), r.top() + r.height() * 0.8),
                                r.left_bottom(),
                            ];
                            painter.add(Shape::convex_polygon(pts, fill, stroke));
                        }
                        IcKind::Complete => {
                            painter.rect(r, CornerRadius::ZERO, fill, stroke, StrokeKind::Middle);
                            let s = Stroke::new(1.0, stroke.color.gamma_multiply(0.6));
                            painter.line_segment([r.left_top(), r.right_bottom()], s);
                            painter.line_segment([r.left_bottom(), r.right_top()], s);
                        }
                        IcKind::Direct => {
                            painter.rect(r, CornerRadius::ZERO, fill, stroke, StrokeKind::Middle);
                        }
                    }
                    if show_text && z >= 0.7 {
                        let label = if ics.len() > 1 { format!("{} ×{}", n.title, ics.len()) } else { n.title.clone() };
                        painter.text(pos2(r.center().x, r.top() - 3.0 * z), Align2::CENTER_BOTTOM, label, fs(8.0), col(style::TEXT_DIM).gamma_multiply(alpha));
                    }
                }
            }
        }

        // ---- wires (hot ones on top)
        let mut order: Vec<usize> = (0..scene.nets.len()).collect();
        order.sort_by_key(|&ni| net_hot(ni));
        let dimmed = focus.is_some();
        for ni in order {
            let net = &scene.nets[ni];
            let hot = net_hot(ni);
            let base = col(style::wire(net.clock, net.failed));
            let (c, w) = match (dimmed, hot) {
                (true, true) => (Color32::WHITE.lerp_to_gamma(base, 0.35), 2.4),
                (true, false) => (base.gamma_multiply(0.18), 1.0),
                _ => (base, 1.4),
            };
            let stroke = Stroke::new(w * z.clamp(0.6, 1.6), c);
            for path in &net.paths {
                let pts: Vec<Pos2> = path.iter().map(|&p| cell_s(p)).collect();
                if net.failed {
                    painter.extend(Shape::dashed_line(&pts, stroke, 6.0, 4.0));
                } else {
                    painter.add(Shape::line(pts, stroke));
                }
            }
            for &j in &net.junctions {
                painter.circle_filled(cell_s(j), (2.6 * z).max(1.5), c);
            }
        }

        // ---- pins and parent port labels
        for (i, p) in scene.pins.iter().enumerate() {
            let ps = cell_s(p.cell);
            if !rect.contains(ps) {
                continue;
            }
            let c = col(if p.clock { style::WIRE_CLOCK } else { style::WIRE });
            painter.rect_filled(Rect::from_center_size(ps, Vec2::splat((4.0 * z).max(2.0))), CornerRadius::ZERO, c);
            if p.owner == Owner::Parent && show_text {
                let left = scene.parent_left.contains(&i);
                let (pos, align) = if left {
                    (ps - vec2(8.0 * z, 0.0), Align2::RIGHT_CENTER)
                } else {
                    (ps + vec2(8.0 * z, 0.0), Align2::LEFT_CENTER)
                };
                painter.text(pos, align, &p.label, fs(11.0), col(style::TEXT));
            }
        }

        // ---- tooltips
        if let Some(ni) = hover_net {
            let net = &scene.nets[ni];
            let mut s = format!("{}\n", scene.pin_name(net.source));
            for &k in &net.sinks {
                s += &format!("  → {}\n", scene.pin_name(k));
            }
            for &i in &net.ics {
                s += &format!("\n{}", scene.ic_desc[i]);
            }
            resp.clone().on_hover_text_at_pointer(s);
        } else if let Some(v) = hover_node {
            let n = &scene.nodes[v];
            let s = match &n.kind {
                NodeKind::Child { primitive, .. } => {
                    format!("{}\n{}", n.title, if *primitive { "primitive" } else { "double-click to open" })
                }
                NodeKind::Ic { ics, .. } => ics.iter().map(|&i| scene.ic_desc[i].clone()).collect::<Vec<_>>().join("\n"),
            };
            resp.clone().on_hover_text_at_pointer(s);
        }
        if hover_node.is_some() || hover_net.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        if let Some(c) = enter {
            self.enter_child(c);
        }
    }
}

impl eframe::App for VizApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_tasks(ctx);
        if let Some(p) = ctx.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone())) {
            self.load(ctx, p);
        }
        let typing = ctx.wants_keyboard_input();
        let (fit, up, esc, open) = ctx.input(|i| {
            (
                !typing && i.key_pressed(Key::F),
                !typing && i.key_pressed(Key::Backspace),
                i.key_pressed(Key::Escape),
                i.modifiers.command && i.key_pressed(Key::O),
            )
        });
        if fit {
            if let Some(t) = self.tabs.get_mut(self.tab) {
                t.fit = true;
            }
        }
        if up && !self.tabs.is_empty() && !self.path().is_empty() {
            let mut p = self.path().clone();
            p.pop();
            self.navigate(p);
        }
        if esc {
            self.selected = None;
        }
        if open {
            self.open_dialog(ctx);
        }

        egui::TopBottomPanel::top("top").show(ctx, |ui| self.top_bar(ui));
        self.ensure_scene(ctx);
        egui::TopBottomPanel::top("crumbs").show(ctx, |ui| self.crumbs(ui));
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
                } else if self.scene_job.is_some() {
                    ui.spinner();
                    ui.label("Laying out and routing…");
                    ui.separator();
                }
                match &self.error {
                    Some(e) => ui.colored_label(Color32::from_rgb(230, 80, 80), e),
                    None => ui.label(&self.status),
                };
            });
        });
        egui::SidePanel::right("details")
            .resizable(true)
            .default_width(360.0)
            .show(ctx, |ui| self.side_panel(ui));
        self.ensure_scene(ctx);
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| self.canvas(ui));
    }
}
