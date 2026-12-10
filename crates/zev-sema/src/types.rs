use std::fmt;

use zev_syntax::ast::Intent;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Cpu,
    Gpu,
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
        type_args: Vec<Type>,
    },
    Enum(String),
    Tuple(Vec<Type>),
    Array(Box<Type>),
    Slice(Box<Type>),
    MutSlice(Box<Type>),
    DeviceSlice(Box<Type>),
    Channel(Box<Type>),
    RawPtr {
        is_mut: bool,
        inner: Box<Type>,
    },
    View {
        region: Option<String>,
        inner: Box<Type>,
    },
    ErrorUnion {
        ok: Box<Type>,
        err: Box<Type>,
    },
    Option(Box<Type>),
    Fn {
        params: Vec<Type>,
        ret: Box<Type>,
        is_unsafe: bool,
    },
    GenericParam(String),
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
    pub fn named_struct(name: impl Into<String>) -> Self {
        Type::Struct {
            name: name.into(),
            region_bound: None,
            type_args: Vec::new(),
        }
    }

    pub fn subst_generics(&self, names: &[String], args: &[Type]) -> Type {
        if names.is_empty() || args.is_empty() {
            return self.clone();
        }
        match self {
            Type::GenericParam(n) => names
                .iter()
                .position(|g| g == n)
                .and_then(|i| args.get(i))
                .cloned()
                .unwrap_or_else(|| self.clone()),
            Type::Tuple(items) => {
                Type::Tuple(items.iter().map(|t| t.subst_generics(names, args)).collect())
            }
            Type::Array(inner) => Type::Array(Box::new(inner.subst_generics(names, args))),
            Type::Slice(inner) => Type::Slice(Box::new(inner.subst_generics(names, args))),
            Type::MutSlice(inner) => Type::MutSlice(Box::new(inner.subst_generics(names, args))),
            Type::DeviceSlice(inner) => Type::DeviceSlice(Box::new(inner.subst_generics(names, args))),
            Type::Channel(inner) => Type::Channel(Box::new(inner.subst_generics(names, args))),
            Type::Option(inner) => Type::Option(Box::new(inner.subst_generics(names, args))),
            Type::RawPtr { is_mut, inner } => Type::RawPtr {
                is_mut: *is_mut,
                inner: Box::new(inner.subst_generics(names, args)),
            },
            Type::View { region, inner } => Type::View {
                region: region.clone(),
                inner: Box::new(inner.subst_generics(names, args)),
            },
            Type::ErrorUnion { ok, err } => Type::ErrorUnion {
                ok: Box::new(ok.subst_generics(names, args)),
                err: Box::new(err.subst_generics(names, args)),
            },
            Type::Fn {
                params,
                ret,
                is_unsafe,
            } => Type::Fn {
                params: params.iter().map(|p| p.subst_generics(names, args)).collect(),
                ret: Box::new(ret.subst_generics(names, args)),
                is_unsafe: *is_unsafe,
            },
            Type::Struct {
                name,
                region_bound,
                type_args,
            } => Type::Struct {
                name: name.clone(),
                region_bound: region_bound.clone(),
                type_args: type_args
                    .iter()
                    .map(|t| t.subst_generics(names, args))
                    .collect(),
            },
            _ => self.clone(),
        }
    }

    pub fn is_copy(&self) -> bool {
        match self {
            Type::Unit
            | Type::Never
            | Type::Bool
            | Type::Char
            | Type::Str
            | Type::Int(_)
            | Type::IntLit
            | Type::Float(_)
            | Type::FloatLit
            | Type::Slice(_)
            | Type::RawPtr { .. }
            | Type::Fn { .. } => true,
            Type::Tuple(items) => items.iter().all(Type::is_copy),
            Type::Array(inner) | Type::Option(inner) => inner.is_copy(),
            Type::ErrorUnion { ok, err } => ok.is_copy() && err.is_copy(),
            _ => false,
        }
    }

    pub fn trait_impl_name(&self) -> Option<String> {
        match self {
            Type::Struct { name, .. } | Type::Enum(name) => Some(name.clone()),
            Type::String => Some("String".to_string()),
            Type::Str => Some("str".to_string()),
            Type::Bool => Some("bool".to_string()),
            Type::Char => Some("char".to_string()),
            Type::Int(k) => Some(format!("{k:?}").to_lowercase()),
            Type::Float(k) => Some(format!("{k:?}").to_lowercase()),
            _ => None,
        }
    }

    pub fn is_numeric(&self) -> bool {
        matches!(
            self,
            Type::Int(_) | Type::IntLit | Type::Float(_) | Type::FloatLit
        )
    }

    pub fn is_int(&self) -> bool {
        matches!(self, Type::Int(_) | Type::IntLit)
    }

    pub fn is_view(&self) -> bool {
        match self {
            Type::View { .. } => true,
            Type::Struct {
                region_bound,
                type_args,
                ..
            } => region_bound.is_some() || type_args.iter().any(Type::is_view),
            Type::Tuple(items) => items.iter().any(Type::is_view),
            Type::Array(inner) | Type::Option(inner) | Type::Slice(inner) | Type::MutSlice(inner) => {
                inner.is_view()
            }
            Type::ErrorUnion { ok, err } => ok.is_view() || err.is_view(),
            _ => false,
        }
    }

    pub fn is_send(&self) -> bool {
        match self {
            Type::RawPtr { .. } | Type::View { .. } | Type::MutSlice(_) | Type::Fn { .. } => false,
            Type::Struct {
                region_bound,
                type_args,
                ..
            } => region_bound.is_none() && type_args.iter().all(Type::is_send),
            Type::Tuple(items) => items.iter().all(Type::is_send),
            Type::Array(inner) | Type::Slice(inner) | Type::Option(inner) => inner.is_send(),
            Type::ErrorUnion { ok, err } => ok.is_send() && err.is_send(),
            _ => true,
        }
    }

    pub fn view_region(&self) -> Option<&str> {
        match self {
            Type::View { region, inner } => region.as_deref().or_else(|| inner.view_region()),
            Type::Struct {
                region_bound,
                type_args,
                ..
            } => region_bound
                .as_deref()
                .or_else(|| type_args.iter().find_map(Type::view_region)),
            Type::Tuple(items) => items.iter().find_map(Type::view_region),
            Type::Array(inner)
            | Type::Option(inner)
            | Type::Slice(inner)
            | Type::MutSlice(inner) => inner.view_region(),
            Type::ErrorUnion { ok, err } => ok.view_region().or_else(|| err.view_region()),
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
            (Type::GenericParam(a), Type::GenericParam(b)) => a == b,
            (Type::IntLit, Type::Int(_)) | (Type::Int(_), Type::IntLit) => true,
            (Type::FloatLit, Type::Float(_)) | (Type::Float(_), Type::FloatLit) => true,
            (
                Type::View { region: r1, inner: a },
                Type::View { region: r2, inner: b },
            ) => (r1.is_none() || r2.is_none() || r1 == r2) && a.is_compatible_with(b),
            (Type::MutSlice(a), Type::Slice(b)) => a.is_compatible_with(b),
            (Type::MutSlice(a), Type::MutSlice(b))
            | (Type::Slice(a), Type::Slice(b))
            | (Type::DeviceSlice(a), Type::DeviceSlice(b))
            | (Type::Array(a), Type::Array(b))
            | (Type::Option(a), Type::Option(b))
            | (Type::Channel(a), Type::Channel(b)) => a.is_compatible_with(b),
            (
                Type::RawPtr { is_mut: m1, inner: a },
                Type::RawPtr { is_mut: m2, inner: b },
            ) => (*m1 == *m2 || *m1) && a.is_compatible_with(b),
            (
                Type::ErrorUnion { ok: ok1, err: e1 },
                Type::ErrorUnion { ok: ok2, err: e2 },
            ) => ok1.is_compatible_with(ok2) && e1.is_compatible_with(e2),
            (Type::Tuple(a), Type::Tuple(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.is_compatible_with(y))
            }
            (
                Type::Fn {
                    params: p1,
                    ret: r1,
                    is_unsafe: u1,
                },
                Type::Fn {
                    params: p2,
                    ret: r2,
                    is_unsafe: u2,
                },
            ) => {
                (!*u1 || *u2)
                    && p1.len() == p2.len()
                    && p1.iter().zip(p2).all(|(x, y)| x.is_compatible_with(y))
                    && r1.is_compatible_with(r2)
            }
            (Type::Enum(e), Type::Option(_)) | (Type::Option(_), Type::Enum(e)) if e == "Option" => {
                true
            }
            (
                Type::Struct { name: a, .. },
                Type::String,
            )
            | (
                Type::String,
                Type::Struct { name: a, .. },
            ) if a == "String" => true,
            (
                Type::Struct {
                    name: a,
                    region_bound: ra,
                    type_args: ta,
                },
                Type::Struct {
                    name: b,
                    region_bound: rb,
                    type_args: tb,
                },
            ) => {
                a == b
                    && (ra.is_none() || rb.is_none() || ra == rb)
                    && (ta.is_empty()
                        || tb.is_empty()
                        || (ta.len() == tb.len()
                            && ta.iter().zip(tb).all(|(x, y)| x.is_compatible_with(y))))
            }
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
            Type::Struct {
                name,
                region_bound,
                type_args,
            } => {
                write!(f, "{name}")?;
                if let Some(r) = region_bound {
                    write!(f, "<{r}>")?;
                } else if !type_args.is_empty() {
                    write!(f, "<")?;
                    for (i, t) in type_args.iter().enumerate() {
                        if i > 0 {
                            write!(f, ", ")?;
                        }
                        write!(f, "{t}")?;
                    }
                    write!(f, ">")?;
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
            Type::MutSlice(t) => write!(f, "MutSlice<{t}>"),
            Type::DeviceSlice(t) => write!(f, "DeviceSlice<{t}>"),
            Type::Channel(t) => write!(f, "Channel<{t}>"),
            Type::RawPtr { is_mut, inner } => {
                if *is_mut {
                    write!(f, "*mut {inner}")
                } else {
                    write!(f, "*{inner}")
                }
            }
            Type::Fn {
                params,
                ret,
                is_unsafe,
            } => {
                if *is_unsafe {
                    write!(f, "unsafe ")?;
                }
                write!(f, "fn(")?;
                for (i, p) in params.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{p}")?;
                }
                write!(f, ") -> {ret}")
            }
            Type::GenericParam(n) => write!(f, "{n}"),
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
    pub has_self: bool,
    pub params: Vec<FnParamSig>,
    pub ret: Type,
}
