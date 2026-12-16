mod app;
mod arch;
mod bg;
mod router;
mod scene;
mod style;
mod svg;

use std::path::{Path, PathBuf};

const USAGE: &str = "\
Usage:
  vtr_pb_type_viz [ARCH.xml]                       open the GUI
  vtr_pb_type_viz --svg OUT_DIR ARCH.xml [--all]   write one SVG per top-level pb_type
                                                   (--all: every pb_type and mode)
Options for --svg:
  --expand N     draw up to N instances of a child separately (default 4)
  --no-bundle    do not merge identical interconnect blocks";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--svg") {
        if let Err(e) = export_svgs(&args, i) {
            eprintln!("error: {e}\n\n{USAGE}");
            std::process::exit(1);
        }
        return;
    }
    let path = args.first().map(PathBuf::from);
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("VTR pb_type Visualizer")
            .with_inner_size([1500.0, 950.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    if let Err(e) = eframe::run_native(
        "VTR pb_type Visualizer",
        options,
        Box::new(move |cc| Ok(Box::new(app::VizApp::new(&cc.egui_ctx, path)))),
    ) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn export_svgs(args: &[String], i: usize) -> Result<(), String> {
    let out = args.get(i + 1).ok_or("--svg needs an output directory")?;
    let mut opts = scene::Options {
        expand_cap: 4,
        bundle: true,
    };
    let mut all = false;
    let mut file = None;
    let mut k = 0;
    while k < args.len() {
        match args[k].as_str() {
            "--svg" => k += 1,
            "--all" => all = true,
            "--no-bundle" => opts.bundle = false,
            "--expand" => {
                k += 1;
                opts.expand_cap = args.get(k).and_then(|v| v.parse().ok()).ok_or("--expand needs a number")?;
            }
            a => file = Some(a.to_string()),
        }
        k += 1;
    }
    let file = file.ok_or("missing architecture file")?;
    let arch = arch::parse_file(Path::new(&file))?;
    std::fs::create_dir_all(out).map_err(|e| e.to_string())?;

    fn walk(
        pb: &arch::PbType,
        heading: &str,
        name: &str,
        all: bool,
        opts: scene::Options,
        out: &str,
        count: &mut usize,
    ) -> Result<(), String> {
        let modes: Vec<Option<usize>> = if pb.modes.is_empty() {
            vec![None]
        } else if all {
            (0..pb.modes.len()).map(Some).collect()
        } else {
            vec![Some(0)]
        };
        for m in modes {
            let (h, n) = match m {
                Some(mi) if pb.modes.len() > 1 => (
                    format!("{heading} (mode {})", pb.modes[mi].name),
                    format!("{name}.{}", pb.modes[mi].name),
                ),
                _ => (heading.to_string(), name.to_string()),
            };
            let s = scene::Scene::build(pb, m, opts, &std::sync::atomic::AtomicBool::new(false));
            let failed = s.nets.iter().filter(|n| n.failed).count();
            let file = format!("{out}/{}.svg", n.replace(['/', ' '], "_"));
            std::fs::write(&file, svg::render(&s, &h)).map_err(|e| e.to_string())?;
            println!(
                "{file}: {} blocks, {} nets, {:.0} ms{}{}",
                s.nodes.len(),
                s.nets.len(),
                s.route_ms,
                if failed > 0 { format!(", {failed} UNROUTED") } else { String::new() },
                if s.warnings.is_empty() { String::new() } else { format!(", {} warnings", s.warnings.len()) }
            );
            *count += 1;
            if all {
                if let Some(mi) = m {
                    for c in &pb.modes[mi].children {
                        if !c.is_primitive() {
                            walk(c, &format!("{h} › {}", c.name), &format!("{n}__{}", c.name), all, opts, out, count)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    let mut count = 0;
    for pb in &arch.top {
        walk(pb, &pb.name, &pb.name, all, opts, out, &mut count)?;
    }
    println!("wrote {count} SVG file(s) to {out}");
    Ok(())
}
