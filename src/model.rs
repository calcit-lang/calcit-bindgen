use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope {
    pub schema_version: u32,
    pub command: String,
    pub data: EnvelopeData,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvelopeData {
    pub interface: Document,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterfaceContract {
    Native(Document),
    Component(ComponentDocument),
}

impl InterfaceContract {
    pub fn version(&self) -> u32 {
        match self {
            Self::Native(document) => document.version,
            Self::Component(document) => document.version,
        }
    }

    pub fn package(&self) -> &str {
        match self {
            Self::Native(document) => &document.package,
            Self::Component(document) => &document.package,
        }
    }

    pub fn package_version(&self) -> &str {
        match self {
            Self::Native(document) => &document.package_version,
            Self::Component(document) => &document.package_version,
        }
    }

    pub fn declarations_len(&self) -> usize {
        match self {
            Self::Native(document) => document.declarations.len(),
            Self::Component(document) => document.declarations.len(),
        }
    }

    pub fn definitions_len(&self) -> usize {
        match self {
            Self::Native(document) => document.definitions.len(),
            Self::Component(document) => document.definitions.len(),
        }
    }

    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::Native(_) => "native",
            Self::Component(_) => "component",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentDocument {
    pub version: u32,
    pub package: String,
    pub package_version: String,
    pub declarations: Vec<Declaration>,
    pub definitions: Vec<ComponentDefinition>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentDefinition {
    pub id: String,
    pub namespace: String,
    pub name: String,
    pub doc: String,
    pub logical_schema: String,
    pub direction: ComponentDirection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invocation: Option<ComponentInvocation>,
    pub module: Option<String>,
    pub symbol: String,
    pub signature: Option<FunctionSignature>,
    pub status: DefinitionStatus,
    pub diagnostic_codes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ComponentDirection {
    Import,
    Export,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ComponentInvocation {
    Sync,
    Async,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Document {
    pub version: u32,
    pub package: String,
    pub package_version: String,
    pub declarations: Vec<Declaration>,
    pub definitions: Vec<Definition>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Declaration {
    Struct {
        id: String,
        namespace: String,
        name: String,
        type_parameters: Vec<String>,
        fields: Vec<StructField>,
    },
    Enum {
        id: String,
        namespace: String,
        name: String,
        type_parameters: Vec<String>,
        variants: Vec<EnumVariant>,
    },
    Union {
        id: String,
        namespace: String,
        name: String,
        members: Vec<Type>,
    },
}

impl Declaration {
    pub fn id(&self) -> &str {
        match self {
            Self::Struct { id, .. } | Self::Enum { id, .. } | Self::Union { id, .. } => id,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Struct { .. } => "struct",
            Self::Enum { .. } => "enum",
            Self::Union { .. } => "union",
        }
    }

    pub fn type_parameters(&self) -> &[String] {
        match self {
            Self::Struct {
                type_parameters, ..
            }
            | Self::Enum {
                type_parameters, ..
            } => type_parameters,
            Self::Union { .. } => &[],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StructField {
    pub name: String,
    #[serde(rename = "type")]
    pub type_ir: Type,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnumVariant {
    pub name: String,
    pub payload: Vec<Type>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    pub id: String,
    pub namespace: String,
    pub name: String,
    pub doc: String,
    pub logical_schema: String,
    pub signature: Option<FunctionSignature>,
    pub lowering: Lowering,
    pub status: DefinitionStatus,
    pub diagnostic_codes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DefinitionStatus {
    Supported,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FunctionSignature {
    pub parameters: Vec<Parameter>,
    pub result: Type,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parameter {
    pub position: usize,
    #[serde(rename = "type")]
    pub type_ir: Type,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Type {
    Unit,
    Bool,
    Number,
    Int8,
    Uint8,
    Int16,
    Uint16,
    Int32,
    Uint32,
    Int64,
    Uint64,
    Float32,
    Float64,
    String,
    Buffer,
    FfiResource,
    ReadableByteStream,
    List { item: Box<Type> },
    Option { item: Box<Type> },
    Result { ok: Box<Type>, error: Box<Type> },
    Struct { id: String, arguments: Vec<Type> },
    Enum { id: String, arguments: Vec<Type> },
    Union { id: String },
    TypeParameter { name: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lowering {
    pub backend: Option<String>,
    pub target: Option<String>,
    pub kind: Option<String>,
    pub symbol: Option<String>,
    pub invoke: Option<String>,
    pub transport: Option<String>,
    pub raw: String,
}
