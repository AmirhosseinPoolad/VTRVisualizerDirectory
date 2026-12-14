# VTR Architecture Visualizers

Requires Rust (cargo).

## Equivalent site visualizer

```sh
cargo run --release -p vtr_equiv_sites_viz -- path/to/arch.xml
```

## pb_type visualizer

```sh
cargo run --release -p vtr_pb_type_viz -- path/to/arch.xml
```

Export SVGs instead of opening the GUI:

```sh
cargo run --release -p vtr_pb_type_viz -- --svg out_dir path/to/arch.xml [--all]
```

The architecture file is optional; you can also open one from the GUI.
