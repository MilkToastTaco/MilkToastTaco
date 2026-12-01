# MTT Modding Toolkit: Visual MML Editor Prototype

The first MMT editor prototype is a standalone desktop window in the
`mtt_modding_toolkit` package, separate from the modding framework. From the
repository root, start it with:

```text
cargo run -p mtt_modding_toolkit --bin mmt
```

You can optionally pass an `.mml` file path as the first argument. In the
window, enter a file path in the top bar and choose **Load** or **Save**.
Loading only accepts source that the current graph editor can represent.
Failed imports leave the graph unchanged and disable saving until a new graph
is started or a supported file is loaded, preventing an accidental overwrite.

## Current graph editor

- Add nodes from the left-hand palette and drag them around the canvas.
- Drag between compatible pins to connect them, or click each pin in turn.
  Start from either end. Click empty canvas or press Escape to cancel.
  Pin colours identify execution, string, number, boolean and object types.
- Select a `Text` node to edit its value in the right-hand panel.
- Select any node and press Delete to remove it and its wires.
- Review the generated source in the bottom panel.

Node definitions are loaded from
`data/mmt/mml_editor/nodes.xml`. Each definition specifies its role, display
information, pins, editable properties and code template. Code templates can
reference input pins as `{{pin:pin_id}}` and node properties as
`{{property:property_id}}`. The definitions are embedded at build time, so
changes to the XML require rebuilding the toolkit.

## MML subset

The first supported source form is an `on_start` block containing connected
`print` statements with double-quoted string values:

```text
on_start:
    print("Hello from MTT!")
```

String values preserve quotes, backslashes, tabs and line breaks through
escaping. Statements must be indented with exactly four spaces. Other event
blocks, statements, expressions, comments, branches, loops and arbitrary
Python-like code are not supported yet; the importer reports the first
unsupported line rather than dropping it. The editor generates source only:
there is no MML runtime or game integration in this prototype.

Graph layout is not stored in `.mml`. Imported source is automatically arranged
on the canvas, and re-saving produces equivalent supported source.
