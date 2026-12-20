//! Abstract Syntax Tree for the PACT audio DSP language.
use crate::diag::Span;
use pact_spec::{ParamCurve, ParamKind, PluginCategory, TelemetryKind};

#[derive(Debug, Clone)]
pub struct Program {
    pub plugin: PluginHeader,
    pub params: Vec<ParamDecl>,
    pub telemetry: Vec<TelemetryDecl>,
    pub state: Vec<FieldDecl>,
    pub voice: Option<VoiceBlock>,
    pub functions: Vec<FnDecl>,
    pub tools: Vec<ToolDecl>,
    pub views: Vec<ViewDecl>,
}

#[derive(Debug, Clone)]
pub struct PluginHeader {
    pub name: String,
    pub id: String,
    pub vendor: String,
    pub version: String,
    pub description: String,
    pub category: PluginCategory,
    pub voices: Option<u32>,
    pub inputs: Option<u32>,
    pub outputs: Option<u32>,
    pub latency: u32,
    pub tail: u32,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ParamDecl {
    pub name: String,
    pub display_name: String,
    pub group: String,
    pub unit: String,
    pub kind: ParamKind,
    pub min: f64,
    pub max: f64,
    pub default: f64,
    pub curve: ParamCurve,
    pub labels: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TelemetryDecl {
    pub name: String,
    pub display_name: String,
    pub kind: TelemetryKind,
    pub len: u32,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DspType {
    Svf,
    OnePole,
    Biquad,
    Adsr,
    Smooth,
    EnvFollower,
    Delay(u32),
    Allpass(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldType {
    F32,
    I32,
    Bool,
    ArrayF32(u32),
    Dsp(DspType),
}

#[derive(Debug, Clone)]
pub struct FieldDecl {
    pub name: String,
    pub ty: FieldType,
    pub init: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct VoiceBlock {
    pub fields: Vec<FieldDecl>,
    pub on_note: Option<FnDecl>,
    pub render: FnDecl,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValueType {
    F32,
    I32,
    Bool,
    Stereo,
    Note,
    Unit,
}

#[derive(Debug, Clone)]
pub struct FnParam {
    pub name: String,
    pub ty: ValueType,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FnDecl {
    pub name: String,
    pub params: Vec<FnParam>,
    pub ret: ValueType,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ToolDecl {
    pub name: String,
    pub description: String,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ViewDecl {
    pub id: String,
    pub title: String,
    pub root: ViewStmt,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum ViewStmt {
    Row {
        gap: f32,
        children: Vec<ViewStmt>,
        span: Span,
    },
    Col {
        gap: f32,
        children: Vec<ViewStmt>,
        span: Span,
    },
    Grid {
        cols: u32,
        gap: f32,
        children: Vec<ViewStmt>,
        span: Span,
    },
    Group {
        title: String,
        children: Vec<ViewStmt>,
        span: Span,
    },
    Knob {
        param: String,
        label: Option<String>,
        span: Span,
    },
    Fader {
        param: String,
        label: Option<String>,
        span: Span,
    },
    Toggle {
        param: String,
        label: Option<String>,
        span: Span,
    },
    Select {
        param: String,
        label: Option<String>,
        span: Span,
    },
    Meter {
        telemetry: String,
        label: Option<String>,
        span: Span,
    },
    Scope {
        telemetry: String,
        label: Option<String>,
        span: Span,
    },
    Button {
        tool: String,
        label: String,
        span: Span,
    },
    Label {
        text: String,
        span: Span,
    },
    Spacer {
        size: f32,
        span: Span,
    },
}

#[derive(Debug, Clone)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub tail: Option<Box<Expr>>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum AssignOp {
    Assign,
    Add,
    Sub,
    Mul,
    Div,
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Let {
        name: String,
        ty: Option<ValueType>,
        value: Expr,
        span: Span,
    },
    Assign {
        name: String,
        op: AssignOp,
        value: Expr,
        span: Span,
    },
    IndexAssign {
        name: String,
        index: Expr,
        op: AssignOp,
        value: Expr,
        span: Span,
    },
    If {
        cond: Expr,
        then_block: Block,
        else_block: Option<Block>,
        span: Span,
    },
    For {
        var: String,
        start: Expr,
        end: Expr,
        body: Block,
        span: Span,
    },
    Return {
        value: Option<Expr>,
        span: Span,
    },
    Emit {
        target: String,
        values: Vec<Expr>,
        span: Span,
    },
    Expr {
        expr: Expr,
        span: Span,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Float(f64),
    Int(i64),
    Bool(bool),
    Str(String),
    Ident(String),
    Field {
        target: Box<Expr>,
        field: String,
    },
    Index {
        target: String,
        index: Box<Expr>,
    },
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Call {
        callee: String,
        args: Vec<Expr>,
    },
    MethodCall {
        target: String,
        method: String,
        args: Vec<Expr>,
    },
    Tuple(Box<Expr>, Box<Expr>),
    IfExpr {
        cond: Box<Expr>,
        then_branch: Box<Expr>,
        else_branch: Box<Expr>,
    },
}
