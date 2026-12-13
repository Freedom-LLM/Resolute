use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layer {
    Default,
    System,
    User,
    Project,
}

impl Layer {
    pub const FILE_LAYERS: [Layer; 3] = [Layer::System, Layer::User, Layer::Project];

    pub const OPERATOR_LAYERS: [Layer; 2] = [Layer::System, Layer::User];

    pub fn as_str(self) -> &'static str {
        match self {
            Layer::Default => "default",
            Layer::System => "system",
            Layer::User => "user",
            Layer::Project => "project",
        }
    }
}

impl fmt::Display for Layer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub layer: Layer,
    pub file: Option<PathBuf>,
    pub line: Option<usize>,
}

impl Origin {
    pub fn builtin() -> Self {
        Origin {
            layer: Layer::Default,
            file: None,
            line: None,
        }
    }

    pub fn in_file(layer: Layer, file: PathBuf, line: usize) -> Self {
        Origin {
            layer,
            file: Some(file),
            line: Some(line),
        }
    }

    pub fn describe(&self) -> String {
        match (self.layer, self.line) {
            (Layer::Default, _) => "built-in default".to_string(),
            (layer, Some(line)) => format!("{layer} config (line {line})"),
            (layer, None) => format!("{layer} config"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Scalar {
    String(String),
    Integer(i64),
    Float(f64),
    Boolean(bool),
    Datetime(String),
}

impl Scalar {
    pub fn type_name(&self) -> &'static str {
        match self {
            Scalar::String(_) => "string",
            Scalar::Integer(_) => "integer",
            Scalar::Float(_) => "float",
            Scalar::Boolean(_) => "boolean",
            Scalar::Datetime(_) => "datetime",
        }
    }

    pub fn render(&self) -> String {
        match self {
            Scalar::String(s) => format!("\"{s}\""),
            Scalar::Integer(i) => i.to_string(),
            Scalar::Float(f) => f.to_string(),
            Scalar::Boolean(b) => b.to_string(),
            Scalar::Datetime(d) => d.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Scalar(Scalar),
    Array(Vec<Node>),
    Table(Table),
}

#[allow(dead_code)]
impl Node {
    pub fn type_name(&self) -> &'static str {
        match self {
            Node::Scalar(s) => s.type_name(),
            Node::Array(_) => "array",
            Node::Table(_) => "table",
        }
    }

    pub fn as_table(&self) -> Option<&Table> {
        match self {
            Node::Table(t) => Some(t),
            _ => None,
        }
    }

    pub fn as_table_mut(&mut self) -> Option<&mut Table> {
        match self {
            Node::Table(t) => Some(t),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Node::Scalar(Scalar::String(s)) => Some(s),
            _ => None,
        }
    }

    pub fn as_integer(&self) -> Option<i64> {
        match self {
            Node::Scalar(Scalar::Integer(i)) => Some(*i),
            _ => None,
        }
    }

    pub fn as_float(&self) -> Option<f64> {
        match self {
            Node::Scalar(Scalar::Float(f)) => Some(*f),
            Node::Scalar(Scalar::Integer(i)) => Some(*i as f64),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Node]> {
        match self {
            Node::Array(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Node::Scalar(Scalar::Boolean(b)) => Some(*b),
            _ => None,
        }
    }

    pub fn render(&self) -> String {
        match self {
            Node::Scalar(s) => s.render(),
            Node::Array(items) => {
                let inner: Vec<String> = items.iter().map(Node::render).collect();
                format!("[{}]", inner.join(", "))
            }
            Node::Table(_) => "{ ... }".to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub node: Node,
    pub origin: Origin,
    pub array_intent: Option<ArrayIntent>,
    pub reference: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArrayIntent {
    Replace,
    Append,
}

impl Entry {
    pub fn new(node: Node, origin: Origin) -> Self {
        Entry {
            node,
            origin,
            array_intent: None,
            reference: None,
        }
    }

    pub fn with_array_intent(mut self, intent: ArrayIntent) -> Self {
        self.array_intent = Some(intent);
        self
    }

    pub fn replaces_default(&self) -> bool {
        self.array_intent == Some(ArrayIntent::Replace)
    }
}

pub type Table = BTreeMap<String, Entry>;

pub fn get_mut<'a>(table: &'a mut Table, path: &str) -> Option<&'a mut Entry> {
    let mut current = table;
    let mut parts = path.split('.').peekable();
    while let Some(part) = parts.next() {
        let entry = current.get_mut(part)?;
        if parts.peek().is_none() {
            return Some(entry);
        }
        current = entry.node.as_table_mut()?;
    }
    None
}

pub fn get<'a>(table: &'a Table, path: &str) -> Option<&'a Entry> {
    let mut current = table;
    let mut parts = path.split('.').peekable();
    while let Some(part) = parts.next() {
        let entry = current.get(part)?;
        if parts.peek().is_none() {
            return Some(entry);
        }
        current = entry.node.as_table()?;
    }
    None
}
