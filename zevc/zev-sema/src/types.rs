use std::fmt;

use zev_syntax::ast::Intent;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Cpu,
    Gpu,
    Npu,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Type {
    Unit,
    Never,
    Bool,
    Char,
    Str,
    String,
    Int(IntKind),
    IntLit,
    Float(FloatKind),
    FloatLit,
    Struct {
        name: String,
        region_bound: Option<String>,
    },
    Enum(String),
    Tuple(Vec<Type>),
    Array(Box<Type>),
    Slice(Box<Type>),
    DeviceSlice(Box<Type>),
    Tensor(Box<Type>),
    View {
        region: Option<String>,
        inner: Box<Type>,
    },
    ErrorUnion {
        ok: Box<Type>,
        err: Box<Type>,
    },
    Option(Box<Type>),
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntKind {
    I8,
    I16,
    I32,
    I64,
    I128,
    Isize,
    U8,
    U16,
    U32,
    U64,
    U128,
    Usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatKind {
    F16,
    Bf16,
    F32,
    F64,
}

impl Type {
    pub fn is_copy(&self) -> bool {
        matches!(
            self,
            Type::Unit
                | Type::Never
                | Type::Bool
                | Type::Char
                | Type::Str
                | Type::Int(_)
                | Type::IntLit
                | Type::Float(_)
                | Type::FloatLit
                | Type::Unknown
        )
    }

    pub fn is_numeric(&self) -> bool {
        matches!(
            self,
            Type::Int(_) | Type::IntLit | Type::Float(_) | Type::FloatLit
        )
    }

    pub fn is_view(&self) -> bool {
        matches!(self, Type::View { .. })
    }

    pub fn view_region(&self) -> Option<&str> {
        match self {
            Type::View { region, .. } => region.as_deref(),
            Type::Struct { region_bound, .. } => region_bound.as_deref(),
            _ => None,
        }
    }

    pub fn is_compatible_with(&self, other: &Type) -> bool {
        if *self == Type::Unknown || *other == Type::Unknown {
            return true;
        }
        if *self == Type::Never || *other == Type::Never {
            return true;
        }
        match (self, other) {
            (Type::IntLit, Type::Int(_)) | (Type::Int(_), Type::IntLit) => true,
            (Type::FloatLit, Type::Float(_)) | (Type::Float(_), Type::FloatLit) => true,
            (Type::View { inner: a, .. }, Type::View { inner: b, .. }) => a.is_compatible_with(b),
            (Type::Slice(a), Type::Slice(b))
            | (Type::DeviceSlice(a), Type::DeviceSlice(b))
            | (Type::Array(a), Type::Array(b))
            | (Type::Option(a), Type::Option(b))
            | (Type::Tensor(a), Type::Tensor(b)) => a.is_compatible_with(b),
            (
                Type::ErrorUnion { ok: ok1, err: e1 },
                Type::ErrorUnion { ok: ok2, err: e2 },
            ) => ok1.is_compatible_with(ok2) && e1.is_compatible_with(e2),
            (Type::Tuple(a), Type::Tuple(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.is_compatible_with(y))
            }
            (Type::Struct { name: a, .. }, Type::Struct { name: b, .. }) => a == b,
            _ => self == other,
        }
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Type::Unit => write!(f, "()"),
            Type::Never => write!(f, "!"),
            Type::Bool => write!(f, "bool"),
            Type::Char => write!(f, "char"),
            Type::Str => write!(f, "str"),
            Type::String => write!(f, "String"),
            Type::Int(k) => write!(f, "{}", format!("{k:?}").to_lowercase()),
            Type::IntLit => write!(f, "{{integer}}"),
            Type::Float(k) => write!(f, "{}", format!("{k:?}").to_lowercase()),
            Type::FloatLit => write!(f, "{{float}}"),
            Type::Struct { name, region_bound } => {
                write!(f, "{name}")?;
                if let Some(r) = region_bound {
                    write!(f, "<{r}>")?;
                }
                Ok(())
            }
            Type::Enum(name) => write!(f, "{name}"),
            Type::Tuple(items) => {
                write!(f, "(")?;
                for (i, t) in items.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{t}")?;
                }
                write!(f, ")")
            }
            Type::Array(t) => write!(f, "[{t}; _]"),
            Type::Slice(t) => write!(f, "Slice<{t}>"),
            Type::DeviceSlice(t) => write!(f, "DeviceSlice<{t}>"),
            Type::Tensor(t) => write!(f, "Tensor<{t}>"),
            Type::View { region, inner } => {
                if let Some(r) = region {
                    write!(f, "view<{r}> {inner}")
                } else {
                    write!(f, "view {inner}")
                }
            }
            Type::ErrorUnion { ok, err } => write!(f, "{ok} ! {err}"),
            Type::Option(t) => write!(f, "Option<{t}>"),
            Type::Unknown => write!(f, "<unknown>"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct FnParamSig {
    pub intent: Intent,
    pub ty: Type,
}

#[derive(Debug, Clone)]
pub struct FnSig {
    pub target: Target,
    pub is_extern: bool,
    pub params: Vec<FnParamSig>,
    pub ret: Type,
}
