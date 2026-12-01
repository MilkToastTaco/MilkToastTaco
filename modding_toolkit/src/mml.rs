//! Data-driven MML node definitions, visual graph data, and the first MML subset.
//!
//! The initial language slice deliberately supports event blocks and connected
//! print statements only. Import rejects syntax it cannot represent in the
//! graph, so saving never silently discards hand-written code.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;

pub const NODE_DEFINITIONS_XML: &str = include_str!("../../data/mmt/mml_editor/nodes.xml");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinType {
    Exec,
    String,
    Number,
    Boolean,
    Object,
}

impl PinType {
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "exec" | "execution" => Some(Self::Exec),
            "string" | "str" => Some(Self::String),
            "number" | "float" | "int" => Some(Self::Number),
            "boolean" | "bool" => Some(Self::Boolean),
            "object" => Some(Self::Object),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Exec => "exec",
            Self::String => "string",
            Self::Number => "number",
            Self::Boolean => "boolean",
            Self::Object => "object",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinDirection {
    Input,
    Output,
}

impl PinDirection {
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "input" | "in" => Some(Self::Input),
            "output" | "out" => Some(Self::Output),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeRole {
    Event,
    Statement,
    Value,
}

impl NodeRole {
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "event" => Some(Self::Event),
            "statement" => Some(Self::Statement),
            "value" => Some(Self::Value),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinDefinition {
    pub id: String,
    pub label: String,
    pub direction: PinDirection,
    pub pin_type: PinType,
    pub default: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PropertyDefinition {
    pub id: String,
    pub label: String,
    pub value_type: PinType,
    pub default: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeDefinition {
    pub id: String,
    pub title: String,
    pub category: String,
    pub description: String,
    pub role: NodeRole,
    pub code_template: String,
    pub pins: Vec<PinDefinition>,
    pub properties: Vec<PropertyDefinition>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeLibrary {
    pub definitions: Vec<NodeDefinition>,
}

impl NodeLibrary {
    /// Parse the XML catalogue that defines available node shapes and code templates.
    pub fn from_xml(xml: &str) -> Result<Self, String> {
        let document = roxmltree::Document::parse(xml)
            .map_err(|error| format!("invalid MML node definitions XML: {error}"))?;
        let root = document.root_element();
        if !root.has_tag_name("mml_nodes") {
            return Err("MML node definitions must use an <mml_nodes> root".to_string());
        }

        let mut definitions = Vec::new();
        let mut ids = HashSet::new();
        for node in root.children().filter(|child| child.has_tag_name("node")) {
            let id = required_attribute(node, "id")?;
            if !ids.insert(id.clone()) {
                return Err(format!("duplicate MML node id '{id}'"));
            }
            let role = NodeRole::parse(required_attribute(node, "role")?.as_str())
                .ok_or_else(|| format!("node '{id}' has an unknown role"))?;
            let mut pins = Vec::new();
            let mut pin_ids = HashSet::new();
            for pin in node.children().filter(|child| child.has_tag_name("pin")) {
                let pin_id = required_attribute(pin, "id")?;
                if !pin_ids.insert(pin_id.clone()) {
                    return Err(format!("node '{id}' has duplicate pin id '{pin_id}'"));
                }
                let direction = PinDirection::parse(required_attribute(pin, "direction")?.as_str())
                    .ok_or_else(|| format!("pin '{id}.{pin_id}' has an unknown direction"))?;
                let pin_type = PinType::parse(required_attribute(pin, "type")?.as_str())
                    .ok_or_else(|| format!("pin '{id}.{pin_id}' has an unknown type"))?;
                pins.push(PinDefinition {
                    label: pin.attribute("label").unwrap_or(&pin_id).to_string(),
                    id: pin_id,
                    direction,
                    pin_type,
                    default: pin.attribute("default").map(str::to_string),
                });
            }

            let mut properties = Vec::new();
            let mut property_ids = HashSet::new();
            for property in node
                .children()
                .filter(|child| child.has_tag_name("property"))
            {
                let property_id = required_attribute(property, "id")?;
                if !property_ids.insert(property_id.clone()) {
                    return Err(format!(
                        "node '{id}' has duplicate property id '{property_id}'"
                    ));
                }
                let value_type = PinType::parse(required_attribute(property, "type")?.as_str())
                    .ok_or_else(|| format!("property '{id}.{property_id}' has an unknown type"))?;
                if value_type == PinType::Exec {
                    return Err(format!(
                        "property '{id}.{property_id}' cannot have execution type"
                    ));
                }
                properties.push(PropertyDefinition {
                    label: property
                        .attribute("label")
                        .unwrap_or(&property_id)
                        .to_string(),
                    id: property_id,
                    value_type,
                    default: property
                        .attribute("default")
                        .unwrap_or_default()
                        .to_string(),
                });
            }

            definitions.push(NodeDefinition {
                id,
                title: node
                    .attribute("title")
                    .unwrap_or("Unnamed Node")
                    .to_string(),
                category: node.attribute("category").unwrap_or("Other").to_string(),
                description: node
                    .attribute("description")
                    .unwrap_or_default()
                    .to_string(),
                role,
                code_template: node.attribute("code").unwrap_or_default().to_string(),
                pins,
                properties,
            });
        }

        if definitions.is_empty() {
            return Err("MML node definitions contain no <node> entries".to_string());
        }
        Ok(Self { definitions })
    }

    /// Load node definitions from an XML file.
    pub fn from_file(path: &Path) -> Result<Self, String> {
        let xml = fs::read_to_string(path).map_err(|error| {
            format!("cannot read node definitions '{}': {error}", path.display())
        })?;
        Self::from_xml(&xml)
    }

    pub fn get(&self, id: &str) -> Option<&NodeDefinition> {
        self.definitions.iter().find(|node| node.id == id)
    }

    pub fn pin<'a>(
        &'a self,
        node_id: &str,
        pin_id: &str,
    ) -> Option<(&'a NodeDefinition, &'a PinDefinition)> {
        let node = self.get(node_id)?;
        let pin = node.pins.iter().find(|pin| pin.id == pin_id)?;
        Some((node, pin))
    }
}

fn required_attribute(node: roxmltree::Node<'_, '_>, name: &str) -> Result<String, String> {
    node.attribute(name)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            format!(
                "MML node definition <{}> is missing '{name}'",
                node.tag_name().name()
            )
        })
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NodePosition {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GraphNode {
    pub instance_id: u64,
    pub definition_id: String,
    pub position: NodePosition,
    pub properties: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connection {
    pub from_node: u64,
    pub from_pin: String,
    pub to_node: u64,
    pub to_pin: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MmlGraph {
    pub nodes: Vec<GraphNode>,
    pub connections: Vec<Connection>,
    next_instance_id: u64,
}

impl MmlGraph {
    pub fn add_node(
        &mut self,
        library: &NodeLibrary,
        definition_id: &str,
        position: NodePosition,
    ) -> Result<u64, String> {
        let definition = library
            .get(definition_id)
            .ok_or_else(|| format!("unknown node definition '{definition_id}'"))?;
        let instance_id = self.next_instance_id;
        self.next_instance_id += 1;
        let properties = definition
            .properties
            .iter()
            .map(|property| (property.id.clone(), property.default.clone()))
            .collect();
        self.nodes.push(GraphNode {
            instance_id,
            definition_id: definition.id.clone(),
            position,
            properties,
        });
        Ok(instance_id)
    }

    /// Connect compatible output and input pins, replacing any existing wire on the input.
    pub fn connect(
        &mut self,
        library: &NodeLibrary,
        from_node: u64,
        from_pin: &str,
        to_node: u64,
        to_pin: &str,
    ) -> Result<(), String> {
        let source = self
            .nodes
            .iter()
            .find(|node| node.instance_id == from_node)
            .ok_or_else(|| format!("source node {from_node} does not exist"))?;
        let target = self
            .nodes
            .iter()
            .find(|node| node.instance_id == to_node)
            .ok_or_else(|| format!("target node {to_node} does not exist"))?;
        let (_, source_pin) = library
            .pin(&source.definition_id, from_pin)
            .ok_or_else(|| format!("source pin '{from_pin}' does not exist"))?;
        let (_, target_pin) = library
            .pin(&target.definition_id, to_pin)
            .ok_or_else(|| format!("target pin '{to_pin}' does not exist"))?;
        if source_pin.direction != PinDirection::Output
            || target_pin.direction != PinDirection::Input
        {
            return Err("wires must connect an output pin to an input pin".to_string());
        }
        if source_pin.pin_type != target_pin.pin_type {
            return Err(format!(
                "cannot connect {} to {}",
                source_pin.pin_type.as_str(),
                target_pin.pin_type.as_str()
            ));
        }
        if from_node == to_node {
            return Err("a node cannot connect to itself".to_string());
        }

        self.connections
            .retain(|wire| !(wire.to_node == to_node && wire.to_pin == to_pin));
        if source_pin.pin_type == PinType::Exec {
            self.connections
                .retain(|wire| !(wire.from_node == from_node && wire.from_pin == from_pin));
        }
        self.connections.push(Connection {
            from_node,
            from_pin: from_pin.to_string(),
            to_node,
            to_pin: to_pin.to_string(),
        });
        Ok(())
    }

    pub fn remove_node(&mut self, instance_id: u64) {
        self.nodes.retain(|node| node.instance_id != instance_id);
        self.connections
            .retain(|wire| wire.from_node != instance_id && wire.to_node != instance_id);
    }

    pub fn node_mut(&mut self, instance_id: u64) -> Option<&mut GraphNode> {
        self.nodes
            .iter_mut()
            .find(|node| node.instance_id == instance_id)
    }
}

/// Create a small connected example graph for a first launch of the editor.
pub fn starter_graph(library: &NodeLibrary) -> Result<MmlGraph, String> {
    let mut graph = MmlGraph::default();
    let event = graph.add_node(library, "event.on_start", NodePosition { x: 40.0, y: 55.0 })?;
    let print = graph.add_node(library, "flow.print", NodePosition { x: 350.0, y: 55.0 })?;
    let text = graph.add_node(library, "value.text", NodePosition { x: 350.0, y: 190.0 })?;
    graph.connect(library, event, "then", print, "exec_in")?;
    graph.connect(library, text, "value", print, "message")?;
    Ok(graph)
}

/// Generate MML from connected event and statement nodes.
pub fn generate_mml(graph: &MmlGraph, library: &NodeLibrary) -> Result<String, String> {
    validate_connections(graph, library)?;
    let mut output = Vec::new();
    let mut reached_statements = HashSet::new();
    let mut event_definitions = HashSet::new();

    for event in graph.nodes.iter().filter(|node| {
        library
            .get(&node.definition_id)
            .is_some_and(|definition| definition.role == NodeRole::Event)
    }) {
        let definition = definition_for(event, library)?;
        if !event_definitions.insert(&event.definition_id) {
            return Err(format!(
                "event '{}' is included more than once",
                definition.title
            ));
        }
        let header = expand_template(event, definition, &definition.code_template, graph, library)?;
        if header.contains('\n') {
            return Err(format!(
                "event node '{}' generates multiple lines",
                definition.title
            ));
        }
        let closes_block = header.trim_end().ends_with('{');
        output.push(header);

        let exec_outputs = pins_of_type(definition, PinDirection::Output, PinType::Exec);
        if exec_outputs.len() > 1 {
            return Err(format!(
                "event node '{}' has more than one execution output",
                definition.title
            ));
        }
        let Some(exec_output) = exec_outputs.first() else {
            if closes_block {
                output.push("}".to_string());
            }
            continue;
        };
        let mut current = graph
            .connections
            .iter()
            .find(|wire| wire.from_node == event.instance_id && wire.from_pin == exec_output.id);
        let mut chain = HashSet::new();
        while let Some(wire) = current {
            if !chain.insert(wire.to_node) {
                return Err("execution flow contains a cycle".to_string());
            }
            let statement = graph
                .nodes
                .iter()
                .find(|node| node.instance_id == wire.to_node)
                .ok_or_else(|| format!("wire points to missing node {}", wire.to_node))?;
            let statement_definition = definition_for(statement, library)?;
            if statement_definition.role != NodeRole::Statement {
                return Err(format!(
                    "execution wire enters non-statement node '{}'",
                    statement_definition.title
                ));
            }
            let code = expand_template(
                statement,
                statement_definition,
                &statement_definition.code_template,
                graph,
                library,
            )?;
            if code.contains('\n') {
                return Err(format!(
                    "statement node '{}' generates multiple lines",
                    statement_definition.title
                ));
            }
            output.push(format!("    {code}"));
            reached_statements.insert(statement.instance_id);

            let exec_outputs =
                pins_of_type(statement_definition, PinDirection::Output, PinType::Exec);
            if exec_outputs.len() > 1 {
                return Err(format!(
                    "statement node '{}' has more than one execution output",
                    statement_definition.title
                ));
            }
            current = exec_outputs.first().and_then(|pin| {
                graph
                    .connections
                    .iter()
                    .find(|next| next.from_node == statement.instance_id && next.from_pin == pin.id)
            });
        }
        if closes_block {
            output.push("}".to_string());
        }
    }

    for node in &graph.nodes {
        if library
            .get(&node.definition_id)
            .is_some_and(|definition| definition.role == NodeRole::Statement)
            && !reached_statements.contains(&node.instance_id)
        {
            return Err(format!(
                "statement node {} is not connected to an event",
                node.instance_id
            ));
        }
    }
    Ok(output.join("\n"))
}

fn validate_connections(graph: &MmlGraph, library: &NodeLibrary) -> Result<(), String> {
    let mut connected_inputs = HashSet::new();
    let mut connected_execution_outputs = HashSet::new();
    for wire in &graph.connections {
        if wire.from_node == wire.to_node {
            return Err("a node cannot connect to itself".to_string());
        }
        let source = graph
            .nodes
            .iter()
            .find(|node| node.instance_id == wire.from_node)
            .ok_or_else(|| format!("wire points to missing source node {}", wire.from_node))?;
        let target = graph
            .nodes
            .iter()
            .find(|node| node.instance_id == wire.to_node)
            .ok_or_else(|| format!("wire points to missing target node {}", wire.to_node))?;
        let (_, source_pin) = library
            .pin(&source.definition_id, &wire.from_pin)
            .ok_or_else(|| format!("wire uses missing source pin '{}'", wire.from_pin))?;
        let (_, target_pin) = library
            .pin(&target.definition_id, &wire.to_pin)
            .ok_or_else(|| format!("wire uses missing target pin '{}'", wire.to_pin))?;
        if source_pin.direction != PinDirection::Output
            || target_pin.direction != PinDirection::Input
            || source_pin.pin_type != target_pin.pin_type
        {
            return Err(format!(
                "wire from node {} to node {} is not type-compatible",
                wire.from_node, wire.to_node
            ));
        }
        if !connected_inputs.insert((wire.to_node, wire.to_pin.as_str())) {
            return Err(format!(
                "input pin '{}' on node {} has multiple wires",
                wire.to_pin, wire.to_node
            ));
        }
        if source_pin.pin_type == PinType::Exec
            && !connected_execution_outputs.insert((wire.from_node, wire.from_pin.as_str()))
        {
            return Err(format!(
                "execution output '{}' on node {} has multiple wires",
                wire.from_pin, wire.from_node
            ));
        }
    }
    Ok(())
}

fn definition_for<'a>(
    node: &GraphNode,
    library: &'a NodeLibrary,
) -> Result<&'a NodeDefinition, String> {
    library.get(&node.definition_id).ok_or_else(|| {
        format!(
            "node {} has unknown definition '{}'",
            node.instance_id, node.definition_id
        )
    })
}

fn pins_of_type(
    definition: &NodeDefinition,
    direction: PinDirection,
    pin_type: PinType,
) -> Vec<&PinDefinition> {
    definition
        .pins
        .iter()
        .filter(|pin| pin.direction == direction && pin.pin_type == pin_type)
        .collect()
}

fn expand_template(
    node: &GraphNode,
    definition: &NodeDefinition,
    template: &str,
    graph: &MmlGraph,
    library: &NodeLibrary,
) -> Result<String, String> {
    let mut result = String::new();
    let mut remaining = template;
    while let Some(start) = remaining.find("{{") {
        result.push_str(&remaining[..start]);
        let token_start = start + 2;
        let token_end = remaining[token_start..]
            .find("}}")
            .map(|offset| token_start + offset)
            .ok_or_else(|| format!("node '{}' has an unterminated code token", definition.title))?;
        let token = &remaining[token_start..token_end];
        let value = if let Some(pin_id) = token.strip_prefix("pin:") {
            resolve_input(
                node,
                definition,
                pin_id,
                graph,
                library,
                &mut HashSet::new(),
            )?
        } else if let Some(property_id) = token.strip_prefix("property:") {
            resolve_property(node, definition, property_id)?
        } else if let Some(property_id) = token.strip_prefix("identifier:") {
            resolve_identifier(node, definition, property_id)?
        } else {
            return Err(format!(
                "node '{}' uses unknown code token '{{{{{token}}}}}'",
                definition.title
            ));
        };
        result.push_str(&value);
        remaining = &remaining[token_end + 2..];
    }
    result.push_str(remaining);
    Ok(result)
}

fn resolve_input(
    node: &GraphNode,
    definition: &NodeDefinition,
    pin_id: &str,
    graph: &MmlGraph,
    library: &NodeLibrary,
    value_stack: &mut HashSet<u64>,
) -> Result<String, String> {
    let pin = definition
        .pins
        .iter()
        .find(|pin| pin.id == pin_id && pin.direction == PinDirection::Input)
        .ok_or_else(|| format!("node '{}' has no input pin '{pin_id}'", definition.title))?;
    if pin.pin_type == PinType::Exec {
        return Err(format!(
            "node '{}' cannot use an execution pin as a value",
            definition.title
        ));
    }

    if let Some(wire) = graph
        .connections
        .iter()
        .find(|wire| wire.to_node == node.instance_id && wire.to_pin == pin_id)
    {
        let source = graph
            .nodes
            .iter()
            .find(|source| source.instance_id == wire.from_node)
            .ok_or_else(|| format!("wire points to missing source node {}", wire.from_node))?;
        return resolve_output(source, &wire.from_pin, graph, library, value_stack);
    }
    encode_value(pin.pin_type, pin.default.as_deref().unwrap_or_default())
}

fn resolve_output(
    node: &GraphNode,
    pin_id: &str,
    graph: &MmlGraph,
    library: &NodeLibrary,
    value_stack: &mut HashSet<u64>,
) -> Result<String, String> {
    let definition = definition_for(node, library)?;
    let pin = definition
        .pins
        .iter()
        .find(|pin| pin.id == pin_id && pin.direction == PinDirection::Output)
        .ok_or_else(|| format!("node '{}' has no output pin '{pin_id}'", definition.title))?;
    if pin.pin_type == PinType::Exec {
        return Err(format!(
            "execution output from '{}' cannot be used as data",
            definition.title
        ));
    }
    if definition.role != NodeRole::Value {
        return Err(format!(
            "node '{}' does not provide a data value",
            definition.title
        ));
    }
    if !value_stack.insert(node.instance_id) {
        return Err("data flow contains a cycle".to_string());
    }
    let value = expand_template(node, definition, &definition.code_template, graph, library);
    value_stack.remove(&node.instance_id);
    value
}

fn resolve_property(
    node: &GraphNode,
    definition: &NodeDefinition,
    property_id: &str,
) -> Result<String, String> {
    let property = definition
        .properties
        .iter()
        .find(|property| property.id == property_id)
        .ok_or_else(|| {
            format!(
                "node '{}' has no property '{property_id}'",
                definition.title
            )
        })?;
    let value = node
        .properties
        .get(property_id)
        .unwrap_or(&property.default);
    encode_value(property.value_type, value)
}

fn resolve_identifier(
    node: &GraphNode,
    definition: &NodeDefinition,
    property_id: &str,
) -> Result<String, String> {
    let property = definition
        .properties
        .iter()
        .find(|property| property.id == property_id)
        .ok_or_else(|| {
            format!(
                "node '{}' has no property '{property_id}'",
                definition.title
            )
        })?;
    let value = node
        .properties
        .get(property_id)
        .unwrap_or(&property.default)
        .trim();
    if is_valid_mml_identifier(value) {
        Ok(value.to_string())
    } else {
        Err(format!("'{value}' is not a valid MML variable name"))
    }
}

fn is_valid_mml_identifier(value: &str) -> bool {
    let mut characters = value.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_')
        || !characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
    {
        return false;
    }
    !matches!(
        value,
        "let"
            | "set"
            | "const"
            | "function"
            | "if"
            | "else"
            | "while"
            | "for"
            | "in"
            | "return"
            | "break"
            | "continue"
            | "on"
            | "true"
            | "false"
            | "nil"
            | "and"
            | "or"
            | "not"
    )
}

fn encode_value(value_type: PinType, value: &str) -> Result<String, String> {
    match value_type {
        PinType::Exec => Err("execution pins do not carry values".to_string()),
        PinType::String => Ok(format!("\"{}\"", escape_string(value))),
        PinType::Number => {
            let number = value
                .trim()
                .parse::<f64>()
                .map_err(|_| format!("'{value}' is not a valid number"))?;
            if !number.is_finite() {
                return Err(format!("'{value}' is not a finite number"));
            }
            Ok(value.trim().to_string())
        }
        PinType::Boolean => match value.trim().to_ascii_lowercase().as_str() {
            "true" => Ok("true".to_string()),
            "false" => Ok("false".to_string()),
            _ => Err(format!("'{value}' is not a valid boolean")),
        },
        PinType::Object => {
            if !value.is_empty()
                && value
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
            {
                Ok(value.to_string())
            } else {
                Err(format!("'{value}' is not a valid object identifier"))
            }
        }
    }
}

fn escape_string(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            other => escaped.push(other),
        }
    }
    escaped
}

/// Parse the MML subset currently editable by the visual node catalogue.
pub fn parse_mml(source: &str, library: &NodeLibrary) -> Result<MmlGraph, String> {
    let mut graph = MmlGraph::default();
    let mut current_event: Option<(u64, String)> = None;
    let mut statement_number = 0usize;
    let mut event_number = 0usize;

    for (line_index, raw_line) in source.lines().enumerate() {
        let line_number = line_index + 1;
        if raw_line.trim().is_empty() {
            continue;
        }
        if raw_line.trim() == "}" {
            if current_event.take().is_none() {
                return Err(format!("line {line_number}: unexpected closing brace"));
            }
            continue;
        }
        if !raw_line.starts_with(char::is_whitespace) {
            let event_definition = library.definitions.iter().find(|definition| {
                definition.role == NodeRole::Event
                    && (definition.code_template == raw_line.trim()
                        || (definition.id == "event.on_start" && raw_line.trim() == "on_start:"))
            });
            let definition = event_definition.ok_or_else(|| {
                format!("line {line_number}: unsupported MML event or top-level statement")
            })?;
            let event_id = graph.add_node(
                library,
                &definition.id,
                NodePosition {
                    x: 35.0,
                    y: 45.0 + event_number as f32 * 170.0,
                },
            )?;
            event_number += 1;
            let output = pins_of_type(definition, PinDirection::Output, PinType::Exec)
                .first()
                .ok_or_else(|| {
                    format!(
                        "line {line_number}: event '{}' has no execution output",
                        definition.title
                    )
                })?
                .id
                .clone();
            current_event = Some((event_id, output));
            statement_number = 0;
            continue;
        }

        if !raw_line.starts_with("    ") || raw_line.starts_with("     ") {
            return Err(format!(
                "line {line_number}: expected exactly four spaces before a statement"
            ));
        }
        let (event_id, mut tail_pin) = current_event
            .clone()
            .ok_or_else(|| format!("line {line_number}: statement has no preceding event"))?;
        let code = raw_line.trim_start();

        let parsed = library
            .definitions
            .iter()
            .filter(|definition| definition.role == NodeRole::Statement)
            .find_map(|definition| {
                capture_template(&definition.code_template, code).and_then(|capture| {
                    let token = template_tokens(&definition.code_template)
                        .into_iter()
                        .next()?;
                    Some((definition, token, capture))
                })
            })
            .ok_or_else(|| format!("line {line_number}: unsupported MML statement"))?;
        let (statement_definition, token, raw_value) = parsed;
        let pin_id = token.strip_prefix("pin:").ok_or_else(|| {
            format!("line {line_number}: statement template must use an input pin")
        })?;
        let input_pin = statement_definition
            .pins
            .iter()
            .find(|pin| pin.id == pin_id && pin.direction == PinDirection::Input)
            .ok_or_else(|| format!("line {line_number}: '{}' is not an input pin", pin_id))?;
        if input_pin.pin_type != PinType::String {
            return Err(format!(
                "line {line_number}: importing '{}' values is not supported yet",
                input_pin.pin_type.as_str()
            ));
        }
        let value = parse_string_literal(&raw_value)
            .map_err(|error| format!("line {line_number}: {error}"))?;
        let statement_id = graph.add_node(
            library,
            &statement_definition.id,
            NodePosition {
                x: 345.0,
                y: 45.0 + statement_number as f32 * 145.0,
            },
        )?;
        let value_definition = library
            .definitions
            .iter()
            .find(|definition| {
                definition.role == NodeRole::Value
                    && definition.pins.iter().any(|pin| {
                        pin.direction == PinDirection::Output && pin.pin_type == input_pin.pin_type
                    })
                    && definition
                        .properties
                        .iter()
                        .any(|property| property.value_type == input_pin.pin_type)
            })
            .ok_or_else(|| {
                format!(
                    "line {line_number}: no value node can provide a {}",
                    input_pin.pin_type.as_str()
                )
            })?;
        let value_id = graph.add_node(
            library,
            &value_definition.id,
            NodePosition {
                x: 70.0,
                y: 120.0 + statement_number as f32 * 145.0,
            },
        )?;
        if let Some(property) = value_definition
            .properties
            .iter()
            .find(|property| property.value_type == input_pin.pin_type)
        {
            if let Some(value_node) = graph.node_mut(value_id) {
                value_node.properties.insert(property.id.clone(), value);
            }
        }
        let value_pin = value_definition
            .pins
            .iter()
            .find(|pin| pin.direction == PinDirection::Output && pin.pin_type == input_pin.pin_type)
            .ok_or_else(|| {
                format!(
                    "line {line_number}: value node '{}' has no compatible output",
                    value_definition.title
                )
            })?
            .id
            .clone();

        let exec_input = pins_of_type(statement_definition, PinDirection::Input, PinType::Exec)
            .first()
            .ok_or_else(|| {
                format!(
                    "line {line_number}: statement '{}' has no execution input",
                    statement_definition.title
                )
            })?
            .id
            .clone();
        graph.connect(library, event_id, &tail_pin, statement_id, &exec_input)?;
        graph.connect(library, value_id, &value_pin, statement_id, pin_id)?;
        tail_pin = pins_of_type(statement_definition, PinDirection::Output, PinType::Exec)
            .first()
            .ok_or_else(|| {
                format!(
                    "line {line_number}: statement '{}' has no execution output",
                    statement_definition.title
                )
            })?
            .id
            .clone();
        current_event = Some((statement_id, tail_pin));
        statement_number += 1;
    }

    Ok(graph)
}

fn template_tokens(template: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let token_start = start + 2;
        let Some(end) = rest[token_start..].find("}}") else {
            break;
        };
        tokens.push(rest[token_start..token_start + end].to_string());
        rest = &rest[token_start + end + 2..];
    }
    tokens
}

fn capture_template(template: &str, source: &str) -> Option<String> {
    if template_tokens(template).len() != 1 {
        return (template == source).then(String::new);
    }
    let token_start = template.find("{{")?;
    let token_end = template[token_start + 2..]
        .find("}}")
        .map(|offset| token_start + 2 + offset)?;
    let prefix = &template[..token_start];
    let suffix = &template[token_end + 2..];
    let body = source.strip_prefix(prefix)?.strip_suffix(suffix)?;
    Some(body.to_string())
}

fn parse_string_literal(source: &str) -> Result<String, String> {
    let chars = source.chars().collect::<Vec<_>>();
    if chars.len() < 2 || chars[0] != '"' || *chars.last().unwrap_or(&'\0') != '"' {
        return Err("only double-quoted string values can be imported".to_string());
    }

    let mut value = String::new();
    let mut index = 1;
    while index + 1 < chars.len() {
        let ch = chars[index];
        if ch != '\\' {
            if ch == '"' {
                return Err("string contains an unescaped double quote".to_string());
            }
            value.push(ch);
            index += 1;
            continue;
        }
        index += 1;
        if index >= chars.len() - 1 {
            return Err("string ends with an incomplete escape".to_string());
        }
        match chars[index] {
            '\\' => value.push('\\'),
            '"' => value.push('"'),
            'n' => value.push('\n'),
            'r' => value.push('\r'),
            't' => value.push('\t'),
            other => return Err(format!("unsupported string escape '\\{other}'")),
        }
        index += 1;
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library() -> NodeLibrary {
        NodeLibrary::from_xml(NODE_DEFINITIONS_XML).expect("built-in node definitions parse")
    }

    #[test]
    fn loads_xml_node_definitions_and_starter_graph() {
        let library = library();
        assert!(library.definitions.len() >= 60);
        let graph = starter_graph(&library).unwrap();
        assert_eq!(
            generate_mml(&graph, &library).unwrap(),
            "on mod.load {\n    print(\"Hello from MTT!\")\n}"
        );
    }

    #[test]
    fn generates_typed_nodes_and_imports_brace_style_events() {
        let library = library();
        let mut graph = MmlGraph::default();
        let event = graph
            .add_node(&library, "event.on_start", NodePosition::default())
            .unwrap();
        let define = graph
            .add_node(&library, "flow.let_number", NodePosition::default())
            .unwrap();
        graph
            .node_mut(define)
            .unwrap()
            .properties
            .insert("name".to_string(), "score_1".to_string());
        graph
            .connect(&library, event, "then", define, "exec_in")
            .unwrap();
        let add = graph
            .add_node(&library, "value.add", NodePosition::default())
            .unwrap();
        graph
            .connect(&library, add, "value", define, "value")
            .unwrap();
        assert_eq!(
            generate_mml(&graph, &library).unwrap(),
            "on mod.load {\n    let score_1 = (0 + 0)\n}"
        );

        let imported = parse_mml("on mod.load {\n    print(\"Ready\")\n}\n", &library).unwrap();
        assert_eq!(
            generate_mml(&imported, &library).unwrap(),
            "on mod.load {\n    print(\"Ready\")\n}"
        );
    }

    #[test]
    fn imports_legacy_event_header() {
        let library = library();
        let graph = parse_mml("on_start:\n    print(\"Old script\")\n", &library).unwrap();
        assert_eq!(
            generate_mml(&graph, &library).unwrap(),
            "on mod.load {\n    print(\"Old script\")\n}"
        );
    }

    #[test]
    fn rejects_invalid_variable_names_in_node_properties() {
        let library = library();
        let mut graph = MmlGraph::default();
        let event = graph
            .add_node(&library, "event.on_start", NodePosition::default())
            .unwrap();
        let define = graph
            .add_node(&library, "flow.let_number", NodePosition::default())
            .unwrap();
        graph
            .node_mut(define)
            .unwrap()
            .properties
            .insert("name".to_string(), "not a name".to_string());
        graph
            .connect(&library, event, "then", define, "exec_in")
            .unwrap();
        assert!(generate_mml(&graph, &library)
            .unwrap_err()
            .contains("not a valid MML variable name"));
    }

    #[test]
    fn every_catalogue_node_has_a_valid_default_template() {
        let library = library();
        for definition in &library.definitions {
            match definition.role {
                NodeRole::Event => {
                    let mut graph = MmlGraph::default();
                    graph
                        .add_node(&library, &definition.id, NodePosition::default())
                        .unwrap();
                    let source = generate_mml(&graph, &library).unwrap();
                    assert!(
                        source.starts_with("on ") && source.ends_with("\n}"),
                        "event '{}' generated invalid block: {source}",
                        definition.id
                    );
                }
                NodeRole::Statement => {
                    let mut graph = MmlGraph::default();
                    let event = graph
                        .add_node(&library, "event.on_start", NodePosition::default())
                        .unwrap();
                    let statement = graph
                        .add_node(&library, &definition.id, NodePosition::default())
                        .unwrap();
                    graph
                        .connect(&library, event, "then", statement, "exec_in")
                        .unwrap();
                    let source = generate_mml(&graph, &library).unwrap();
                    assert!(
                        !source.contains("{{") && source.starts_with("on "),
                        "statement '{}' generated invalid source: {source}",
                        definition.id
                    );
                }
                NodeRole::Value => {
                    let mut graph = MmlGraph::default();
                    let node_id = graph
                        .add_node(&library, &definition.id, NodePosition::default())
                        .unwrap();
                    let node = graph
                        .nodes
                        .iter()
                        .find(|node| node.instance_id == node_id)
                        .unwrap();
                    let source = expand_template(
                        node,
                        definition,
                        &definition.code_template,
                        &graph,
                        &library,
                    )
                    .unwrap();
                    assert!(
                        !source.is_empty(),
                        "value '{}' generated no source",
                        definition.id
                    );
                }
            }
        }
    }

    #[test]
    fn imports_generated_code_and_roundtrips_escaped_text() {
        let library = library();
        let source = "on_start:\n    print(\"Hello, \\\\\\\"taco\\\\\\\"!\\\\n\")";
        let graph = parse_mml(source, &library).unwrap();
        assert_eq!(
            generate_mml(&graph, &library).unwrap(),
            "on mod.load {\n    print(\"Hello, \\\\\\\"taco\\\\\\\"!\\\\n\")\n}"
        );
    }

    #[test]
    fn rejects_incompatible_pins_without_mutating_the_graph() {
        let library = library();
        let mut graph = starter_graph(&library).unwrap();
        let before = graph.connections.clone();
        let event = graph.nodes[0].instance_id;
        let text = graph.nodes[2].instance_id;
        assert!(graph
            .connect(&library, event, "then", text, "value")
            .is_err());
        assert_eq!(graph.connections, before);
    }

    #[test]
    fn refuses_unsupported_source_instead_of_dropping_it() {
        let error = parse_mml("on_start:\n    do_something()", &library()).unwrap_err();
        assert!(error.contains("unsupported MML statement"));
    }

    #[test]
    fn refuses_malformed_string_quotes() {
        let error = parse_mml("on_start:\n    print(\"bad \"quote\")", &library()).unwrap_err();
        assert!(error.contains("unescaped double quote"));
    }

    #[test]
    fn refuses_unconnected_statement_nodes_during_export() {
        let library = library();
        let mut graph = MmlGraph::default();
        graph
            .add_node(&library, "flow.print", NodePosition { x: 0.0, y: 0.0 })
            .unwrap();
        assert!(generate_mml(&graph, &library)
            .unwrap_err()
            .contains("not connected to an event"));
    }

    #[test]
    fn refuses_ambiguous_connections_during_export() {
        let library = library();
        let mut graph = starter_graph(&library).unwrap();
        graph.connections.push(graph.connections[1].clone());
        assert!(generate_mml(&graph, &library)
            .unwrap_err()
            .contains("multiple wires"));
    }
}
