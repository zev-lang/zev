use std::collections::HashSet;

use crate::ast::*;
use crate::diag::{Diagnostic, Span};

use super::checker::Checker;

impl Checker {
    pub(super) fn check_expr(&mut self, expr: &Expr) -> Option<Type> {
        match &expr.kind {
            ExprKind::Int(_) => Some(Type::I64),
            ExprKind::FloatBits(_) => Some(Type::F64),
            ExprKind::Bool(_) => Some(Type::Bool),
            ExprKind::Str(_) => Some(Type::Str),
            ExprKind::StrInterp(parts) => {
                if self.regions.is_empty() {
                    self.diags.push(
                        Diagnostic::new(
                            "Z2003",
                            "string interpolation requires an enclosing 'region' block",
                            expr.span,
                        )
                        .with_help("wrap this expression in `region r { ... }` (zero hidden heap allocation)"),
                    );
                }
                for p in parts {
                    if let StrPart::Expr(e) = p {
                        if let Some(ty) = self.check_expr(e) {
                            let ok = matches!(
                                ty,
                                Type::Str
                                    | Type::Bool
                                    | Type::I64
                                    | Type::I32
                                    | Type::U64
                                    | Type::U8
                            );
                            if !ok {
                                self.diags.push(
                                    Diagnostic::new(
                                        "Z1005",
                                        format!(
                                            "cannot interpolate value of type '{}'",
                                            ty.name()
                                        ),
                                        e.span,
                                    )
                                    .with_help("supported interpolation types: str, bool, i64, i32, u64, u8"),
                                );
                            }
                        }
                    }
                }
                Some(Type::Str)
            }
            ExprKind::Ident(name) if name == "None" => {
                Some(Type::Option(Box::new(Type::TypeParam("_".to_string()))))
            }
            ExprKind::Ident(name) => match self.lookup_var(name) {
                Some(info) => Some(info.ty.clone()),
                None => match self.funcs.get(name) {
                    Some(sig) => Some(Type::Fn(sig.params.clone(), Box::new(sig.ret_ty.clone()))),
                    None => {
                        self.diags.push(Diagnostic::new(
                            "Z1003",
                            format!("unknown variable '{}'", name),
                            expr.span,
                        ));
                        None
                    }
                },
            },
            ExprKind::Borrow { mutable, name } => {
                let info = match self.lookup_var(name).cloned() {
                    Some(i) => i,
                    None => {
                        self.diags.push(Diagnostic::new(
                            "Z1003",
                            format!("unknown variable '{}'", name),
                            expr.span,
                        ));
                        return None;
                    }
                };
                if *mutable && !info.mutable {
                    let mut d = Diagnostic::new(
                        "Z2005",
                        format!("cannot borrow immutable variable '{}' as 'mut'", name),
                        expr.span,
                    )
                    .with_help(format!("declare '{}' with `var` instead of `let`", name));
                    if let Some(ds) = info.decl_span {
                        d = d.with_note(
                            None,
                            ds,
                            format!("immutable binding '{}' declared here", name),
                        );
                        if info.is_let && ds.end >= ds.start + 3 {
                            d = d.with_fix(
                                None,
                                Span::new(ds.start as usize, (ds.start + 3) as usize),
                                "var",
                            );
                        }
                    }
                    self.diags.push(d);
                }
                let inner = match info.ty {
                    Type::Ref(t) | Type::Mut(t) => *t,
                    other => other,
                };
                Some(if *mutable {
                    Type::Mut(Box::new(inner))
                } else {
                    Type::Ref(Box::new(inner))
                })
            }
            ExprKind::StructInit { name, fields, .. } => {
                let layout = match self.structs.get(name).cloned() {
                    Some(l) => l,
                    None => {
                        self.diags.push(Diagnostic::new(
                            "Z1003",
                            format!("unknown struct '{}'", name),
                            expr.span,
                        ));
                        return None;
                    }
                };
                let mut provided = HashSet::new();
                for (fname, fexpr) in fields {
                    provided.insert(fname.as_str());
                    let actual = self.check_expr(fexpr);
                    match layout.field(fname) {
                        None => self.diags.push(Diagnostic::new(
                            "Z1003",
                            format!("struct '{}' has no field '{}'", name, fname),
                            fexpr.span,
                        )),
                        Some((expected, _)) => {
                            if let Some(at) = actual
                                && at != *expected {
                                    self.diags.push(Diagnostic::new(
                                        "Z1005",
                                        format!(
                                            "field '{}.{}' expects '{}', found '{}'",
                                            name,
                                            fname,
                                            expected.name(),
                                            at.name()
                                        ),
                                        fexpr.span,
                                    ));
                                }
                        }
                    }
                }
                for (expected_name, _, _) in &layout.fields {
                    if !provided.contains(expected_name.as_str()) {
                        self.diags.push(Diagnostic::new(
                            "Z1005",
                            format!(
                                "missing field '{}' in initializer for struct '{}'",
                                expected_name, name
                            ),
                            expr.span,
                        ));
                    }
                }
                Some(Type::Struct(name.clone()))
            }
            ExprKind::Field { base, field } => {
                let base_ty = self.check_expr(base)?;
                let struct_name = match base_ty {
                    Type::Struct(s) => s,
                    Type::Ref(inner) | Type::Mut(inner) => match *inner {
                        Type::Struct(s) => s,
                        other => {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("cannot access field '{}' on '{}'", field, other.name()),
                                expr.span,
                            ));
                            return None;
                        }
                    },
                    other => {
                        self.diags.push(Diagnostic::new(
                            "Z1005",
                            format!("cannot access field '{}' on '{}'", field, other.name()),
                            expr.span,
                        ));
                        return None;
                    }
                };
                let layout = self.structs.get(&struct_name)?;
                match layout.field(field) {
                    Some((fty, _)) => Some(fty.clone()),
                    None => {
                        self.diags.push(Diagnostic::new(
                            "Z1003",
                            format!("struct '{}' has no field '{}'", struct_name, field),
                            expr.span,
                        ));
                        None
                    }
                }
            }
            ExprKind::If {
                cond,
                then_expr,
                else_expr,
            } => {
                let cond_ty = self.check_expr(cond)?;
                if cond_ty != Type::Bool {
                    self.diags.push(Diagnostic::new(
                        "Z1005",
                        format!(
                            "if condition must be 'bool', got '{}'",
                            cond_ty.name()
                        ),
                        cond.span,
                    ));
                    return None;
                }
                let then_ty = self.check_expr(then_expr)?;
                let else_ty = self.check_expr(else_expr)?;
                if then_ty != else_ty {
                    self.diags.push(Diagnostic::new(
                        "Z1005",
                        format!(
                            "if expression branches must have the same type: '{}' vs '{}'",
                            then_ty.name(),
                            else_ty.name()
                        ),
                        expr.span,
                    ));
                    return None;
                }
                Some(then_ty)
            }
            ExprKind::Unary { op, expr: inner } => {
                let inner_ty = self.check_expr(inner)?;
                match (op, &inner_ty) {
                    (UnaryOp::Neg, t) if t.is_int() || *t == Type::F64 => Some(inner_ty),
                    (UnaryOp::Not, Type::Bool) => Some(Type::Bool),
                    (_, other) => {
                        self.diags.push(Diagnostic::new(
                            "Z1005",
                            format!("invalid unary operand type '{}'", other.name()),
                            expr.span,
                        ));
                        None
                    }
                }
            }
            ExprKind::Binary { op, lhs, rhs } => {
                let lt = self.check_expr(lhs)?;
                let rt = self.check_expr(rhs)?;
                if lt != rt {
                    self.diags.push(Diagnostic::new(
                        "Z1005",
                        format!(
                            "mismatched operand types '{}' and '{}'",
                            lt.name(),
                            rt.name()
                        ),
                        expr.span,
                    ));
                    return None;
                }
                match op {
                    BinaryOp::Add
                    | BinaryOp::Sub
                    | BinaryOp::Mul
                    | BinaryOp::Div => {
                        if !lt.is_int() && lt != Type::F64 {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("arithmetic requires numeric type, found '{}'", lt.name()),
                                expr.span,
                            ));
                            return None;
                        }
                        Some(lt)
                    }
                    BinaryOp::Rem
                    | BinaryOp::BitAnd
                    | BinaryOp::BitOr
                    | BinaryOp::BitXor
                    | BinaryOp::Shl
                    | BinaryOp::Shr => {
                        if !lt.is_int() {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("bitwise/remainder operator requires integer type, found '{}'", lt.name()),
                                expr.span,
                            ));
                            return None;
                        }
                        Some(lt)
                    }
                    BinaryOp::Lt | BinaryOp::LtEq | BinaryOp::Gt | BinaryOp::GtEq => {
                        if !lt.is_int() && lt != Type::F64 {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!(
                                    "ordering comparison requires numeric type, found '{}'",
                                    lt.name()
                                ),
                                expr.span,
                            ));
                            return None;
                        }
                        Some(Type::Bool)
                    }
                    BinaryOp::Eq | BinaryOp::NotEq => Some(Type::Bool),
                    BinaryOp::And | BinaryOp::Or => {
                        if lt != Type::Bool {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("logical operator requires 'bool', found '{}'", lt.name()),
                                expr.span,
                            ));
                            return None;
                        }
                        Some(Type::Bool)
                    }
                }
            }
            ExprKind::VariantInit {
                enum_name,
                variant,
                payload,
                ..
            } => {
                let layout = match self.enums.get(enum_name).cloned() {
                    Some(l) => l,
                    None => {
                        self.diags.push(Diagnostic::new(
                            "Z1003",
                            format!("unknown enum '{}'", enum_name),
                            expr.span,
                        ));
                        return None;
                    }
                };
                match layout.variant(variant) {
                    None => {
                        self.diags.push(Diagnostic::new(
                            "Z1003",
                            format!("enum '{}' has no variant '{}'", enum_name, variant),
                            expr.span,
                        ));
                        None
                    }
                    Some((_, expected_payload)) => {
                        match (payload, expected_payload) {
                            (Some(pexpr), Some(expected_ty)) => {
                                if let Some(at) = self.check_expr(pexpr)
                                    && at != *expected_ty {
                                        self.diags.push(Diagnostic::new(
                                            "Z1005",
                                            format!(
                                                "variant '{}.{}' expects payload '{}', found '{}'",
                                                enum_name,
                                                variant,
                                                expected_ty.name(),
                                                at.name()
                                            ),
                                            pexpr.span,
                                        ));
                                    }
                            }
                            (Some(_), None) => self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("variant '{}.{}' takes no payload", enum_name, variant),
                                expr.span,
                            )),
                            (None, Some(_)) => self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("variant '{}.{}' requires a payload", enum_name, variant),
                                expr.span,
                            )),
                            (None, None) => {}
                        }
                        Some(Type::Enum(enum_name.clone()))
                    }
                }
            }
            ExprKind::Call {
                callee,
                type_args,
                args,
            } => {
                // Option/Result constructors & helpers
                if callee == "Some" {
                    let inner = if args.len() != 1 {
                        self.diags.push(Diagnostic::new("Z1006", "'Some' expects 1 argument", expr.span));
                        Type::I64
                    } else if let Some(t) = self.check_expr(&args[0]) {
                        if !t.is_option_result_payload() {
                            self.diags.push(Diagnostic::new(
                                "Z0103",
                                format!("'Some' currently supports 1-word types, str, and structs, found '{}'", t.name()),
                                args[0].span,
                            ));
                        }
                        t
                    } else {
                        Type::I64
                    };
                    return Some(Type::Option(Box::new(inner)));
                }
                if callee == "Ok" {
                    let ok_t = if args.len() != 1 {
                        self.diags.push(Diagnostic::new("Z1006", "'Ok' expects 1 argument", expr.span));
                        Type::I64
                    } else if let Some(t) = self.check_expr(&args[0]) {
                        if !t.is_option_result_payload() {
                            self.diags.push(Diagnostic::new(
                                "Z0103",
                                format!("'Ok' currently supports 1-word types, str, and structs, found '{}'", t.name()),
                                args[0].span,
                            ));
                        }
                        t
                    } else {
                        Type::I64
                    };
                    return Some(Type::Result(
                        Box::new(ok_t),
                        Box::new(Type::TypeParam("_".to_string())),
                    ));
                }
                if callee == "Err" {
                    let err_t = if args.len() != 1 {
                        self.diags.push(Diagnostic::new("Z1006", "'Err' expects 1 argument", expr.span));
                        Type::I64
                    } else if let Some(t) = self.check_expr(&args[0]) {
                        if !t.is_option_result_payload() {
                            self.diags.push(Diagnostic::new(
                                "Z0103",
                                format!("'Err' currently supports 1-word types, str, and structs, found '{}'", t.name()),
                                args[0].span,
                            ));
                        }
                        t
                    } else {
                        Type::I64
                    };
                    return Some(Type::Result(
                        Box::new(Type::TypeParam("_".to_string())),
                        Box::new(err_t),
                    ));
                }
                if callee == "unwrap_or" {
                    if args.len() != 2 {
                        self.diags.push(Diagnostic::new("Z1006", "'unwrap_or' expects 2 arguments (opt/res, default)", expr.span));
                        return Some(Type::I64);
                    }
                    let ot = self.check_expr(&args[0]);
                    let inner_ty = match &ot {
                        Some(Type::Option(t)) => (**t).clone(),
                        Some(Type::Result(t, _)) => (**t).clone(),
                        _ => {
                            self.diags.push(Diagnostic::new("Z1005", "'unwrap_or' requires Option[T] or Result[T, E]", args[0].span));
                            Type::I64
                        }
                    };
                    let dt = self.check_expr(&args[1]);
                    if let Some(d) = dt {
                        if !types_match(&inner_ty, &d) {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("'unwrap_or' default must be '{}', found '{}'", inner_ty.name(), d.name()),
                                args[1].span,
                            ));
                        }
                        if inner_ty == Type::TypeParam("_".to_string()) {
                            return Some(d);
                        }
                    }
                    return Some(inner_ty);
                }
                if callee == "is_some" {
                    if args.len() != 1 {
                        self.diags.push(Diagnostic::new("Z1006", "'is_some' expects 1 argument", expr.span));
                        return Some(Type::Bool);
                    }
                    let ot = self.check_expr(&args[0]);
                    if !matches!(ot, Some(Type::Option(_))) {
                        self.diags.push(Diagnostic::new("Z1005", "'is_some' expects 'Option[T]'", args[0].span));
                    }
                    return Some(Type::Bool);
                }
                if callee == "is_ok" {
                    if args.len() != 1 {
                        self.diags.push(Diagnostic::new("Z1006", "'is_ok' expects 1 argument", expr.span));
                        return Some(Type::Bool);
                    }
                    let ot = self.check_expr(&args[0]);
                    if !matches!(ot, Some(Type::Result(_, _))) {
                        self.diags.push(Diagnostic::new("Z1005", "'is_ok' expects 'Result[T, E]'", args[0].span));
                    }
                    return Some(Type::Bool);
                }

                // Built-in region StrBuf allocation: sbuf_new(region_name, cap: i64) -> StrBuf
                if callee == "sbuf_new" {
                    if args.len() != 2 {
                        self.diags.push(Diagnostic::new(
                            "Z1006",
                            format!("'sbuf_new' expects 2 arguments (region, cap), found {}", args.len()),
                            expr.span,
                        ));
                        return Some(Type::StrBuf);
                    }
                    match &args[0].kind {
                        ExprKind::Ident(rname) => {
                            if self.lookup_region(rname).is_none() {
                                self.diags.push(Diagnostic::new(
                                    "Z2006",
                                    format!("unknown or out-of-scope region '{}'", rname),
                                    args[0].span,
                                ));
                            }
                        }
                        _ => self.diags.push(Diagnostic::new(
                            "Z2006",
                            "first argument to 'sbuf_new' must be a region name",
                            args[0].span,
                        )),
                    }
                    if let Some(ct) = self.check_expr(&args[1])
                        && ct != Type::I64 {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("'sbuf_new' capacity must be 'i64', found '{}'", ct.name()),
                                args[1].span,
                            ));
                        }
                    return Some(Type::StrBuf);
                }

                // Built-in region Vec allocation: vec_new[T](region_name, cap: i64) -> Vec[T]
                // vec_filled[T](region_name, count: i64, val: T) -> Vec[T]
                // and vec_from[T](region_name, elem1, elem2, ...) -> Vec[T]
                if callee == "vec_new" || callee == "vec_filled" || callee == "vec_from" {
                    let is_filled = callee == "vec_filled";
                    let is_from = callee == "vec_from";
                    let elem_ty = if type_args.is_empty() {
                        Type::I64
                    } else if type_args.len() == 1 {
                        let t = self.norm_ty(&type_args[0]);
                        if !matches!(
                            t,
                            Type::I64
                                | Type::U8
                                | Type::F64
                                | Type::Bool
                                | Type::Str
                                | Type::Option(_)
                                | Type::Result(_, _)
                                | Type::Enum(_)
                        ) {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!(
                                    "Vec[T] supports scalar (i64, u8, f64, bool) and 2-word (str, Option, Result, enum) types, found '{}'",
                                    t.name()
                                ),
                                expr.span,
                            ));
                        }
                        t
                    } else {
                        self.diags.push(Diagnostic::new(
                            "Z1006",
                            format!("'{}' expects at most 1 type argument, found {}", callee, type_args.len()),
                            expr.span,
                        ));
                        Type::I64
                    };
                    if is_from {
                        if args.is_empty() {
                            self.diags.push(Diagnostic::new(
                                "Z1006",
                                "'vec_from' expects at least 1 argument (region)",
                                expr.span,
                            ));
                            return None;
                        }
                    } else {
                        let expected_args = if is_filled { 3 } else { 2 };
                        if args.len() != expected_args {
                            self.diags.push(Diagnostic::new(
                                "Z1006",
                                format!(
                                    "'{}' expects {} arguments, found {}",
                                    callee,
                                    expected_args,
                                    args.len()
                                ),
                                expr.span,
                            ));
                            return None;
                        }
                    }
                    match &args[0].kind {
                        ExprKind::Ident(rname) => {
                            if self.lookup_region(rname).is_none() {
                                self.diags.push(Diagnostic::new(
                                    "Z2006",
                                    format!("unknown or out-of-scope region '{}'", rname),
                                    args[0].span,
                                ));
                            }
                        }
                        _ => self.diags.push(Diagnostic::new(
                            "Z2006",
                            format!("first argument to '{}' must be a region name", callee),
                            args[0].span,
                        )),
                    }
                    if is_from {
                        for elem in &args[1..] {
                            if let Some(vt) = self.check_expr(elem)
                                && elem_ty != vt
                            {
                                self.diags.push(Diagnostic::new(
                                    "Z1005",
                                    format!(
                                        "'Vec[{}].from' element expected '{}', found '{}'",
                                        elem_ty.name(),
                                        elem_ty.name(),
                                        vt.name()
                                    ),
                                    elem.span,
                                ));
                            }
                        }
                        return Some(Type::Vec(Box::new(elem_ty)));
                    }
                    if let Some(ct) = self.check_expr(&args[1])
                        && ct != Type::I64
                    {
                        self.diags.push(Diagnostic::new(
                            "Z1005",
                            format!("'{}' length/capacity must be 'i64', found '{}'", callee, ct.name()),
                            args[1].span,
                        ));
                    }
                    if is_filled
                        && let Some(vt) = self.check_expr(&args[2])
                        && elem_ty != vt
                    {
                        self.diags.push(Diagnostic::new(
                            "Z1005",
                            format!(
                                "'vec_filled' value expected '{}', found '{}'",
                                elem_ty.name(),
                                vt.name()
                            ),
                            args[2].span,
                        ));
                    }
                    return Some(Type::Vec(Box::new(elem_ty)));
                }

                // Built-in Vec ops: vec_push(mut v, val), vec_get(ref v, idx), vec_set(mut v, idx, val), vec_len(ref v)
                if callee == "vec_push" {
                    if args.len() != 2 {
                        self.diags.push(Diagnostic::new("Z1006", "'vec_push' expects (mut v, val)", expr.span));
                        return Some(Type::Unit);
                    }
                    let vt = self.check_expr(&args[0]);
                    let elem_ty = match vt {
                        Some(Type::Mut(ref inner)) => match inner.as_ref() {
                            Type::Vec(e) => Some(e.as_ref().clone()),
                            _ => None,
                        },
                        _ => None,
                    };
                    if elem_ty.is_none() {
                        self.diags.push(Diagnostic::new("Z1005", "'vec_push' requires first arg 'mut Vec[T]'", args[0].span));
                    }
                    let val_t = self.check_expr(&args[1]);
                    if let (Some(expected), Some(actual)) = (elem_ty, val_t)
                        && !types_match(&expected, &actual) {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("'vec_push' expects '{}', found '{}'", expected.name(), actual.name()),
                                args[1].span,
                            ));
                        }
                    return Some(Type::Unit);
                }
                if callee == "vec_get" {
                    if args.len() != 2 {
                        self.diags.push(Diagnostic::new("Z1006", "'vec_get' expects (ref v, idx)", expr.span));
                        return Some(Type::I64);
                    }
                    let vt = self.check_expr(&args[0]);
                    let elem_ty = match vt {
                        Some(Type::Ref(ref inner)) | Some(Type::Mut(ref inner)) => match inner.as_ref() {
                            Type::Vec(e) => Some(e.as_ref().clone()),
                            _ => None,
                        },
                        Some(Type::Vec(ref e)) => Some(e.as_ref().clone()),
                        _ => None,
                    };
                    if elem_ty.is_none() {
                        self.diags.push(Diagnostic::new("Z1005", "'vec_get' requires first arg 'ref Vec[T]' or 'mut Vec[T]'", args[0].span));
                    }
                    let it = self.check_expr(&args[1]);
                    if it != Some(Type::I64) {
                        self.diags.push(Diagnostic::new("Z1005", "'vec_get' index must be 'i64'", args[1].span));
                    }
                    return Some(elem_ty.unwrap_or(Type::I64));
                }
                if callee == "vec_set" {
                    if args.len() != 3 {
                        self.diags.push(Diagnostic::new("Z1006", "'vec_set' expects (mut v, idx, val)", expr.span));
                        return Some(Type::Unit);
                    }
                    let vt = self.check_expr(&args[0]);
                    let elem_ty = match vt {
                        Some(Type::Mut(ref inner)) => match inner.as_ref() {
                            Type::Vec(e) => Some(e.as_ref().clone()),
                            _ => None,
                        },
                        _ => None,
                    };
                    if elem_ty.is_none() {
                        self.diags.push(Diagnostic::new("Z1005", "'vec_set' requires first arg 'mut Vec[T]'", args[0].span));
                    }
                    let it = self.check_expr(&args[1]);
                    if it != Some(Type::I64) {
                        self.diags.push(Diagnostic::new("Z1005", "'vec_set' index must be 'i64'", args[1].span));
                    }
                    let val_t = self.check_expr(&args[2]);
                    if let (Some(expected), Some(actual)) = (elem_ty, val_t)
                        && !types_match(&expected, &actual) {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("'vec_set' expects '{}', found '{}'", expected.name(), actual.name()),
                                args[2].span,
                            ));
                        }
                    return Some(Type::Unit);
                }
                if callee == "vec_len" {
                    if args.len() != 1 {
                        self.diags.push(Diagnostic::new("Z1006", "'vec_len' expects (ref v)", expr.span));
                        return Some(Type::I64);
                    }
                    let vt = self.check_expr(&args[0]);
                    if !matches!(vt, Some(Type::Ref(ref t)) | Some(Type::Mut(ref t)) if matches!(t.as_ref(), Type::Vec(_)))
                        && !matches!(vt, Some(Type::Vec(_)))
                    {
                        self.diags.push(Diagnostic::new("Z1005", "'vec_len' requires 'ref Vec[T]' or 'mut Vec[T]'", args[0].span));
                    }
                    return Some(Type::I64);
                }
                if callee == "vec_cap" {
                    if args.len() != 1 {
                        self.diags.push(Diagnostic::new("Z1006", "'vec_cap' expects (ref v)", expr.span));
                        return Some(Type::I64);
                    }
                    let vt = self.check_expr(&args[0]);
                    if !matches!(vt, Some(Type::Ref(ref t)) | Some(Type::Mut(ref t)) if matches!(t.as_ref(), Type::Vec(_)))
                        && !matches!(vt, Some(Type::Vec(_)))
                    {
                        self.diags.push(Diagnostic::new("Z1005", "'vec_cap' requires 'ref Vec[T]' or 'mut Vec[T]'", args[0].span));
                    }
                    return Some(Type::I64);
                }
                if callee == "vec_clear" {
                    if args.len() != 1 {
                        self.diags.push(Diagnostic::new("Z1006", "'vec_clear' expects (mut v)", expr.span));
                        return Some(Type::Unit);
                    }
                    let vt = self.check_expr(&args[0]);
                    if !matches!(vt, Some(Type::Mut(ref t)) if matches!(t.as_ref(), Type::Vec(_))) {
                        self.diags.push(Diagnostic::new("Z1005", "'vec_clear' requires 'mut Vec[T]'", args[0].span));
                    }
                    return Some(Type::Unit);
                }
                if callee == "vec_pop" {
                    if args.len() != 1 {
                        self.diags.push(Diagnostic::new("Z1006", "'vec_pop' expects (mut v)", expr.span));
                        return None;
                    }
                    let vt = self.check_expr(&args[0]);
                    let elem = match vt {
                        Some(Type::Mut(ref inner)) => match inner.as_ref() {
                            Type::Vec(e) => (**e).clone(),
                            _ => {
                                self.diags.push(Diagnostic::new("Z1005", "'vec_pop' requires 'mut Vec[T]'", args[0].span));
                                return None;
                            }
                        },
                        _ => {
                            self.diags.push(Diagnostic::new("Z1005", "'vec_pop' requires 'mut Vec[T]'", args[0].span));
                            return None;
                        }
                    };
                    return Some(elem);
                }

                // Built-in region bump allocation: arena_new(region_name, Struct { ... })
                if callee == "arena_new" {
                    if args.len() != 2 {
                        self.diags.push(Diagnostic::new(
                            "Z1006",
                            format!("'arena_new' expects 2 arguments (region, struct_init), found {}", args.len()),
                            expr.span,
                        ));
                        return None;
                    }
                    match &args[0].kind {
                        ExprKind::Ident(rname) => {
                            if self.lookup_region(rname).is_none() {
                                self.diags.push(Diagnostic::new(
                                    "Z2006",
                                    format!("unknown or out-of-scope region '{}'", rname),
                                    args[0].span,
                                ));
                            }
                        }
                        _ => {
                            self.diags.push(Diagnostic::new(
                                "Z2006",
                                "first argument to 'arena_new' must be a region name",
                                args[0].span,
                            ));
                        }
                    }
                    if !matches!(args[1].kind, ExprKind::StructInit { .. }) {
                        self.diags.push(Diagnostic::new(
                            "Z1005",
                            "second argument to 'arena_new' must be a struct initializer",
                            args[1].span,
                        ));
                    }
                    return self.check_expr(&args[1]);
                }

                // Direct region-free streaming for `print` / `println` / `eprintln` with scalar args or string interpolation.
                if matches!(callee.as_str(), "print" | "println" | "eprintln") {
                    if args.len() != 1 {
                        self.diags.push(Diagnostic::new(
                            "Z1006",
                            format!("'{}' expects 1 argument, found {}", callee, args.len()),
                            expr.span,
                        ));
                        return Some(Type::I64);
                    }
                    if let ExprKind::StrInterp(parts) = &args[0].kind {
                        for p in parts {
                            if let StrPart::Expr(e) = p {
                                if let Some(ty) = self.check_expr(e) {
                                    let ok = matches!(
                                        ty,
                                        Type::Str
                                            | Type::Bool
                                            | Type::I64
                                            | Type::I32
                                            | Type::U64
                                            | Type::U8
                                    );
                                    if !ok {
                                        self.diags.push(
                                            Diagnostic::new(
                                                "Z1005",
                                                format!(
                                                    "cannot interpolate value of type '{}'",
                                                    ty.name()
                                                ),
                                                e.span,
                                            )
                                            .with_help("supported interpolation types: str, bool, i64, i32, u64, u8"),
                                        );
                                    }
                                }
                            }
                        }
                        return Some(Type::I64);
                    }
                    if let Some(ty) = self.check_expr(&args[0]) {
                        let ok = matches!(
                            ty,
                            Type::Str
                                | Type::Bool
                                | Type::I64
                                | Type::I32
                                | Type::U64
                                | Type::U8
                        );
                        if !ok {
                            self.diags.push(
                                Diagnostic::new(
                                    "Z1005",
                                    format!("'{}' does not support type '{}'", callee, ty.name()),
                                    args[0].span,
                                )
                                .with_help("supported types: str, bool, i64, i32, u64, u8"),
                            );
                        }
                    }
                    return Some(Type::I64);
                }

                let mut resolved_callee = callee.clone();
                let mut is_method_call = false;
                let sig = match self.funcs.get(callee).cloned() {
                    Some(s) => s,
                    None => {
                        let method_hit = args.first().and_then(|a0| {
                            let recv_ty = match &a0.kind {
                                ExprKind::Borrow { name, .. } | ExprKind::Ident(name) => {
                                    self.lookup_var(name).map(|v| v.ty.clone())
                                }
                                _ => None,
                            }?;
                            let tname = recv_ty.method_type_name()?;
                            let mangled = format!("{}__{}", tname, callee);
                            let s = self.funcs.get(&mangled)?.clone();
                            Some((mangled, s))
                        });
                        if let Some((mangled, s)) = method_hit {
                            resolved_callee = mangled;
                            is_method_call = true;
                            s
                        } else {
                            match self.lookup_var(callee).map(|v| v.ty.clone()) {
                                Some(Type::Fn(params, ret_ty)) => super::FuncSig {
                                    params,
                                    ret_ty: *ret_ty,
                                },
                                _ => {
                                    self.diags.push(Diagnostic::new(
                                        "Z1004",
                                        format!("unknown function '{}'", callee),
                                        expr.span,
                                    ));
                                    for a in args {
                                        self.check_expr(a);
                                    }
                                    return None;
                                }
                            }
                        }
                    }
                };
                let callee = &resolved_callee;
                if args.len() != sig.params.len() {
                    self.diags.push(Diagnostic::new(
                        "Z1006",
                        format!(
                            "function '{}' expects {} argument(s), found {}",
                            callee,
                            sig.params.len(),
                            args.len()
                        ),
                        expr.span,
                    ));
                }

                // Aliasing exclusivity check across arguments in the same call (Z2004).
                // Implicit read-only `ref` borrows for `ref T` parameters also participate in aliasing checks.
                let mut ref_borrows: HashSet<&str> = HashSet::new();
                let mut mut_borrows: HashSet<&str> = HashSet::new();
                for (i, arg) in args.iter().enumerate() {
                    if let ExprKind::Borrow { mutable, name } = &arg.kind {
                        if *mutable {
                            if mut_borrows.contains(name.as_str())
                                || ref_borrows.contains(name.as_str())
                            {
                                self.diags.push(Diagnostic::new(
                                    "Z2004",
                                    format!(
                                        "conflicting borrow of '{}' in call to '{}'",
                                        name, callee
                                    ),
                                    arg.span,
                                ).with_help("a variable cannot be borrowed as `mut` alongside any other borrow in the same call"));
                            }
                            mut_borrows.insert(name.as_str());
                        } else {
                            if mut_borrows.contains(name.as_str()) {
                                self.diags.push(Diagnostic::new(
                                    "Z2004",
                                    format!(
                                        "conflicting borrow of '{}' in call to '{}'",
                                        name, callee
                                    ),
                                    arg.span,
                                ).with_help("a variable cannot be borrowed as `ref` while also borrowed as `mut`"));
                            }
                            ref_borrows.insert(name.as_str());
                        }
                    } else if let ExprKind::Ident(name) = &arg.kind
                        && matches!(sig.params.get(i), Some(Type::Ref(_)))
                    {
                        if mut_borrows.contains(name.as_str()) {
                            self.diags.push(Diagnostic::new(
                                "Z2004",
                                format!(
                                    "conflicting borrow of '{}' in call to '{}'",
                                    name, callee
                                ),
                                arg.span,
                            ).with_help("a variable cannot be borrowed as `ref` while also borrowed as `mut`"));
                        }
                        ref_borrows.insert(name.as_str());
                    } else if is_method_call
                        && i == 0
                        && let ExprKind::Ident(name) = &arg.kind
                        && matches!(sig.params.get(0), Some(Type::Mut(_)))
                    {
                        if mut_borrows.contains(name.as_str())
                            || ref_borrows.contains(name.as_str())
                        {
                            self.diags.push(Diagnostic::new(
                                "Z2004",
                                format!(
                                    "conflicting borrow of '{}' in call to '{}'",
                                    name, callee
                                ),
                                arg.span,
                            ));
                        }
                        mut_borrows.insert(name.as_str());
                    }
                }

                for (i, arg) in args.iter().enumerate() {
                    if let Some(at) = self.check_expr(arg)
                        && let Some(expected) = sig.params.get(i)
                    {
                        // Allow implicit read-only `ref` borrow at call site when passing an Ident.
                        // For `impl` method calls, also allow auto-`mut` strictly on `var` / `mut` receivers.
                        let auto_mut_recv = if is_method_call
                            && i == 0
                            && let ExprKind::Ident(name) = &arg.kind
                            && let Type::Mut(inner) = expected
                            && types_match(inner, &at)
                        {
                            if let Some(info) = self.lookup_var(name) {
                                if info.mutable {
                                    true
                                } else {
                                    let mut d = Diagnostic::new(
                                        "Z2005",
                                        format!("cannot call mutating method '{}' on immutable variable '{}'", callee, name),
                                        arg.span,
                                    )
                                    .with_help(format!("declare '{}' with `var` instead of `let`", name));
                                    if let Some(ds) = info.decl_span {
                                        d = d.with_note(
                                            None,
                                            ds,
                                            format!("immutable binding '{}' declared here", name),
                                        );
                                        if info.is_let && ds.end >= ds.start + 3 {
                                            d = d.with_fix(
                                                None,
                                                crate::diag::Span::new(ds.start as usize, (ds.start + 3) as usize),
                                                "var",
                                            );
                                        }
                                    }
                                    self.diags.push(d);
                                    true // already reported Z2005; don't emit duplicate Z1005
                                }
                            } else {
                                false
                            }
                        } else {
                            false
                        };
                        let ok = types_match(expected, &at)
                            || (matches!(arg.kind, ExprKind::Ident(_))
                                && matches!(expected, Type::Ref(inner) if types_match(inner, &at)))
                            || auto_mut_recv;
                        if !ok {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!(
                                    "argument {} to '{}': expected '{}', found '{}'",
                                    i + 1,
                                    callee,
                                    expected.name(),
                                    at.name()
                                ),
                                arg.span,
                            ));
                        }
                    }
                }
                Some(sig.ret_ty)
            }
            ExprKind::Try(inner) => {
                let it = self.check_expr(inner)?;
                match &it {
                    Type::Option(ok_t) => {
                        let ok_compat = matches!(&self.current_ret, Type::Option(_));
                        if !ok_compat {
                            self.diags.push(
                                Diagnostic::new(
                                    "Z1005",
                                    format!(
                                        "'?' cannot propagate '{}' inside function returning '{}'",
                                        it.name(),
                                        self.current_ret.name()
                                    ),
                                    expr.span,
                                )
                                .with_help(format!("change return type to `{}` or use `unwrap_or`", it.name())),
                            );
                            return None;
                        }
                        Some((**ok_t).clone())
                    }
                    Type::Result(ok_t, err_t) => {
                        let ok_compat = match &self.current_ret {
                            Type::Result(_, ret_e) => types_match(ret_e, err_t),
                            _ => false,
                        };
                        if !ok_compat {
                            self.diags.push(
                                Diagnostic::new(
                                    "Z1005",
                                    format!(
                                        "'?' cannot propagate '{}' inside function returning '{}'",
                                        it.name(),
                                        self.current_ret.name()
                                    ),
                                    expr.span,
                                )
                                .with_help(format!("change return type to `{}` or use `unwrap_or`", it.name())),
                            );
                            return None;
                        }
                        Some((**ok_t).clone())
                    }
                    _ => {
                        self.diags.push(Diagnostic::new(
                            "Z1005",
                            format!("'?' requires Option[T] or Result[T, E], found '{}'", it.name()),
                            expr.span,
                        ));
                        None
                    }
                }
            }
            ExprKind::Cast { expr: inner, target } => {
                let src_ty = self.check_expr(inner)?;
                let target_ty = self.norm_ty(target);
                let ok = (src_ty.is_int() && target_ty.is_int())
                    || (src_ty.is_int() && target_ty == Type::F64)
                    || (src_ty == Type::F64 && target_ty.is_int())
                    || (src_ty == Type::Bool && target_ty.is_int())
                    || src_ty == target_ty;
                if !ok {
                    self.diags.push(Diagnostic::new(
                        "Z1005",
                        format!("cannot cast '{}' as '{}'", src_ty.name(), target_ty.name()),
                        expr.span,
                    ));
                    return None;
                }
                Some(target_ty)
            }
        }
    }
}

pub(super) fn types_match(expected: &Type, actual: &Type) -> bool {
    if expected == actual {
        return true;
    }
    let hole = Type::TypeParam("_".to_string());
    if *expected == hole || *actual == hole {
        return true;
    }
    match (expected, actual) {
        (Type::Option(a), Type::Option(b)) => types_match(a, b),
        (Type::Result(a1, a2), Type::Result(b1, b2)) => types_match(a1, b1) && types_match(a2, b2),
        _ => false,
    }
}
