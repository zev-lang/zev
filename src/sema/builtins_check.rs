use crate::ast::*;
use crate::diag::Diagnostic;

use super::checker::Checker;
use super::expr::types_match;

impl Checker {
    pub(super) fn check_collection_builtin(
        &mut self,
        expr: &Expr,
        callee: &str,
        type_args: &[Type],
        args: &[Expr],
    ) -> Option<Option<Type>> {
                if callee == "sbuf_new" {
                    if args.len() != 2 {
                        self.diags.push(Diagnostic::new(
                            "Z1006",
                            format!("'sbuf_new' expects 2 arguments (region, cap), found {}", args.len()),
                            expr.span,
                        ));
                        return Some(Some(Type::StrBuf));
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
                    return Some(Some(Type::StrBuf));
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
                            return Some(None);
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
                            return Some(None);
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
                        return Some(Some(Type::Vec(Box::new(elem_ty))));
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
                    return Some(Some(Type::Vec(Box::new(elem_ty))));
                }

                // Built-in Vec ops: vec_push(mut v, val), vec_get(ref v, idx), vec_set(mut v, idx, val), vec_len(ref v)
                if callee == "vec_push" {
                    if args.len() != 2 {
                        self.diags.push(Diagnostic::new("Z1006", "'vec_push' expects (mut v, val)", expr.span));
                        return Some(Some(Type::Unit));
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
                    return Some(Some(Type::Unit));
                }
                if callee == "vec_get" {
                    if args.len() != 2 {
                        self.diags.push(Diagnostic::new("Z1006", "'vec_get' expects (ref v, idx)", expr.span));
                        return Some(Some(Type::I64));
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
                    return Some(Some(elem_ty.unwrap_or(Type::I64)));
                }
                if callee == "vec_set" {
                    if args.len() != 3 {
                        self.diags.push(Diagnostic::new("Z1006", "'vec_set' expects (mut v, idx, val)", expr.span));
                        return Some(Some(Type::Unit));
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
                    return Some(Some(Type::Unit));
                }
                if callee == "vec_len" {
                    if args.len() != 1 {
                        self.diags.push(Diagnostic::new("Z1006", "'vec_len' expects (ref v)", expr.span));
                        return Some(Some(Type::I64));
                    }
                    let vt = self.check_expr(&args[0]);
                    if !matches!(vt, Some(Type::Ref(ref t)) | Some(Type::Mut(ref t)) if matches!(t.as_ref(), Type::Vec(_)))
                        && !matches!(vt, Some(Type::Vec(_)))
                    {
                        self.diags.push(Diagnostic::new("Z1005", "'vec_len' requires 'ref Vec[T]' or 'mut Vec[T]'", args[0].span));
                    }
                    return Some(Some(Type::I64));
                }
                if callee == "vec_cap" {
                    if args.len() != 1 {
                        self.diags.push(Diagnostic::new("Z1006", "'vec_cap' expects (ref v)", expr.span));
                        return Some(Some(Type::I64));
                    }
                    let vt = self.check_expr(&args[0]);
                    if !matches!(vt, Some(Type::Ref(ref t)) | Some(Type::Mut(ref t)) if matches!(t.as_ref(), Type::Vec(_)))
                        && !matches!(vt, Some(Type::Vec(_)))
                    {
                        self.diags.push(Diagnostic::new("Z1005", "'vec_cap' requires 'ref Vec[T]' or 'mut Vec[T]'", args[0].span));
                    }
                    return Some(Some(Type::I64));
                }
                if callee == "vec_clear" {
                    if args.len() != 1 {
                        self.diags.push(Diagnostic::new("Z1006", "'vec_clear' expects (mut v)", expr.span));
                        return Some(Some(Type::Unit));
                    }
                    let vt = self.check_expr(&args[0]);
                    if !matches!(vt, Some(Type::Mut(ref t)) if matches!(t.as_ref(), Type::Vec(_))) {
                        self.diags.push(Diagnostic::new("Z1005", "'vec_clear' requires 'mut Vec[T]'", args[0].span));
                    }
                    return Some(Some(Type::Unit));
                }
                if callee == "vec_pop" {
                    if args.len() != 1 {
                        self.diags.push(Diagnostic::new("Z1006", "'vec_pop' expects (mut v)", expr.span));
                        return Some(None);
                    }
                    let vt = self.check_expr(&args[0]);
                    let elem = match vt {
                        Some(Type::Mut(ref inner)) => match inner.as_ref() {
                            Type::Vec(e) => (**e).clone(),
                            _ => {
                                self.diags.push(Diagnostic::new("Z1005", "'vec_pop' requires 'mut Vec[T]'", args[0].span));
                                return Some(None);
                            }
                        },
                        _ => {
                            self.diags.push(Diagnostic::new("Z1005", "'vec_pop' requires 'mut Vec[T]'", args[0].span));
                            return Some(None);
                        }
                    };
                    return Some(Some(elem));
                }

        None
    }
}
