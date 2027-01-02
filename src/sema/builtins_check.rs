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
        if crate::builtins::is_unsafe_builtin(callee) && self.unsafe_depth == 0 {
            self.diags.push(
                Diagnostic::new(
                    "Z2007",
                    format!("call to '{}' requires an 'unsafe {{ ... }}' block", callee),
                    expr.span,
                )
                .with_help(
                    "wrap the call in `unsafe { ... }` and document the memory-safety invariant"
                        .to_string(),
                ),
            );
        }
        if callee == "sys_thread_spawn" && self.unsafe_depth == 0 && args.len() >= 2 {
            let arg = &args[1];
            let is_raw_ptr = matches!(
                &arg.kind,
                ExprKind::Call { callee: c, .. } if c == "str_raw_ptr"
            );
            if self.expr_region_origin(arg).is_some() || is_raw_ptr {
                self.diags.push(
                    Diagnostic::new(
                        "Z2009",
                        "cannot pass region-backed or raw-pointer argument to 'sys_thread_spawn' outside 'unsafe'",
                        arg.span,
                    )
                    .with_help(
                        "share cross-thread state via `sys_atomic_new` (OS-mapped), or wrap in `unsafe { ... }` and guarantee the region outlives `sys_thread_join`"
                            .to_string(),
                    ),
                );
            }
        }
        // Dot-method sugar for Vec[T], StrBuf, and str
        let (callee, dot_vec_sugar) = if !self.funcs.contains_key(callee)
            && let Some(a0) = args.first()
        {
            let recv_ty = match &a0.kind {
                ExprKind::Borrow { name, .. } | ExprKind::Ident(name) => {
                    self.lookup_var(name).map(|v| match &v.ty {
                        Type::Ref(inner) | Type::Mut(inner) => inner.as_ref().clone(),
                        other => other.clone(),
                    })
                }
                ExprKind::Field { base, field } => {
                    let base_ty = match &base.kind {
                        ExprKind::Borrow { name, .. } | ExprKind::Ident(name) => {
                            self.lookup_var(name).map(|v| match &v.ty {
                                Type::Ref(inner) | Type::Mut(inner) => inner.as_ref().clone(),
                                other => other.clone(),
                            })
                        }
                        _ => None,
                    };
                    if let Some(Type::Struct(sname)) = base_ty {
                        self.structs
                            .get(&sname)
                            .and_then(|l| l.field(field))
                            .map(|(ty, _)| ty.clone())
                    } else {
                        None
                    }
                }
                ExprKind::Call { callee: fn_name, args: fargs, .. } => {
                    if let Some(sig) = self.funcs.get(fn_name) {
                        Some(match &sig.ret_ty {
                            Type::Ref(inner) | Type::Mut(inner) => inner.as_ref().clone(),
                            other => other.clone(),
                        })
                    } else if let Some(rt) = crate::builtins::return_type(fn_name) {
                        Some(rt)
                    } else if fn_name == "as_str" && fargs.len() == 1 {
                        Some(Type::Str)
                    } else if fn_name == "slice" && fargs.len() == 3 {
                        self.check_expr(&fargs[0])
                    } else {
                        None
                    }
                }
                ExprKind::Str(_) | ExprKind::StrInterp(_) => Some(Type::Str),
                ExprKind::Try(inner) => match &inner.kind {
                    ExprKind::Call {
                        callee: fn_name, ..
                    } => self.funcs.get(fn_name).and_then(|sig| match &sig.ret_ty {
                        Type::Option(t) => Some((**t).clone()),
                        Type::Result(t, _) => Some((**t).clone()),
                        _ => None,
                    }),
                    ExprKind::Ident(name) | ExprKind::Borrow { name, .. } => {
                        self.lookup_var(name).and_then(|v| match &v.ty {
                            Type::Option(t) => Some((**t).clone()),
                            Type::Result(t, _) => Some((**t).clone()),
                            _ => None,
                        })
                    }
                    _ => None,
                },
                _ => None,
            };
            if let Some(Type::Vec(ref elem)) = recv_ty
                && matches!(
                    callee,
                    "len"
                        | "cap"
                        | "push"
                        | "pop"
                        | "clear"
                        | "is_empty"
                        | "first"
                        | "last"
                        | "get"
                        | "slice"
                )
            {
                match callee {
                    "is_empty" if args.len() == 1 => {
                        self.check_expr(&args[0]);
                        return Some(Some(Type::Bool));
                    }
                    "slice" if args.len() == 3 => {
                        self.check_expr(&args[0]);
                        if !elem.is_word_scalar() {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!(
                                    "Slice[T] currently supports scalar element types, found '{}'",
                                    elem.name()
                                ),
                                expr.span,
                            ));
                        }
                        for (idx, a) in args[1..3].iter().enumerate() {
                            if let Some(t) = self.check_expr(a)
                                && t != Type::I64
                            {
                                self.diags.push(Diagnostic::new(
                                    "Z1005",
                                    format!(
                                        "'slice' bound {} must be 'i64', found '{}'",
                                        idx + 1,
                                        t.name()
                                    ),
                                    a.span,
                                ));
                            }
                        }
                        return Some(Some(Type::Slice(elem.clone())));
                    }
                    "first" | "last" if args.len() == 1 => {
                        self.check_expr(&args[0]);
                        return Some(Some(Type::Option(elem.clone())));
                    }
                    "get" if args.len() == 2 => {
                        self.check_expr(&args[0]);
                        if let Some(it) = self.check_expr(&args[1])
                            && it != Type::I64
                        {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("'get' index must be 'i64', found '{}'", it.name()),
                                args[1].span,
                            ));
                        }
                        return Some(Some(Type::Option(elem.clone())));
                    }
                    "is_empty" | "first" | "last" | "get" | "slice" => {
                        self.diags.push(Diagnostic::new(
                            "Z1006",
                            format!("wrong argument count for Vec method '{}'", callee),
                            expr.span,
                        ));
                        return Some(None);
                    }
                    _ => {
                        let mapped = match callee {
                            "len" => "vec_len",
                            "cap" => "vec_cap",
                            "push" => "vec_push",
                            "pop" => "vec_pop",
                            "clear" => "vec_clear",
                            _ => unreachable!(),
                        };
                        (mapped, true)
                    }
                }
            } else if let Some(Type::Slice(ref elem)) = recv_ty
                && matches!(callee, "len" | "is_empty" | "slice")
            {
                self.check_expr(&args[0]);
                match callee {
                    "len" if args.len() == 1 => return Some(Some(Type::I64)),
                    "is_empty" if args.len() == 1 => return Some(Some(Type::Bool)),
                    "slice" if args.len() == 3 => {
                        for (idx, a) in args[1..3].iter().enumerate() {
                            if let Some(t) = self.check_expr(a)
                                && t != Type::I64
                            {
                                self.diags.push(Diagnostic::new(
                                    "Z1005",
                                    format!(
                                        "'slice' bound {} must be 'i64', found '{}'",
                                        idx + 1,
                                        t.name()
                                    ),
                                    a.span,
                                ));
                            }
                        }
                        return Some(Some(Type::Slice(elem.clone())));
                    }
                    _ => {
                        self.diags.push(Diagnostic::new(
                            "Z1006",
                            format!("wrong argument count for Slice method '{}'", callee),
                            expr.span,
                        ));
                        return Some(None);
                    }
                }
            } else if let Some(Type::Str) = recv_ty
                && matches!(callee, "len" | "is_empty" | "byte_at" | "slice" | "eq")
            {
                self.check_expr(&args[0]);
                match callee {
                    "len" if args.len() == 1 => return Some(Some(Type::I64)),
                    "is_empty" if args.len() == 1 => return Some(Some(Type::Bool)),
                    "eq" if args.len() == 2 => {
                        let t = self.check_expr(&args[1]);
                        if t != Some(Type::Str) {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                "'eq' on 'str' expects 'str'",
                                args[1].span,
                            ));
                        }
                        return Some(Some(Type::Bool));
                    }
                    "byte_at" if args.len() == 2 => {
                        let t = self.check_expr(&args[1]);
                        if t != Some(Type::I64) {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                "'byte_at' expects 'i64' index",
                                args[1].span,
                            ));
                        }
                        return Some(Some(Type::I64));
                    }
                    "slice" if args.len() == 3 => {
                        for (idx, a) in args[1..3].iter().enumerate() {
                            if let Some(t) = self.check_expr(a)
                                && t != Type::I64
                            {
                                self.diags.push(Diagnostic::new(
                                    "Z1005",
                                    format!(
                                        "'slice' bound {} must be 'i64', found '{}'",
                                        idx + 1,
                                        t.name()
                                    ),
                                    a.span,
                                ));
                            }
                        }
                        return Some(Some(Type::Str));
                    }
                    _ => {
                        self.diags.push(Diagnostic::new(
                            "Z1006",
                            format!("wrong argument count for str method '{}'", callee),
                            expr.span,
                        ));
                        return Some(None);
                    }
                }
            } else if let Some(Type::StrBuf) = recv_ty
                && matches!(
                    callee,
                    "len" | "is_empty" | "clear" | "as_str" | "push_str" | "push_byte"
                )
            {
                let ret = match callee {
                    "len" if args.len() == 1 => Some(Type::I64),
                    "is_empty" if args.len() == 1 => Some(Type::Bool),
                    "clear" if args.len() == 1 => Some(Type::Unit),
                    "as_str" if args.len() == 1 => Some(Type::Str),
                    "push_str" if args.len() == 2 => {
                        let t = self.check_expr(&args[1]);
                        if t != Some(Type::Str) {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                "'push_str' expects 'str'",
                                args[1].span,
                            ));
                        }
                        Some(Type::Unit)
                    }
                    "push_byte" if args.len() == 2 => {
                        let t = self.check_expr(&args[1]);
                        if t != Some(Type::I64) && t != Some(Type::U8) {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                "'push_byte' expects 'i64' or 'u8'",
                                args[1].span,
                            ));
                        }
                        Some(Type::Unit)
                    }
                    _ => {
                        self.diags.push(Diagnostic::new(
                            "Z1006",
                            format!("wrong argument count for StrBuf method '{}'", callee),
                            expr.span,
                        ));
                        None
                    }
                };
                self.check_expr(&args[0]);
                return Some(ret);
            } else {
                (callee, false)
            }
        } else {
            (callee, false)
        };
        if callee == "sbuf_new" {
            if args.len() != 2 {
                self.diags.push(Diagnostic::new(
                    "Z1006",
                    format!(
                        "'sbuf_new' expects 2 arguments (region, cap), found {}",
                        args.len()
                    ),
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
                && ct != Type::I64
            {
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
                if !t.is_int()
                    && !t.is_float()
                    && !matches!(
                        t,
                        Type::Bool
                            | Type::Str
                            | Type::Option(_)
                            | Type::Result(_, _)
                            | Type::Enum(_)
                    )
                {
                    self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!(
                                    "Vec[T] supports scalar (i8/i16/i32/i64/u8/u16/u32/u64/f32/f64/bool) and 2-word (str, Option, Result, enum) types, found '{}'",
                                    t.name()
                                ),
                                expr.span,
                            ));
                }
                t
            } else {
                self.diags.push(Diagnostic::new(
                    "Z1006",
                    format!(
                        "'{}' expects at most 1 type argument, found {}",
                        callee,
                        type_args.len()
                    ),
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
                    format!(
                        "'{}' length/capacity must be 'i64', found '{}'",
                        callee,
                        ct.name()
                    ),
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
                self.diags.push(Diagnostic::new(
                    "Z1006",
                    "'vec_push' expects (mut v, val)",
                    expr.span,
                ));
                return Some(Some(Type::Unit));
            }
            self.check_vec_mut_not_sliced(callee, &args[0], expr.span);
            let vt = self.check_expr(&args[0]);
            let elem_ty = match vt {
                Some(Type::Mut(ref inner)) => match inner.as_ref() {
                    Type::Vec(e) => Some(e.as_ref().clone()),
                    _ => None,
                },
                Some(Type::Vec(ref e)) if dot_vec_sugar => match &args[0].kind {
                    ExprKind::Ident(name) if self.lookup_var(name).is_some_and(|v| v.mutable) => {
                        Some(e.as_ref().clone())
                    }
                    _ => None,
                },
                _ => None,
            };
            if elem_ty.is_none() {
                self.diags.push(Diagnostic::new(
                    "Z1005",
                    "'vec_push' requires first arg 'mut Vec[T]'",
                    args[0].span,
                ));
            }
            let val_t = self.check_expr(&args[1]);
            if let (Some(expected), Some(actual)) = (elem_ty, val_t)
                && !types_match(&expected, &actual)
            {
                self.diags.push(Diagnostic::new(
                    "Z1005",
                    format!(
                        "'vec_push' expects '{}', found '{}'",
                        expected.name(),
                        actual.name()
                    ),
                    args[1].span,
                ));
            }
            return Some(Some(Type::Unit));
        }
        if callee == "vec_get" {
            if args.len() != 2 {
                self.diags.push(Diagnostic::new(
                    "Z1006",
                    "'vec_get' expects (ref v, idx)",
                    expr.span,
                ));
                return Some(Some(Type::I64));
            }
            let vt = self.check_expr(&args[0]);
            let elem_ty = match vt {
                Some(Type::Ref(ref inner)) | Some(Type::Mut(ref inner)) => match inner.as_ref() {
                    Type::Vec(e) | Type::Slice(e) => Some(e.as_ref().clone()),
                    _ => None,
                },
                Some(Type::Vec(ref e)) | Some(Type::Slice(ref e)) => Some(e.as_ref().clone()),
                _ => None,
            };
            if elem_ty.is_none() {
                self.diags.push(Diagnostic::new(
                    "Z1005",
                    "'vec_get' requires first arg 'ref Vec[T]', 'mut Vec[T]', or 'Slice[T]'",
                    args[0].span,
                ));
            }
            let it = self.check_expr(&args[1]);
            if it != Some(Type::I64) {
                self.diags.push(Diagnostic::new(
                    "Z1005",
                    "'vec_get' index must be 'i64'",
                    args[1].span,
                ));
            }
            return Some(Some(elem_ty.unwrap_or(Type::I64)));
        }
        if callee == "vec_set" {
            if args.len() != 3 {
                self.diags.push(Diagnostic::new(
                    "Z1006",
                    "'vec_set' expects (mut v, idx, val)",
                    expr.span,
                ));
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
                self.diags.push(Diagnostic::new(
                    "Z1005",
                    "'vec_set' requires first arg 'mut Vec[T]'",
                    args[0].span,
                ));
            }
            let it = self.check_expr(&args[1]);
            if it != Some(Type::I64) {
                self.diags.push(Diagnostic::new(
                    "Z1005",
                    "'vec_set' index must be 'i64'",
                    args[1].span,
                ));
            }
            let val_t = self.check_expr(&args[2]);
            if let (Some(expected), Some(actual)) = (elem_ty, val_t)
                && !types_match(&expected, &actual)
            {
                self.diags.push(Diagnostic::new(
                    "Z1005",
                    format!(
                        "'vec_set' expects '{}', found '{}'",
                        expected.name(),
                        actual.name()
                    ),
                    args[2].span,
                ));
            }
            return Some(Some(Type::Unit));
        }
        if callee == "vec_len" {
            if args.len() != 1 {
                self.diags.push(Diagnostic::new(
                    "Z1006",
                    "'vec_len' expects (ref v)",
                    expr.span,
                ));
                return Some(Some(Type::I64));
            }
            let vt = self.check_expr(&args[0]);
            if !matches!(vt, Some(Type::Ref(ref t)) | Some(Type::Mut(ref t)) if matches!(t.as_ref(), Type::Vec(_)))
                && !matches!(vt, Some(Type::Vec(_)))
            {
                self.diags.push(Diagnostic::new(
                    "Z1005",
                    "'vec_len' requires 'ref Vec[T]' or 'mut Vec[T]'",
                    args[0].span,
                ));
            }
            return Some(Some(Type::I64));
        }
        if callee == "vec_cap" {
            if args.len() != 1 {
                self.diags.push(Diagnostic::new(
                    "Z1006",
                    "'vec_cap' expects (ref v)",
                    expr.span,
                ));
                return Some(Some(Type::I64));
            }
            let vt = self.check_expr(&args[0]);
            if !matches!(vt, Some(Type::Ref(ref t)) | Some(Type::Mut(ref t)) if matches!(t.as_ref(), Type::Vec(_)))
                && !matches!(vt, Some(Type::Vec(_)))
            {
                self.diags.push(Diagnostic::new(
                    "Z1005",
                    "'vec_cap' requires 'ref Vec[T]' or 'mut Vec[T]'",
                    args[0].span,
                ));
            }
            return Some(Some(Type::I64));
        }
        if callee == "vec_clear" {
            if args.len() != 1 {
                self.diags.push(Diagnostic::new(
                    "Z1006",
                    "'vec_clear' expects (mut v)",
                    expr.span,
                ));
                return Some(Some(Type::Unit));
            }
            self.check_vec_mut_not_sliced(callee, &args[0], expr.span);
            let vt = self.check_expr(&args[0]);
            let ok = matches!(vt, Some(Type::Mut(ref t)) if matches!(t.as_ref(), Type::Vec(_)))
                || (dot_vec_sugar
                    && matches!(vt, Some(Type::Vec(_)))
                    && matches!(&args[0].kind, ExprKind::Ident(n) if self.lookup_var(n).is_some_and(|v| v.mutable)));
            if !ok {
                self.diags.push(Diagnostic::new(
                    "Z1005",
                    "'vec_clear' requires 'mut Vec[T]'",
                    args[0].span,
                ));
            }
            return Some(Some(Type::Unit));
        }
        if callee == "vec_pop" {
            if args.len() != 1 {
                self.diags.push(Diagnostic::new(
                    "Z1006",
                    "'vec_pop' expects (mut v)",
                    expr.span,
                ));
                return Some(None);
            }
            self.check_vec_mut_not_sliced(callee, &args[0], expr.span);
            let vt = self.check_expr(&args[0]);
            let elem = match vt {
                Some(Type::Mut(ref inner)) => match inner.as_ref() {
                    Type::Vec(e) => (**e).clone(),
                    _ => {
                        self.diags.push(Diagnostic::new(
                            "Z1005",
                            "'vec_pop' requires 'mut Vec[T]'",
                            args[0].span,
                        ));
                        return Some(None);
                    }
                },
                Some(Type::Vec(ref e)) if dot_vec_sugar => match &args[0].kind {
                    ExprKind::Ident(n) if self.lookup_var(n).is_some_and(|v| v.mutable) => {
                        (**e).clone()
                    }
                    _ => {
                        self.diags.push(Diagnostic::new(
                            "Z1005",
                            "'vec_pop' requires 'mut Vec[T]'",
                            args[0].span,
                        ));
                        return Some(None);
                    }
                },
                _ => {
                    self.diags.push(Diagnostic::new(
                        "Z1005",
                        "'vec_pop' requires 'mut Vec[T]'",
                        args[0].span,
                    ));
                    return Some(None);
                }
            };
            return Some(Some(elem));
        }

        None
    }
}
