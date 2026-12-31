use crate::ast::*;
use crate::diag::Span;

/// Expand `@derive(Eq, Hash, Show)` attributes on structs into regular
/// `TraitImpl` entries and synthesized `Struct__method` functions.
pub fn expand_derives(program: &mut Program) {
    let mut new_impls = Vec::new();
    let mut new_funcs = Vec::new();

    for s in &program.structs {
        if s.derives.is_empty() || !s.type_params.is_empty() {
            continue;
        }
        for trait_name in &s.derives {
            match trait_name.as_str() {
                "Eq" => {
                    new_impls.push(TraitImpl {
                        trait_name: "Eq".to_string(),
                        type_name: s.name.clone(),
                        span: s.span,
                    });
                    new_funcs.push(synth_eq(s));
                }
                "Hash" => {
                    new_impls.push(TraitImpl {
                        trait_name: "Hash".to_string(),
                        type_name: s.name.clone(),
                        span: s.span,
                    });
                    new_funcs.push(synth_hash(s));
                }
                "Show" => {
                    new_impls.push(TraitImpl {
                        trait_name: "Show".to_string(),
                        type_name: s.name.clone(),
                        span: s.span,
                    });
                    new_funcs.push(synth_show(s));
                }
                _ => {}
            }
        }
    }

    program.trait_impls.extend(new_impls);
    program.functions.extend(new_funcs);
}

fn expr_field(var: &str, field: &str, span: Span) -> Expr {
    Expr {
        kind: ExprKind::Field {
            base: Box::new(Expr {
                kind: ExprKind::Ident(var.to_string()),
                span,
            }),
            field: field.to_string(),
        },
        span,
    }
}

fn expr_call(callee: &str, args: Vec<Expr>, span: Span) -> Expr {
    Expr {
        kind: ExprKind::Call {
            callee: callee.to_string(),
            type_args: Vec::new(),
            args,
        },
        span,
    }
}

fn synth_eq(s: &StructDecl) -> FuncDecl {
    let sp = s.span;
    let mut stmts = Vec::new();
    for f in &s.fields {
        let a = expr_field("self", &f.name, sp);
        let b = expr_field("other", &f.name, sp);
        let neq_cond = if f.ty == Type::Str {
            Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::Not,
                    expr: Box::new(expr_call("str_eq", vec![a, b], sp)),
                },
                span: sp,
            }
        } else {
            Expr {
                kind: ExprKind::Binary {
                    op: BinaryOp::NotEq,
                    lhs: Box::new(a),
                    rhs: Box::new(b),
                },
                span: sp,
            }
        };
        stmts.push(Stmt::If {
            cond: neq_cond,
            then_bb: Block {
                stmts: vec![Stmt::Return {
                    value: Some(Expr {
                        kind: ExprKind::Bool(false),
                        span: sp,
                    }),
                    span: sp,
                }],
                span: sp,
            },
            else_bb: None,
            span: sp,
        });
    }
    stmts.push(Stmt::Return {
        value: Some(Expr {
            kind: ExprKind::Bool(true),
            span: sp,
        }),
        span: sp,
    });
    FuncDecl {
        is_pub: s.is_pub,
        name: format!("{}__eq", s.name),
        type_params: Vec::new(),
        type_bounds: Vec::new(),
        params: vec![
            Param {
                name: "self".to_string(),
                ty: Type::Struct(s.name.clone()),
                span: sp,
            },
            Param {
                name: "other".to_string(),
                ty: Type::Struct(s.name.clone()),
                span: sp,
            },
        ],
        ret_ty: Type::Bool,
        requires: Vec::new(),
        ensures: Vec::new(),
        is_test: false,
        export_name: None,
        body: Block { stmts, span: sp },
        span: sp,
        line: 0,
        file: s.file.clone(),
    }
}

