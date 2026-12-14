//! Parser for the `<complexblocklist>` (pb_type hierarchy) of a VTR
//! architecture XML.

use roxmltree::{Document, Node, ParsingOptions};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortKind {
    Input,
    Output,
    Clock,
}

#[derive(Debug, Clone)]
pub struct Port {
    pub name: String,
    pub kind: PortKind,
    pub num_pins: u32,
    pub equivalent: Option<String>,
    pub port_class: Option<String>,
}

impl Port {
    /// `name[N-1:0]` for buses, `name` for single bits.
    pub fn label(&self) -> String {
        if self.num_pins > 1 {
            format!("{}[{}:0]", self.name, self.num_pins - 1)
        } else {
            self.name.clone()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IcKind {
    Direct,
    Complete,
    Mux,
}

impl IcKind {
    pub fn name(self) -> &'static str {
        match self {
            IcKind::Direct => "direct",
            IcKind::Complete => "complete",
            IcKind::Mux => "mux",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Interconnect {
    pub kind: IcKind,
    pub name: String,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    /// Short descriptions of child elements (pack_pattern, delays, ...).
    pub extras: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Mode {
    pub name: String,
    pub children: Vec<PbType>,
    pub interconnect: Vec<Interconnect>,
    /// True when the pb_type has no `<mode>` and this one was synthesised.
    pub implicit: bool,
    pub disable_packing: bool,
}

#[derive(Debug, Clone)]
pub struct PbType {
    pub name: String,
    pub num_pb: u32,
    pub blif_model: Option<String>,
    pub class: Option<String>,
    pub ports: Vec<Port>,
    pub modes: Vec<Mode>,
    /// Timing / power / metadata element counts, for the details panel.
    pub annotations: Vec<String>,
}

impl PbType {
    pub fn is_primitive(&self) -> bool {
        self.modes.is_empty()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Arch {
    pub top: Vec<PbType>,
    pub warnings: Vec<String>,
}

fn elems<'a, 'i>(n: Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    n.children().filter(move |c| c.is_element() && c.tag_name().name() == name)
}

fn child<'a, 'i>(n: Node<'a, 'i>, name: &'static str) -> Option<Node<'a, 'i>> {
    elems(n, name).next()
}

fn tokens(s: Option<&str>) -> Vec<String> {
    s.unwrap_or("")
        .split_whitespace()
        .map(|t| t.trim_matches(|c| c == '{' || c == '}').to_string())
        .filter(|t| !t.is_empty())
        .collect()
}

fn parse_interconnect(n: Node) -> Vec<Interconnect> {
    n.children()
        .filter(|c| c.is_element())
        .filter_map(|c| {
            let kind = match c.tag_name().name() {
                "direct" => IcKind::Direct,
                "complete" => IcKind::Complete,
                "mux" => IcKind::Mux,
                _ => return None,
            };
            let mut extras: Vec<String> = Vec::new();
            for e in c.children().filter(|e| e.is_element()) {
                let tag = e.tag_name().name();
                let s = match tag {
                    "pack_pattern" => format!(
                        "pack_pattern {} ({} → {})",
                        e.attribute("name").unwrap_or("?"),
                        e.attribute("in_port").unwrap_or("?"),
                        e.attribute("out_port").unwrap_or("?")
                    ),
                    "delay_constant" => format!(
                        "delay_constant {} → {}: max {}",
                        e.attribute("in_port").unwrap_or("?"),
                        e.attribute("out_port").unwrap_or("?"),
                        e.attribute("max").unwrap_or("?")
                    ),
                    _ => format!("<{tag}>"),
                };
                extras.push(s);
            }
            Some(Interconnect {
                kind,
                name: c.attribute("name").unwrap_or("").to_string(),
                inputs: tokens(c.attribute("input")),
                outputs: tokens(c.attribute("output")),
                extras,
            })
        })
        .collect()
}

fn parse_pb_type(n: Node) -> PbType {
    let name = n.attribute("name").unwrap_or("<unnamed>").to_string();
    let mut ports = Vec::new();
    let mut annotations: Vec<(String, usize)> = Vec::new();
    for c in n.children().filter(|c| c.is_element()) {
        let tag = c.tag_name().name();
        let kind = match tag {
            "input" => Some(PortKind::Input),
            "output" => Some(PortKind::Output),
            "clock" => Some(PortKind::Clock),
            _ => None,
        };
        if let Some(kind) = kind {
            ports.push(Port {
                name: c.attribute("name").unwrap_or("?").to_string(),
                kind,
                num_pins: c
                    .attribute("num_pins")
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(1),
                equivalent: c.attribute("equivalent").map(String::from),
                port_class: c.attribute("port_class").map(String::from),
            });
        } else if !matches!(tag, "pb_type" | "mode" | "interconnect") {
            match annotations.iter_mut().find(|(t, _)| t == tag) {
                Some((_, k)) => *k += 1,
                None => annotations.push((tag.to_string(), 1)),
            }
        }
    }

    let mut modes: Vec<Mode> = elems(n, "mode")
        .map(|m| Mode {
            name: m.attribute("name").unwrap_or("<unnamed>").to_string(),
            children: elems(m, "pb_type").map(parse_pb_type).collect(),
            interconnect: child(m, "interconnect").map(parse_interconnect).unwrap_or_default(),
            implicit: false,
            disable_packing: m.attribute("disable_packing") == Some("true"),
        })
        .collect();
    if modes.is_empty() {
        let children: Vec<PbType> = elems(n, "pb_type").map(parse_pb_type).collect();
        let ic = child(n, "interconnect");
        if !children.is_empty() || ic.is_some() {
            modes.push(Mode {
                name: name.clone(),
                children,
                interconnect: ic.map(parse_interconnect).unwrap_or_default(),
                implicit: true,
                disable_packing: false,
            });
        }
    }

    PbType {
        num_pb: n
            .attribute("num_pb")
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(1),
        blif_model: n.attribute("blif_model").map(String::from),
        class: n.attribute("class").map(String::from),
        name,
        ports,
        modes,
        annotations: annotations
            .into_iter()
            .map(|(t, k)| if k > 1 { format!("{k} × <{t}>") } else { format!("<{t}>") })
            .collect(),
    }
}

pub fn parse_file(path: &Path) -> Result<Arch, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    parse_str(&text)
}

pub fn parse_str(text: &str) -> Result<Arch, String> {
    let opts = ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let doc = Document::parse_with_options(text, opts).map_err(|e| format!("XML error: {e}"))?;
    let root = doc.root_element();
    let mut arch = Arch::default();
    if root.descendants().any(|n| n.tag_name().name() == "include") {
        arch.warnings
            .push("File uses xi:include; included content is not followed".into());
    }
    match child(root, "complexblocklist") {
        Some(cbl) => arch.top = elems(cbl, "pb_type").map(parse_pb_type).collect(),
        None => return Err("No <complexblocklist> found in this file".into()),
    }
    Ok(arch)
}

// ------------------------------------------------------------ references

/// A parsed interconnect port reference such as `fle[9:0].in[5:0]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortRef {
    pub block: String,
    /// Inclusive (lo, hi) instance range, if given.
    pub instances: Option<(u32, u32)>,
    pub port: String,
    /// Inclusive (lo, hi) bit range, if given.
    pub bits: Option<(u32, u32)>,
}

fn split_range(s: &str) -> Result<(&str, Option<(u32, u32)>), String> {
    let Some(open) = s.find('[') else {
        return Ok((s, None));
    };
    let name = &s[..open];
    let inner = s[open + 1..].trim_end_matches(']');
    let num = |v: &str| v.trim().parse::<u32>().map_err(|_| format!("bad index '{v}' in '{s}'"));
    let range = match inner.split_once(':') {
        Some((a, b)) => {
            let (a, b) = (num(a)?, num(b)?);
            (a.min(b), a.max(b))
        }
        None => {
            let a = num(inner)?;
            (a, a)
        }
    };
    Ok((name, Some(range)))
}

pub fn parse_ref(token: &str) -> Result<PortRef, String> {
    // The instance part may itself contain '[..]', which never contains '.'.
    let dot = token
        .find('.')
        .ok_or_else(|| format!("'{token}' is not of the form block.port"))?;
    let (block, instances) = split_range(&token[..dot])?;
    let (port, bits) = split_range(&token[dot + 1..])?;
    Ok(PortRef {
        block: block.to_string(),
        instances,
        port: port.to_string(),
        bits,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refs() {
        let r = parse_ref("fle[9:0].in[5:0]").unwrap();
        assert_eq!(r.block, "fle");
        assert_eq!(r.instances, Some((0, 9)));
        assert_eq!(r.port, "in");
        assert_eq!(r.bits, Some((0, 5)));
        let r = parse_ref("clb.I").unwrap();
        assert_eq!((r.instances, r.bits), (None, None));
        let r = parse_ref("my-blk[0:3].q[2]").unwrap();
        assert_eq!(r.block, "my-blk");
        assert_eq!(r.instances, Some((0, 3)));
        assert_eq!(r.bits, Some((2, 2)));
        assert!(parse_ref("nodot").is_err());
    }

    #[test]
    fn hierarchy() {
        let a = parse_str(
            r#"<architecture><complexblocklist>
            <pb_type name="clb"><input name="I" num_pins="4"/><output name="O" num_pins="2"/><clock name="clk"/>
              <pb_type name="ble" num_pb="2">
                <input name="in" num_pins="4"/><output name="out"/><clock name="clk"/>
                <mode name="a"><pb_type name="lut" blif_model=".names" class="lut"><input name="in" num_pins="4" port_class="lut_in"/><output name="out"/><delay_matrix/></pb_type>
                  <interconnect><direct name="d" input="ble.in" output="lut.in"/></interconnect></mode>
                <mode name="b" disable_packing="true"><interconnect><direct input="ble.in[0]" output="ble.out"/></interconnect></mode>
              </pb_type>
              <interconnect><complete name="x" input="clb.I ble[1:0].out" output="ble[1:0].in"/>
              <mux name="m" input="ble[0].out ble[1].out" output="clb.O[0]"><delay_constant max="1e-9" in_port="ble[0].out ble[1].out" out_port="clb.O[0]"/></mux></interconnect>
            </pb_type></complexblocklist></architecture>"#,
        )
        .unwrap();
        let clb = &a.top[0];
        assert_eq!(clb.modes.len(), 1);
        assert!(clb.modes[0].implicit);
        assert_eq!(clb.modes[0].interconnect.len(), 2);
        assert_eq!(clb.modes[0].interconnect[0].inputs.len(), 2);
        assert_eq!(clb.modes[0].interconnect[1].extras.len(), 1);
        let ble = &clb.modes[0].children[0];
        assert_eq!(ble.num_pb, 2);
        assert_eq!(ble.modes.len(), 2);
        assert!(ble.modes[1].disable_packing);
        let lut = &ble.modes[0].children[0];
        assert!(lut.is_primitive());
        assert_eq!(lut.annotations, vec!["<delay_matrix>"]);
    }
}
