use crate::diag::Span;

#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    I64,
    Isize,
    I32,
    I16,
    I8,
    U64,
    Usize,
    U32,
    U16,
    U8,
    F64,
    F32,
    Bool,
    Str,
    Unit,
    Struct(String),
    Enum(String),
    TypeParam(String),
    Vec(Box<Type>),
    Slice(Box<Type>),
    StrBuf,
    Option(Box<Type>),
    Result(Box<Type>, Box<Type>),
    Fn(Vec<Type>, Box<Type>),
    Ref(Box<Type>),
    Mut(Box<Type>),
}

impl Type {
    pub fn name(&self) -> String {
        match self {
            Type::I64 => "i64".to_string(),
            Type::Isize => "isize".to_string(),
            Type::I32 => "i32".to_string(),
            Type::I16 => "i16".to_string(),
            Type::I8 => "i8".to_string(),
            Type::U64 => "u64".to_string(),
            Type::Usize => "usize".to_string(),
            Type::U32 => "u32".to_string(),
            Type::U16 => "u16".to_string(),
            Type::U8 => "u8".to_string(),
            Type::F64 => "f64".to_string(),
            Type::F32 => "f32".to_string(),
            Type::Bool => "bool".to_string(),
            Type::Str => "str".to_string(),
            Type::Unit => "()".to_string(),
            Type::Struct(n) => n.clone(),
            Type::Enum(n) => n.clone(),
            Type::TypeParam(n) => n.clone(),
            Type::Vec(elem) => format!("Vec[{}]", elem.name()),
            Type::Slice(elem) => format!("Slice[{}]", elem.name()),
            Type::StrBuf => "StrBuf".to_string(),
            Type::Option(t) => format!("Option[{}]", t.name()),
            Type::Result(ok, err) => format!("Result[{}, {}]", ok.name(), err.name()),
            Type::Fn(params, ret) => {
                let ps: Vec<String> = params.iter().map(|t| t.name()).collect();
                format!("fn({}) -> {}", ps.join(", "), ret.name())
            }
            Type::Ref(inner) => format!("ref {}", inner.name()),
            Type::Mut(inner) => format!("mut {}", inner.name()),
        }
    }

    /// Returns the base receiver type name used for `impl` method lookup (`TypeName__method`).
    pub fn method_type_name(&self) -> Option<String> {
        let base = match self {
            Type::Ref(inner) | Type::Mut(inner) => inner.as_ref(),
            other => other,
        };
        match base {
            Type::Struct(s) | Type::Enum(s) => Some(s.clone()),
            Type::I64 => Some("i64".to_string()),
            Type::Isize => Some("isize".to_string()),
            Type::I32 => Some("i32".to_string()),
            Type::I16 => Some("i16".to_string()),
            Type::I8 => Some("i8".to_string()),
            Type::U64 => Some("u64".to_string()),
            Type::Usize => Some("usize".to_string()),
            Type::U32 => Some("u32".to_string()),
            Type::U16 => Some("u16".to_string()),
            Type::U8 => Some("u8".to_string()),
            Type::F64 => Some("f64".to_string()),
            Type::F32 => Some("f32".to_string()),
            Type::Bool => Some("bool".to_string()),
            Type::Str => Some("str".to_string()),
            _ => None,
        }
    }

    pub fn is_int(&self) -> bool {
        matches!(
            self,
            Type::I64
                | Type::Isize
                | Type::I32
                | Type::I16
                | Type::I8
                | Type::U64
                | Type::Usize
                | Type::U32
                | Type::U16
                | Type::U8
        )
    }

    pub fn is_unsigned_int(&self) -> bool {
        matches!(
            self,
            Type::U64 | Type::Usize | Type::U32 | Type::U16 | Type::U8
        )
    }

    pub fn is_float(&self) -> bool {
        matches!(self, Type::F64 | Type::F32)
    }

