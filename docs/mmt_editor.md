# MTT Modding Toolkit: Visual MML Editor Prototype

The first MMT editor prototype is a standalone desktop window in the
`mtt_modding_toolkit` package, separate from the modding framework. From the
launcher, choose **Tools > Mod Editor** to open the normal startup screen.
From the repository root, you can also start it with:

```text
cargo run -p mtt_modding_toolkit --bin mmt
```

On first launch, choose **Open an individual MML file**, **Open an MTT Mod
folder**, or **Create new Mod**. Creating a mod asks for its name, author and
version, with optional description, MTT version requirement, release date and
licence. The folder and mod ID are generated from its name. MMT creates it in
the user's Milk Toast Taco mods folder with `moddata.xml` and starter
`assets/`, `data/` and `scripts/` folders, then opens it in Project Explorer.
An existing mod folder is never overwritten. You can also pass an `.mml` file
path or mod folder as the first command-line argument. In the editor, use
**Open File** or **Open Mod** to switch projects. Enter a path in the top bar
and choose **Load** or **Save**, or use **Save** with an empty path to choose
a destination.
Loading only accepts source that the current graph editor can represent.
Failed imports leave the graph unchanged and disable saving until a new graph
is started or a supported file is loaded, preventing an accidental overwrite.

## Current graph editor

- Add nodes from the left-hand palette and drag them around the canvas.
- Search the node library by name, category, description or ID. Nodes are
  alphabetized within collapsible categories, with a different colour for
  each category; click a row to add it.
- Right-click an empty spot on the canvas to open a node search there. Press
  Enter to add the first matching node at that spot, or Escape to close.
- Opening an MTT Mod shows its file layout in **Project Explorer**. Click any
  detected `.mml` script to switch the editor to that file.
- Use the **+** menu in Project Explorer to create a named MML script in the
  mod's `scripts/` folder. The editor adds the `.mml` extension, prevents
  overwriting an existing script, and opens the new file.
- Drag between compatible pins to connect them, or click each pin in turn.
  Start from either end. Click empty canvas or press Escape to cancel.
  Pin colours identify execution, string, number, boolean and object types.
- Select a `Text` node to edit its value in the right-hand panel.
- Select any node and press Delete to remove it and its wires.
- Press Ctrl+Z to undo, or Ctrl+Shift+Z to redo, graph edits such as adding,
  removing, moving or connecting nodes and changing node values.
- Review the generated source in the bottom panel.

Node definitions are loaded from
`data/mmt/mml_editor/nodes.xml`. Each definition specifies its role, display
information, pins, editable properties and code template. Code templates can
reference input pins as `{{pin:pin_id}}` and node properties as
`{{property:property_id}}`. The definitions are embedded at build time, so
changes to the XML require rebuilding the toolkit.

## MML nodes and generated scripts

The catalogue includes lifecycle events; print and log statements; typed
variables and collection updates; text, number, boolean and empty
array/map values; variable reads; math and comparison operators; boolean
logic; and text helpers.

Generated event blocks use the brace-style MML syntax:

```text
on mod.load {
    print("Hello from MTT!")
}
```

String values preserve quotes, backslashes, tabs and line breaks through
escaping. The importer supports event blocks and single-argument string print
or log statements; it also recognizes the earlier `on_start:` event header.
Unsupported statements or expressions are rejected rather than silently
dropped. Other generated nodes can be edited in the graph and exported, but
their source cannot yet be imported back into the graph.

The MML interpreter is in the separate `modding/` crate. The editor itself is
not connected to a running game or its event APIs.

Graph layout is not stored in `.mml`. Imported source is automatically arranged
on the canvas, and re-saving produces equivalent supported source.
