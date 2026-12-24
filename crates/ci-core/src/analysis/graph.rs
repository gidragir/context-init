//! Data of the symbol graph: what one source file refers to and declares.

use serde::{Deserialize, Serialize};

/// A name brought into a file: `use a::b::name as alias;`. A glob has the name `*`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawImport {
    /// The segments before the name.
    pub path: Vec<String>,
    pub name: String,
    pub alias: Option<String>,
}

/// How a symbol is used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EdgeKind {
    Calls,
    /// A function used as a value.
    References,
}

/// One step from an expression to the next.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    Field(String),
    Method(String),
    /// `?`, or the binding of `Some(x)` / `Ok(x)`.
    Unwrap,
    /// An element: `for x in ..`, `v[i]`, the parameter of a closure passed to a method.
    Elem,
}

/// Where the type of an expression comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Root {
    /// A type as written, without references, lifetimes, `mut`, `dyn`, `impl`: `Vec<Foo>`.
    Type(String),
    /// The value of a function call or a constant: `a::b::make`.
    Item(Vec<String>),
}

/// What is known about the type of an expression.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receiver {
    pub root: Root,
    pub steps: Vec<Step>,
}

/// How a reference names its target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RefTarget {
    /// `name(..)` or `a::b::name(..)`; the segments before the name.
    Path(Vec<String>),
    /// `receiver.name(..)`; `None` when nothing is known about the receiver.
    Method(Option<Receiver>),
}

/// A use of a name that is not yet matched to a declaration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnresolvedRef {
    /// Index of the enclosing declaration in the spans of the file.
    pub from: usize,
    pub name: String,
    pub target: RefTarget,
    pub kind: EdgeKind,
    pub line: usize,
}

/// The declared type of a field, a constant, or a function result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeFact {
    /// The struct of a field.
    pub owner: Option<String>,
    /// The span of a function or constant.
    pub span: Option<usize>,
    pub name: String,
    pub ty: String,
}

/// Everything the symbol graph takes from one file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractedReferences {
    pub imports: Vec<RawImport>,
    pub refs: Vec<UnresolvedRef>,
    pub types: Vec<TypeFact>,
}