    pub fn is_word_scalar(&self) -> bool {
        matches!(
            self,
            Type::I64
                | Type::Isize
                | Type::I32
                | Type::I16
                | Type::I8
                | Type::U64
                | Type::Usize
                | Type::U32
                | Type::U16
                | Type::U8
                | Type::F64
                | Type::F32
                | Type::Bool
                | Type::StrBuf
                | Type::Vec(_)
                | Type::Fn(_, _)
                | Type::TypeParam(_)
        )
    }

    pub fn is_option_result_payload(&self) -> bool {
        self.is_word_scalar() || matches!(self, Type::Str | Type::Struct(_) | Type::Enum(_))
    }

    pub fn is_triple_ty(&self) -> bool {
        if self.is_sret_ty() {
            return false;
        }
        match self {
            Type::Option(inner) => matches!(inner.as_ref(), Type::Str | Type::Enum(_)),
            Type::Result(ok, err) => {
                matches!(ok.as_ref(), Type::Str | Type::Enum(_))
                    || matches!(err.as_ref(), Type::Str | Type::Enum(_))
            }
            _ => false,
        }
    }

    pub fn is_sret_ty(&self) -> bool {
        match self {
            Type::Option(inner) => matches!(inner.as_ref(), Type::Struct(_)),
            Type::Result(ok, err) => {
                matches!(ok.as_ref(), Type::Struct(_)) || matches!(err.as_ref(), Type::Struct(_))
            }
            _ => false,
        }
    }

    pub fn is_borrow(&self) -> bool {
        matches!(self, Type::Ref(_) | Type::Mut(_))
    }

    /// Natural `(size_bytes, align_bytes)` for C ABI scalars on 64-bit targets.
    pub fn c_scalar_size_align(&self) -> Option<(usize, usize)> {
        Some(match self {
            Type::I8 | Type::U8 | Type::Bool => (1, 1),
            Type::I16 | Type::U16 => (2, 2),
            Type::I32 | Type::U32 | Type::F32 => (4, 4),
            Type::I64 | Type::U64 | Type::Isize | Type::Usize | Type::F64 => (8, 8),
            _ => return None,
        })
    }

