//! Minimal parser for the parts of a VTR architecture XML that describe
//! tiles, sub-tiles and their equivalent sites.

use roxmltree::{Document, Node, ParsingOptions};
use std::path::Path;

#[derive(Debug, Clone)]
pub struct PinMap {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone)]
pub struct Site {
    /// Name of the top-level complex block (`<pb_type>`) this site maps to.
    pub pb_type: String,
    /// `direct` or `custom`.
    pub pin_mapping: String,
    /// `<direct from=.. to=..>` entries (only for custom pin mappings).
    pub directs: Vec<PinMap>,
}

#[derive(Debug, Clone)]
pub struct SubTile {
    pub name: String,
    pub capacity: u32,
    /// Sites in priority order (order of appearance in `<equivalent_sites>`).
    pub sites: Vec<Site>,
    /// True when the architecture has no `<sub_tile>` (older tile format)
    /// and this sub-tile was synthesised from the `<tile>` itself.
    pub implicit: bool,
}

#[derive(Debug, Clone)]
pub struct Tile {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub sub_tiles: Vec<SubTile>,
}

#[derive(Debug, Clone, Default)]
pub struct Arch {
    pub tiles: Vec<Tile>,
    /// Names of the top-level `<pb_type>`s in `<complexblocklist>`.
    pub complex_blocks: Vec<String>,
    pub warnings: Vec<String>,
}

impl Arch {
    pub fn is_defined(&self, pb_type: &str) -> bool {
        self.complex_blocks.iter().any(|c| c == pb_type)
    }

    /// Every (tile, sub_tile, priority) that can host the given pb_type.
    pub fn hosts_of(&self, pb_type: &str) -> Vec<(usize, usize, usize)> {
        let mut out = Vec::new();
        for (ti, t) in self.tiles.iter().enumerate() {
            for (si, st) in t.sub_tiles.iter().enumerate() {
                for (pi, s) in st.sites.iter().enumerate() {
                    if s.pb_type == pb_type {
                        out.push((ti, si, pi));
                    }
                }
            }
        }
        out
    }

    pub fn sub_tile_count(&self) -> usize {
        self.tiles.iter().map(|t| t.sub_tiles.len()).sum()
    }
}

fn elems<'a, 'i>(n: Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    n.children().filter(move |c| c.is_element() && c.tag_name().name() == name)
}

fn child<'a, 'i>(n: Node<'a, 'i>, name: &'static str) -> Option<Node<'a, 'i>> {
    elems(n, name).next()
}

