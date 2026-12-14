//! Colours shared by the on-screen canvas and the SVG export.

use crate::arch::IcKind;
use crate::scene::NodeKind;

pub type Rgb = [u8; 3];

pub const BG: Rgb = [22, 24, 28];
pub const FRAME_FILL: Rgb = [30, 33, 39];
pub const FRAME_STROKE: Rgb = [110, 118, 132];
pub const TEXT: Rgb = [230, 232, 236];
pub const TEXT_DIM: Rgb = [160, 166, 176];
pub const WIRE: Rgb = [120, 190, 230];
pub const WIRE_CLOCK: Rgb = [225, 120, 200];
pub const WIRE_FAILED: Rgb = [235, 70, 70];

pub fn node_fill(kind: &NodeKind) -> Rgb {
    match kind {
        NodeKind::Child { primitive: false, .. } => [44, 72, 122],
        NodeKind::Child { class, .. } => match class.as_deref() {
            Some("lut") => [38, 104, 70],
            Some("flipflop") => [104, 58, 128],
            Some("memory") => [128, 88, 38],
            _ => [76, 80, 92],
        },
        NodeKind::Ic { kind, .. } => match kind {
            IcKind::Complete => [58, 58, 64],
            IcKind::Mux => [92, 82, 50],
            IcKind::Direct => [58, 58, 64],
        },
    }
}

pub fn node_stroke(kind: &NodeKind) -> Rgb {
    let f = node_fill(kind);
    [f[0].saturating_add(70), f[1].saturating_add(70), f[2].saturating_add(70)]
}

pub fn wire(clock: bool, failed: bool) -> Rgb {
    if failed {
        WIRE_FAILED
    } else if clock {
        WIRE_CLOCK
    } else {
        WIRE
    }
}

/// Approximate text width in world units (used for layout and label boxes).
pub fn text_w(s: &str, size: f32) -> f32 {
    s.chars().count() as f32 * size * 0.58
}
