use zev_diag::Span;

#[derive(Debug, Clone)]
pub struct Comment {
    pub line: usize,
    pub col: usize,
    pub is_doc: bool,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct Program {
    pub module: Option<Vec<String>>,
    pub uses: Vec<UseDecl>,
    pub items: Vec<Item>,
    pub comments: Vec<Comment>,
}

#[derive(Debug, Clone)]
pub struct UseDecl {
    pub path: Vec<String>,
    pub group: Option<Vec<String>>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Attr {
    pub name: String,
    pub args: Vec<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum Item {
    Fn(FnDecl),
    Struct(StructDecl),
    Enum(EnumDecl),
    Trait(TraitDecl),
    Impl(ImplDecl),
    ExternBlock {
        abi: String,
        fns: Vec<FnDecl>,
        span: Span,
    },
    TypeAlias {
        is_pub: bool,
        name: String,
        ty: TypeExpr,
        span: Span,
    },
    Const {
        is_pub: bool,
        name: String,
        ty: Option<TypeExpr>,
        value: Expr,
        span: Span,
    },
}

#[derive(Debug, Clone)]
pub enum GenericParam {
    Type(String),
    Bounded { name: String, bounds: Vec<String> },
    Region(String),
}

impl GenericParam {
    pub fn type_name(&self) -> Option<&str> {
        match self {
            GenericParam::Type(n) | GenericParam::Bounded { name: n, .. } => Some(n),
            GenericParam::Region(_) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    Borrow,
    Mut,
    Move,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub intent: Intent,
    pub name: String,
    pub ty: Option<TypeExpr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Contract {
    pub is_ensures: bool,
    pub expr: Expr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FnDecl {
    pub attrs: Vec<Attr>,
    pub is_pub: bool,
    pub is_const: bool,
    pub module_name: Option<String>,
    pub name: String,
    pub generics: Vec<GenericParam>,
    pub params: Vec<Param>,
    pub ret_type: Option<TypeExpr>,
    pub contracts: Vec<Contract>,
    pub body: Option<Block>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct StructField {
    pub is_pub: bool,
    pub name: String,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct StructDecl {
    pub attrs: Vec<Attr>,
    pub is_pub: bool,
    pub name: String,
    pub generics: Vec<GenericParam>,
    pub fields: Vec<StructField>,
    pub tuple_fields: Vec<TypeExpr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct EnumVariant {
    pub name: String,
    pub payload: Vec<(Option<String>, TypeExpr)>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct EnumDecl {
    pub is_pub: bool,
    pub name: String,
    pub generics: Vec<GenericParam>,
    pub variants: Vec<EnumVariant>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TraitDecl {
    pub is_pub: bool,
    pub name: String,
    pub generics: Vec<GenericParam>,
    pub methods: Vec<FnDecl>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ImplDecl {
    pub trait_name: Option<String>,
    pub trait_args: Vec<TypeArg>,
    pub target: TypeExpr,
    pub methods: Vec<FnDecl>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum TypeExpr {
    Unit,
    Never,
    SelfType,
    Named {
        name: String,
        args: Vec<TypeArg>,
    },
    View {
        region: Option<String>,
        inner: Box<TypeExpr>,
    },
    RawPtr {
        is_mut: bool,
        inner: Box<TypeExpr>,
    },
    Array {
        elem: Box<TypeExpr>,
        len: Box<Expr>,
    },
    ErrorUnion {
        ok: Box<TypeExpr>,
        err: Box<TypeExpr>,
    },
    Tuple(Vec<TypeExpr>),
    Fn {
        params: Vec<TypeExpr>,
        ret: Box<TypeExpr>,
    },
}

#[derive(Debug, Clone)]
pub enum TypeArg {
    Type(TypeExpr),
    Int(String),
}

#[derive(Debug, Clone)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Binding {
        is_var: bool,
        is_const: bool,
        pattern: Pattern,
        ty: Option<TypeExpr>,
        value: Expr,
        span: Span,
    },
    Assign {
        target: Expr,
        op: String,
        value: Expr,
        span: Span,
    },
    Return(Option<Expr>, Span),
    Defer(Expr, Span),
    Break(Span),
    Continue(Span),
    If {
        cond: Expr,
        then_block: Block,
        else_branch: Option<Box<Stmt>>,
        span: Span,
    },
    For {
        var_name: String,
        iter: Expr,
        body: Block,
        span: Span,
    },
    While {
        cond: Expr,
        body: Block,
        span: Span,
    },
    Loop {
        body: Block,
        span: Span,
    },
    Match {
        scrutinee: Expr,
        arms: Vec<MatchArm>,
        span: Span,
    },
    Region {
        name: String,
        init: Expr,
        body: Block,
        span: Span,
    },
    Unsafe {
        body: Block,
        span: Span,
    },
    Expr(Expr, Span),
}

#[derive(Debug, Clone)]
pub enum Pattern {
    Wildcard,
    Ident(String),
    Tuple(Vec<Pattern>),
    Variant {
        path: Vec<String>,
        args: Vec<Pattern>,
    },
}

#[derive(Debug, Clone)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub body: MatchBody,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum MatchBody {
    Expr(Expr),
    Block(Block),
}

#[derive(Debug, Clone)]
pub struct CallArg {
    pub label: Option<String>,
    pub intent: Intent,
    pub value: Expr,
}

#[derive(Debug, Clone)]
pub enum FStringPart {
    Literal(String),
    Expr(Expr),
}

#[derive(Debug, Clone)]
pub enum Expr {
    Int(String),
    Float(String),
    String(String),
    FString(Vec<FStringPart>),
    Char(char),
    Bool(bool),
    Ident(String),
    SelfVal,
    SelfType,
    Tuple(Vec<Expr>),
    Array(Vec<Expr>),
    StructLit {
        name: String,
        args: Vec<TypeArg>,
        fields: Vec<(String, Expr)>,
    },
    Closure {
        params: Vec<Param>,
        ret: Option<TypeExpr>,
        body: Block,
    },
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    If {
        cond: Box<Expr>,
        then_block: Block,
        else_expr: Option<Box<Expr>>,
    },
    Block(Block),
    Unary {
        op: String,
        expr: Box<Expr>,
    },
    Binary {
        left: Box<Expr>,
        op: String,
        right: Box<Expr>,
    },
    Range {
        start: Box<Expr>,
        end: Box<Expr>,
        inclusive: bool,
    },
    Cast {
        expr: Box<Expr>,
        ty: TypeExpr,
    },
    Try(Box<Expr>),
    Field {
        obj: Box<Expr>,
        name: String,
    },
    Index {
        obj: Box<Expr>,
        index: Box<Expr>,
    },
    Call {
        callee: Box<Expr>,
        type_args: Vec<TypeArg>,
        args: Vec<CallArg>,
    },
    GenericRef {
        obj: Option<Box<Expr>>,
        name: String,
        args: Vec<TypeArg>,
    },
}