fn attr_u32(n: Node, name: &str, default: u32) -> u32 {
    n.attribute(name)
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

fn parse_sites(n: Node, owner: &str, warnings: &mut Vec<String>) -> Vec<Site> {
    let Some(es) = child(n, "equivalent_sites") else {
        warnings.push(format!("'{owner}' has no <equivalent_sites>"));
        return Vec::new();
    };
    let sites: Vec<Site> = elems(es, "site")
        .map(|s| Site {
            pb_type: s.attribute("pb_type").unwrap_or("<missing pb_type>").to_string(),
            pin_mapping: s.attribute("pin_mapping").unwrap_or("direct").to_string(),
            directs: elems(s, "direct")
                .map(|d| PinMap {
                    from: d.attribute("from").unwrap_or("").to_string(),
                    to: d.attribute("to").unwrap_or("").to_string(),
                })
                .collect(),
        })
        .collect();
    if sites.is_empty() {
        warnings.push(format!("'{owner}' has an empty <equivalent_sites>"));
    }
    sites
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

    if root.tag_name().name() != "architecture" {
        arch.warnings.push(format!(
            "Root element is <{}>, expected <architecture>",
            root.tag_name().name()
        ));
    }
    if root.descendants().any(|n| n.tag_name().name() == "include") {
        arch.warnings
            .push("File uses xi:include; included content is not followed".into());
    }

    if let Some(cbl) = child(root, "complexblocklist") {
        arch.complex_blocks = elems(cbl, "pb_type")
            .filter_map(|n| n.attribute("name"))
            .map(String::from)
            .collect();
    } else {
        arch.warnings.push("No <complexblocklist> found".into());
    }

    if let Some(tiles) = child(root, "tiles") {
        for t in elems(tiles, "tile") {
            let name = t.attribute("name").unwrap_or("<unnamed>").to_string();
            let subs: Vec<_> = elems(t, "sub_tile").collect();
            let sub_tiles = if subs.is_empty() {
                // Pre-sub_tile tile format: equivalent_sites directly on <tile>.
                vec![SubTile {
                    name: name.clone(),
                    capacity: attr_u32(t, "capacity", 1),
                    sites: parse_sites(t, &name, &mut arch.warnings),
                    implicit: true,
                }]
            } else {
                subs.into_iter()
                    .map(|s| {
                        let sname = s.attribute("name").unwrap_or("<unnamed>").to_string();
                        SubTile {
                            sites: parse_sites(s, &format!("{name}/{sname}"), &mut arch.warnings),
                            capacity: attr_u32(s, "capacity", 1),
                            name: sname,
                            implicit: false,
                        }
                    })
                    .collect()
            };
            arch.tiles.push(Tile {
                name,
                width: attr_u32(t, "width", 1),
                height: attr_u32(t, "height", 1),
                sub_tiles,
            });
        }
    } else {
        // Very old format: each complex block is implicitly its own tile.
        arch.warnings.push(
            "No <tiles> section (legacy format): each complex block is treated as its own tile"
                .into(),
        );
        for cb in &arch.complex_blocks {
            arch.tiles.push(Tile {
                name: cb.clone(),
                width: 1,
                height: 1,
                sub_tiles: vec![SubTile {
                    name: cb.clone(),
                    capacity: 1,
                    sites: vec![Site {
                        pb_type: cb.clone(),
                        pin_mapping: "direct".into(),
                        directs: Vec::new(),
                    }],
                    implicit: true,
                }],
            });
        }
    }

    for t in &arch.tiles {
        for st in &t.sub_tiles {
            for s in &st.sites {
                if !arch.complex_blocks.is_empty() && !arch.is_defined(&s.pb_type) {
                    arch.warnings.push(format!(
                        "{}/{}: site pb_type '{}' is not a top-level pb_type in <complexblocklist>",
                        t.name, st.name, s.pb_type
                    ));
                }
            }
        }
    }

    Ok(arch)
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<architecture>
      <tiles>
        <tile name="io_tile"><sub_tile name="io" capacity="8">
          <equivalent_sites>
            <site pb_type="io_a" pin_mapping="custom"><direct from="io.in" to="io_a.in"/></site>
            <site pb_type="io_b"/>
          </equivalent_sites></sub_tile></tile>
        <tile name="old" capacity="2"><equivalent_sites><site pb_type="clb"/></equivalent_sites></tile>
      </tiles>
      <complexblocklist><pb_type name="io_a"/><pb_type name="io_b"/><pb_type name="clb"/><pb_type name="dsp"/></complexblocklist>
    </architecture>"#;

    #[test]
    fn parses_sub_tiles_and_legacy_tiles() {
        let a = parse_str(XML).unwrap();
        assert_eq!(a.tiles.len(), 2);
        let io = &a.tiles[0].sub_tiles[0];
        assert_eq!(io.capacity, 8);
        assert_eq!(io.sites.len(), 2);
        assert_eq!(io.sites[0].pin_mapping, "custom");
        assert_eq!(io.sites[0].directs.len(), 1);
        assert_eq!(io.sites[1].pin_mapping, "direct");
        let old = &a.tiles[1].sub_tiles[0];
        assert!(old.implicit);
        assert_eq!(old.capacity, 2);
        assert_eq!(a.complex_blocks.len(), 4);
        assert!(a.warnings.is_empty(), "{:?}", a.warnings);
        assert_eq!(a.hosts_of("clb"), vec![(1, 0, 0)]);
    }
}

#[cfg(test)]
mod sweep {
    /// `ARCH_SWEEP=file1:file2 cargo test sweep -- --nocapture`
    #[test]
    fn sweep() {
        let Ok(list) = std::env::var("ARCH_SWEEP") else { return };
        for f in list.split(':').filter(|s| !s.is_empty()) {
            match super::parse_file(std::path::Path::new(f)) {
                Ok(a) => {
                    let g = crate::graph::Graph::build(&a, Default::default());
                    println!("OK  {f}: {} tiles, {} nodes, {} edges, {} warn", a.tiles.len(), g.nodes.len(), g.edges.len(), a.warnings.len());
                }
                Err(e) => println!("ERR {f}: {e}"),
            }
        }
    }
}
