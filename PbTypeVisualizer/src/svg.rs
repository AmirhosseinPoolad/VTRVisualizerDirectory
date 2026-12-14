//! Render a [`Scene`] to a standalone SVG document.

use crate::arch::IcKind;
use crate::scene::{G, NodeKind, Owner, Scene};
use crate::style::{self, Rgb};
use std::fmt::Write;

fn c(rgb: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

pub fn render(scene: &Scene, heading: &str) -> String {
    let pad_l = scene
        .parent_left
        .iter()
        .map(|&p| style::text_w(&scene.pins[p].label, 11.0))
        .fold(0.0, f32::max)
        + 30.0;
    let pad_r = scene
        .parent_right
        .iter()
        .map(|&p| style::text_w(&scene.pins[p].label, 11.0))
        .fold(0.0, f32::max)
        + 30.0;
    let fw = (scene.w - 1) as f32 * G;
    let fh = (scene.h - 1) as f32 * G;
    let (vx, vy, vw, vh) = (-pad_l, -40.0, fw + pad_l + pad_r, fh + 60.0);
    let mut o = String::new();
    let _ = writeln!(
        o,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{vx} {vy} {vw} {vh}" width="{vw}" height="{vh}" font-family="DejaVu Sans, Helvetica, Arial, sans-serif">"#
    );
    let _ = writeln!(o, r#"<rect x="{vx}" y="{vy}" width="{vw}" height="{vh}" fill="{}"/>"#, c(style::BG));
    let _ = writeln!(
        o,
        r#"<rect x="0" y="0" width="{fw}" height="{fh}" rx="6" fill="{}" stroke="{}" stroke-width="1.5"/>"#,
        c(style::FRAME_FILL),
        c(style::FRAME_STROKE)
    );
    let _ = writeln!(
        o,
        r#"<text x="0" y="-14" font-size="15" font-weight="bold" fill="{}">{}</text>"#,
        c(style::TEXT),
        esc(heading)
    );

    // Nodes
    for n in &scene.nodes {
        let (x, y, w, h) = (n.x as f32 * G, n.y as f32 * G, n.w as f32 * G, n.h as f32 * G);
        let fill = c(style::node_fill(&n.kind));
        let stroke = c(style::node_stroke(&n.kind));
        match &n.kind {
            NodeKind::Child { .. } => {
                if n.stacked() {
                    for k in [2.0, 1.0] {
                        let _ = writeln!(
                            o,
                            r#"<rect x="{}" y="{}" width="{w}" height="{h}" rx="4" fill="{fill}" fill-opacity="0.5" stroke="{stroke}" stroke-opacity="0.6"/>"#,
                            x + 4.0 * k,
                            y - 4.0 * k
                        );
                    }
                }
                let _ = writeln!(o, r#"<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="4" fill="{fill}" stroke="{stroke}"/>"#);
                let _ = writeln!(
                    o,
                    r#"<text x="{}" y="{}" font-size="12" font-weight="bold" text-anchor="middle" fill="{}">{}</text>"#,
                    x + w / 2.0,
                    y + 1.45 * G,
                    c(style::TEXT),
                    esc(&n.title)
                );
                if !n.subtitle.is_empty() {
                    let _ = writeln!(
                        o,
                        r#"<text x="{}" y="{}" font-size="9" text-anchor="middle" fill="{}">{}</text>"#,
                        x + w / 2.0,
                        y + 2.45 * G,
                        c(style::TEXT_DIM),
                        esc(&n.subtitle)
                    );
                }
                for &p in &n.left {
                    let pin = &scene.pins[p];
                    let py = pin.cell.1 as f32 * G;
                    let _ = writeln!(
                        o,
                        r#"<text x="{}" y="{}" font-size="10" fill="{}">{}</text>"#,
                        x + 5.0,
                        py + 3.5,
                        c(style::TEXT),
                        esc(&pin.label)
                    );
                    if pin.clock {
                        let _ = writeln!(
                            o,
                            r#"<path d="M{x} {} L{} {py} L{x} {}" fill="none" stroke="{}"/>"#,
                            py - 3.0,
                            x + 4.0,
                            py + 3.0,
                            c(style::WIRE_CLOCK)
                        );
                    }
                }
                for &p in &n.right {
                    let pin = &scene.pins[p];
                    let _ = writeln!(
                        o,
                        r#"<text x="{}" y="{}" font-size="10" text-anchor="end" fill="{}">{}</text>"#,
                        x + w - 5.0,
                        pin.cell.1 as f32 * G + 3.5,
                        c(style::TEXT),
                        esc(&pin.label)
                    );
                }
            }
            NodeKind::Ic { kind, ics } => {
                match kind {
                    IcKind::Mux => {
                        let _ = writeln!(
                            o,
                            r#"<path d="M{x} {y} L{} {} L{} {} L{x} {} Z" fill="{fill}" stroke="{stroke}"/>"#,
                            x + w,
                            y + h * 0.2,
                            x + w,
                            y + h * 0.8,
                            y + h
                        );
                    }
                    IcKind::Complete => {
                        let _ = writeln!(o, r#"<rect x="{x}" y="{y}" width="{w}" height="{h}" fill="{fill}" stroke="{stroke}"/>"#);
                        let _ = writeln!(
                            o,
                            r#"<path d="M{x} {y} L{} {} M{x} {} L{} {y}" stroke="{stroke}" stroke-opacity="0.6"/>"#,
                            x + w,
                            y + h,
                            y + h,
                            x + w
                        );
                    }
                    IcKind::Direct => {
                        let _ = writeln!(o, r#"<rect x="{x}" y="{y}" width="{w}" height="{h}" fill="{fill}" stroke="{stroke}"/>"#);
                    }
                }
                let label = if ics.len() > 1 { format!("{} ×{}", n.title, ics.len()) } else { n.title.clone() };
                let _ = writeln!(
                    o,
                    r#"<text x="{}" y="{}" font-size="8" text-anchor="middle" fill="{}">{}</text>"#,
                    x + w / 2.0,
                    y - 3.0,
                    c(style::TEXT_DIM),
                    esc(&label)
                );
            }
        }
    }

    // Wires
    for net in &scene.nets {
        let col = c(style::wire(net.clock, net.failed));
        for path in &net.paths {
            let pts: Vec<String> = path
                .iter()
                .map(|&(x, y)| format!("{},{}", x as f32 * G, y as f32 * G))
                .collect();
            let dash = if net.failed { r#" stroke-dasharray="4 3""# } else { "" };
            let _ = writeln!(
                o,
                r#"<polyline points="{}" fill="none" stroke="{col}" stroke-width="1.4" stroke-linejoin="round"{dash}/>"#,
                pts.join(" ")
            );
        }
        for &(x, y) in &net.junctions {
            let _ = writeln!(o, r#"<circle cx="{}" cy="{}" r="2.6" fill="{col}"/>"#, x as f32 * G, y as f32 * G);
        }
    }

    // Parent pins + labels outside the frame
    for (i, p) in scene.pins.iter().enumerate() {
        let (x, y) = (p.cell.0 as f32 * G, p.cell.1 as f32 * G);
        let col = if p.clock { style::WIRE_CLOCK } else { style::WIRE };
        let _ = writeln!(o, r#"<rect x="{}" y="{}" width="4" height="4" fill="{}"/>"#, x - 2.0, y - 2.0, c(col));
        if p.owner == Owner::Parent {
            let left = scene.parent_left.contains(&i);
            let (tx, anchor) = if left { (x - 8.0, "end") } else { (x + 8.0, "start") };
            let _ = writeln!(
                o,
                r#"<text x="{tx}" y="{}" font-size="11" text-anchor="{anchor}" fill="{}">{}</text>"#,
                y + 4.0,
                c(style::TEXT),
                esc(&p.label)
            );
        }
    }
    o.push_str("</svg>\n");
    o
}