    /// C11 typedef name for C ABI scalar types.
    pub fn c_scalar_type_name(&self) -> Option<&'static str> {
        Some(match self {
            Type::I8 => "int8_t",
            Type::I16 => "int16_t",
            Type::I32 => "int32_t",
            Type::I64 => "int64_t",
            Type::Isize => "ptrdiff_t",
            Type::U8 => "uint8_t",
            Type::U16 => "uint16_t",
            Type::U32 => "uint32_t",
            Type::U64 => "uint64_t",
            Type::Usize => "size_t",
            Type::F32 => "float",
            Type::F64 => "double",
            Type::Bool => "bool",
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StructRepr {
    #[default]
    Zev,
    C,
    Packed,
}

#[derive(Debug, Clone)]
pub struct ImportDecl {
    pub path: Vec<String>,
    /// True for explicit relative imports (`import ./utils`).
    pub relative: bool,
    /// Optional alias (`import std.json as j`).
    #[allow(dead_code)]
    pub alias: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TraitMethodSig {
    pub name: String,
    pub params: Vec<Type>,
    pub ret_ty: Type,
    #[allow(dead_code)]
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TraitDecl {
    pub is_pub: bool,
    pub name: String,
    pub methods: Vec<TraitMethodSig>,
    pub span: Span,
    pub file: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TraitImpl {
    pub trait_name: String,
    pub type_name: String,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ConstDecl {
    pub is_pub: bool,
    pub name: String,
    pub ty: Type,
    pub value: Expr,
    pub span: Span,
    pub file: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Program {
    pub imports: Vec<ImportDecl>,
    pub consts: Vec<ConstDecl>,
    pub structs: Vec<StructDecl>,
    pub enums: Vec<EnumDecl>,
    pub traits: Vec<TraitDecl>,
    pub trait_impls: Vec<TraitImpl>,
    pub externs: Vec<ExternFuncDecl>,
    pub functions: Vec<FuncDecl>,
}

#[derive(Debug, Clone)]
pub struct ExternFuncDecl {
    pub is_pub: bool,
    pub abi: String,
    pub name: String,
    pub params: Vec<Param>,
    pub ret_ty: Type,
    pub span: Span,
    pub file: Option<String>,
}

#[derive(Debug, Clone)]
pub struct EnumDecl {
    pub is_pub: bool,
    pub name: String,
    pub type_params: Vec<String>,
    pub variants: Vec<VariantDecl>,
    pub span: Span,
    pub file: Option<String>,
}

#[derive(Debug, Clone)]
pub struct VariantDecl {
    pub name: String,
    pub payload: Option<Type>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct StructDecl {
    pub is_pub: bool,
    pub name: String,
    pub type_params: Vec<String>,
    pub fields: Vec<FieldDecl>,
    pub derives: Vec<String>,
    pub repr: StructRepr,
    pub span: Span,
    pub file: Option<String>,
}

#[derive(Debug, Clone)]
pub struct FieldDecl {
    pub is_pub: bool,
    pub name: String,
    pub ty: Type,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FuncDecl {
    pub is_pub: bool,
    pub name: String,
    pub type_params: Vec<String>,
    /// Optional static trait bounds: `(type_param, trait_name)` from `[T: Trait]`.
    pub type_bounds: Vec<(String, String)>,
    pub params: Vec<Param>,
    pub ret_ty: Type,
    pub requires: Vec<Expr>,
    pub ensures: Vec<Expr>,
    pub is_test: bool,
    pub export_name: Option<String>,
    pub body: Block,
    pub span: Span,
    pub line: u32,
    pub file: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub ty: Type,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum AssignTarget {
    Var(String),
    Field { base: String, field: String },
}

#[derive(Debug, Clone)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum Pattern {
    Int(i64),
    Bool(bool),
    Str(String),
    Variant {
        enum_name: String,
        variant: String,
        binding: Option<String>,
    },
    Wildcard,
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Let {
        name: String,
        mutable: bool,
        ty: Option<Type>,
        init: Expr,
        span: Span,
    },
    Assign {
        target: AssignTarget,
        value: Expr,
        span: Span,
    },
    If {
        cond: Expr,
        then_bb: Block,
        else_bb: Option<Block>,
        span: Span,
    },
    While {
        cond: Expr,
        body: Block,
        span: Span,
    },
    ForRange {
        var: String,
        start: Expr,
        end: Expr,
        body: Block,
        span: Span,
    },
    Match {
        expr: Expr,
        arms: Vec<MatchArm>,
        span: Span,
    },
    Region {
        name: String,
        body: Block,
        span: Span,
    },
    Unsafe {
        body: Block,
        span: Span,
    },
    Defer {
        body: Block,
        span: Span,
    },
    Return {
        value: Option<Expr>,
        span: Span,
    },
    Break {
        span: Span,
    },
    Continue {
        span: Span,
    },
    Expr {
        expr: Expr,
        span: Span,
    },
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum StrPart {
    Lit(String),
    Expr(Expr),
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Int(i64),
    FloatBits(u64),
    Bool(bool),
    Str(String),
    StrInterp(Vec<StrPart>),
    Ident(String),
    Borrow {
        mutable: bool,
        name: String,
    },
    StructInit {
        name: String,
        type_args: Vec<Type>,
        fields: Vec<(String, Expr)>,
    },
    Field {
        base: Box<Expr>,
        field: String,
    },
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Call {
        callee: String,
        type_args: Vec<Type>,
        args: Vec<Expr>,
    },
    VariantInit {
        enum_name: String,
        type_args: Vec<Type>,
        variant: String,
        payload: Option<Box<Expr>>,
    },
    Try(Box<Expr>),
    Cast {
        expr: Box<Expr>,
        target: Type,
    },
    If {
        cond: Box<Expr>,
        then_expr: Box<Expr>,
        else_expr: Box<Expr>,
    },
    Closure {
        params: Vec<Param>,
        ret_ty: Option<Type>,
        body: Block,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    And,
    Or,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
}