fn synth_hash(s: &StructDecl) -> FuncDecl {
    let sp = s.span;
    let mut stmts = vec![Stmt::Let {
        name: "h".to_string(),
        mutable: true,
        ty: None,
        init: Expr {
            kind: ExprKind::Int(2166136261),
            span: sp,
        },
        span: sp,
    }];
    for f in &s.fields {
        let fexpr = expr_field("self", &f.name, sp);
        stmts.push(Stmt::Let {
            name: "_f".to_string(),
            mutable: false,
            ty: None,
            init: fexpr,
            span: sp,
        });
        let hval = expr_call(
            "hash",
            vec![Expr {
                kind: ExprKind::Ident("_f".to_string()),
                span: sp,
            }],
            sp,
        );
        let xored = Expr {
            kind: ExprKind::Binary {
                op: BinaryOp::BitXor,
                lhs: Box::new(Expr {
                    kind: ExprKind::Ident("h".to_string()),
                    span: sp,
                }),
                rhs: Box::new(hval),
            },
            span: sp,
        };
        let mul = Expr {
            kind: ExprKind::Binary {
                op: BinaryOp::Mul,
                lhs: Box::new(xored),
                rhs: Box::new(Expr {
                    kind: ExprKind::Int(16777619),
                    span: sp,
                }),
            },
            span: sp,
        };
        let masked = Expr {
            kind: ExprKind::Binary {
                op: BinaryOp::BitAnd,
                lhs: Box::new(mul),
                rhs: Box::new(Expr {
                    kind: ExprKind::Int(2147483647),
                    span: sp,
                }),
            },
            span: sp,
        };
        stmts.push(Stmt::Assign {
            target: AssignTarget::Var("h".to_string()),
            value: masked,
            span: sp,
        });
    }
    stmts.push(Stmt::Return {
        value: Some(Expr {
            kind: ExprKind::Ident("h".to_string()),
            span: sp,
        }),
        span: sp,
    });
    FuncDecl {
        is_pub: s.is_pub,
        name: format!("{}__hash", s.name),
        type_params: Vec::new(),
        type_bounds: Vec::new(),
        params: vec![Param {
            name: "self".to_string(),
            ty: Type::Struct(s.name.clone()),
            span: sp,
        }],
        ret_ty: Type::I64,
        requires: Vec::new(),
        ensures: Vec::new(),
        is_test: false,
        export_name: None,
        body: Block { stmts, span: sp },
        span: sp,
        line: 0,
        file: s.file.clone(),
    }
}

fn synth_show(s: &StructDecl) -> FuncDecl {
    let sp = s.span;
    let mut stmts = vec![Stmt::Expr {
        expr: expr_call(
            "sbuf_push_str",
            vec![
                Expr {
                    kind: ExprKind::Ident("out".to_string()),
                    span: sp,
                },
                Expr {
                    kind: ExprKind::Str(format!("{} {{ ", s.name)),
                    span: sp,
                },
            ],
            sp,
        ),
        span: sp,
    }];
    for (idx, f) in s.fields.iter().enumerate() {
        let prefix = if idx == 0 {
            format!("{}: ", f.name)
        } else {
            format!(", {}: ", f.name)
        };
        stmts.push(Stmt::Expr {
            expr: expr_call(
                "sbuf_push_str",
                vec![
                    Expr {
                        kind: ExprKind::Ident("out".to_string()),
                        span: sp,
                    },
                    Expr {
                        kind: ExprKind::Str(prefix),
                        span: sp,
                    },
                ],
                sp,
            ),
            span: sp,
        });
        let fval = expr_field("self", &f.name, sp);
        stmts.push(Stmt::Let {
            name: "_f".to_string(),
            mutable: false,
            ty: None,
            init: fval,
            span: sp,
        });
        stmts.push(Stmt::Expr {
            expr: expr_call(
                "show",
                vec![
                    Expr {
                        kind: ExprKind::Ident("_f".to_string()),
                        span: sp,
                    },
                    Expr {
                        kind: ExprKind::Ident("out".to_string()),
                        span: sp,
                    },
                ],
                sp,
            ),
            span: sp,
        });
    }
    stmts.push(Stmt::Expr {
        expr: expr_call(
            "sbuf_push_str",
            vec![
                Expr {
                    kind: ExprKind::Ident("out".to_string()),
                    span: sp,
                },
                Expr {
                    kind: ExprKind::Str(" }".to_string()),
                    span: sp,
                },
            ],
            sp,
        ),
        span: sp,
    });
    FuncDecl {
        is_pub: s.is_pub,
        name: format!("{}__show", s.name),
        type_params: Vec::new(),
        type_bounds: Vec::new(),
        params: vec![
            Param {
                name: "self".to_string(),
                ty: Type::Struct(s.name.clone()),
                span: sp,
            },
            Param {
                name: "out".to_string(),
                ty: Type::Mut(Box::new(Type::StrBuf)),
                span: sp,
            },
        ],
        ret_ty: Type::Unit,
        requires: Vec::new(),
        ensures: Vec::new(),
        is_test: false,
        export_name: None,
        body: Block { stmts, span: sp },
        span: sp,
        line: 0,
        file: s.file.clone(),
    }
}
