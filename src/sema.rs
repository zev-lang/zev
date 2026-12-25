use std::collections::HashMap;

use crate::ast::*;
use crate::diag::{Diagnostic, Span};

#[derive(Debug, Clone)]
struct FuncSig {
    params: Vec<Type>,
    ret_ty: Type,
}

#[derive(Debug, Clone)]
struct VarInfo {
    ty: Type,
    mutable: bool,
}

pub fn check(program: &Program) -> Result<(), Vec<Diagnostic>> {
    let mut checker = Checker {
        funcs: HashMap::new(),
        scopes: Vec::new(),
        current_ret: Type::Unit,
        loop_depth: 0,
        diags: Vec::new(),
    };

    for f in &program.functions {
        if checker.funcs.contains_key(&f.name) {
            checker.diags.push(Diagnostic::new(
                "Z1001",
                format!("duplicate function '{}'", f.name),
                f.span,
            ));
            continue;
        }
        checker.funcs.insert(
            f.name.clone(),
            FuncSig {
                params: f.params.iter().map(|p| p.ty).collect(),
                ret_ty: f.ret_ty,
            },
        );
    }

    match checker.funcs.get("main") {
        None => checker.diags.push(Diagnostic::new(
            "Z1002",
            "missing 'fn main() -> i64' entry point",
            Span::new(0, 0),
        )),
        Some(sig) => {
            if !sig.params.is_empty() || sig.ret_ty != Type::I64 {
                checker.diags.push(
                    Diagnostic::new(
                        "Z1002",
                        "'main' must have signature 'fn main() -> i64'",
                        Span::new(0, 0),
                    )
                    .with_help("change signature to `fn main() -> i64`"),
                );
            }
        }
    }

    for f in &program.functions {
        checker.check_func(f);
    }

    if checker.diags.is_empty() {
        Ok(())
    } else {
        Err(checker.diags)
    }
}

struct Checker {
    funcs: HashMap<String, FuncSig>,
    scopes: Vec<HashMap<String, VarInfo>>,
    current_ret: Type,
    loop_depth: usize,
    diags: Vec<Diagnostic>,
}

impl Checker {
    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn lookup_var(&self, name: &str) -> Option<&VarInfo> {
        for scope in self.scopes.iter().rev() {
            if let Some(info) = scope.get(name) {
                return Some(info);
            }
        }
        None
    }

    fn check_func(&mut self, f: &FuncDecl) {
        self.current_ret = f.ret_ty;
        self.loop_depth = 0;
        self.push_scope();
        for p in &f.params {
            if let Some(scope) = self.scopes.last_mut() {
                scope.insert(
                    p.name.clone(),
                    VarInfo {
                        ty: p.ty,
                        mutable: false,
                    },
                );
            }
        }
        let always_returns = self.check_block(&f.body);
        self.pop_scope();

        if f.ret_ty != Type::Unit && !always_returns {
            self.diags.push(Diagnostic::new(
                "Z1008",
                format!(
                    "function '{}' does not return a value of type '{}' on all paths",
                    f.name,
                    f.ret_ty.name()
                ),
                f.span,
            ));
        }
    }

    fn check_block(&mut self, block: &Block) -> bool {
        self.push_scope();
        let mut always_returns = false;
        for stmt in &block.stmts {
            if self.check_stmt(stmt) {
                always_returns = true;
            }
        }
        self.pop_scope();
        always_returns
    }

    fn check_stmt(&mut self, stmt: &Stmt) -> bool {
        match stmt {
            Stmt::Let {
                name,
                mutable,
                ty,
                init,
                span,
            } => {
                let init_ty = self.check_expr(init);
                let final_ty = match (ty, init_ty) {
                    (Some(annotated), Some(actual)) => {
                        if *annotated != actual {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!(
                                    "type mismatch: expected '{}', found '{}'",
                                    annotated.name(),
                                    actual.name()
                                ),
                                *span,
                            ));
                        }
                        *annotated
                    }
                    (Some(annotated), None) => *annotated,
                    (None, Some(actual)) => {
                        if actual == Type::Unit {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("cannot bind unit value '()' to '{}'", name),
                                *span,
                            ));
                        }
                        actual
                    }
                    (None, None) => Type::I64,
                };
                if let Some(scope) = self.scopes.last_mut() {
                    scope.insert(
                        name.clone(),
                        VarInfo {
                            ty: final_ty,
                            mutable: *mutable,
                        },
                    );
                }
                false
            }
            Stmt::Assign { name, value, span } => {
                let val_ty = self.check_expr(value);
                match self.lookup_var(name).cloned() {
                    None => self.diags.push(Diagnostic::new(
                        "Z1003",
                        format!("unknown variable '{}'", name),
                        *span,
                    )),
                    Some(info) => {
                        if !info.mutable {
                            self.diags.push(
                                Diagnostic::new(
                                    "Z2001",
                                    format!("cannot assign to immutable variable '{}'", name),
                                    *span,
                                )
                                .with_help(format!("declare '{}' with `var` instead of `let`", name)),
                            );
                        }
                        if let Some(vt) = val_ty {
                            if vt != info.ty {
                                self.diags.push(Diagnostic::new(
                                    "Z1005",
                                    format!(
                                        "cannot assign '{}' to variable '{}' of type '{}'",
                                        vt.name(),
                                        name,
                                        info.ty.name()
                                    ),
                                    *span,
                                ));
                            }
                        }
                    }
                }
                false
            }
            Stmt::If {
                cond,
                then_bb,
                else_bb,
                ..
            } => {
                if let Some(ct) = self.check_expr(cond) {
                    if ct != Type::Bool {
                        self.diags.push(Diagnostic::new(
                            "Z1005",
                            format!("if condition must be 'bool', found '{}'", ct.name()),
                            cond.span,
                        ));
                    }
                }
                let then_ret = self.check_block(then_bb);
                let else_ret = match else_bb {
                    Some(b) => self.check_block(b),
                    None => false,
                };
                then_ret && else_ret
            }
            Stmt::While { cond, body, .. } => {
                if let Some(ct) = self.check_expr(cond) {
                    if ct != Type::Bool {
                        self.diags.push(Diagnostic::new(
                            "Z1005",
                            format!("while condition must be 'bool', found '{}'", ct.name()),
                            cond.span,
                        ));
                    }
                }
                self.loop_depth += 1;
                self.check_block(body);
                self.loop_depth -= 1;
                false
            }
            Stmt::Return { value, span } => {
                match (value, self.current_ret) {
                    (None, Type::Unit) => {}
                    (None, expected) => self.diags.push(Diagnostic::new(
                        "Z1005",
                        format!("expected return value of type '{}'", expected.name()),
                        *span,
                    )),
                    (Some(expr), expected) => {
                        if let Some(actual) = self.check_expr(expr) {
                            if actual != expected {
                                self.diags.push(Diagnostic::new(
                                    "Z1005",
                                    format!(
                                        "return type mismatch: expected '{}', found '{}'",
                                        expected.name(),
                                        actual.name()
                                    ),
                                    expr.span,
                                ));
                            }
                        }
                    }
                }
                true
            }
            Stmt::Break { span } => {
                if self.loop_depth == 0 {
                    self.diags.push(Diagnostic::new(
                        "Z1007",
                        "'break' used outside of loop",
                        *span,
                    ));
                }
                false
            }
            Stmt::Continue { span } => {
                if self.loop_depth == 0 {
                    self.diags.push(Diagnostic::new(
                        "Z1007",
                        "'continue' used outside of loop",
                        *span,
                    ));
                }
                false
            }
            Stmt::Expr { expr, .. } => {
                self.check_expr(expr);
                false
            }
        }
    }

    fn check_expr(&mut self, expr: &Expr) -> Option<Type> {
        match &expr.kind {
            ExprKind::Int(_) => Some(Type::I64),
            ExprKind::Bool(_) => Some(Type::Bool),
            ExprKind::Ident(name) => match self.lookup_var(name) {
                Some(info) => Some(info.ty),
                None => {
                    self.diags.push(Diagnostic::new(
                        "Z1003",
                        format!("unknown variable '{}'", name),
                        expr.span,
                    ));
                    None
                }
            },
            ExprKind::Unary { op, expr: inner } => {
                let inner_ty = self.check_expr(inner)?;
                match (op, inner_ty) {
                    (UnaryOp::Neg, Type::I64) => Some(Type::I64),
                    (UnaryOp::Not, Type::Bool) => Some(Type::Bool),
                    _ => {
                        self.diags.push(Diagnostic::new(
                            "Z1005",
                            format!("invalid unary operand type '{}'", inner_ty.name()),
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
                    | BinaryOp::Div
                    | BinaryOp::Rem => {
                        if lt != Type::I64 {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("arithmetic requires 'i64', found '{}'", lt.name()),
                                expr.span,
                            ));
                            return None;
                        }
                        Some(Type::I64)
                    }
                    BinaryOp::Lt | BinaryOp::LtEq | BinaryOp::Gt | BinaryOp::GtEq => {
                        if lt != Type::I64 {
                            self.diags.push(Diagnostic::new(
                                "Z1005",
                                format!("ordering comparison requires 'i64', found '{}'", lt.name()),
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
            ExprKind::Call { callee, args } => {
                let sig = match self.funcs.get(callee).cloned() {
                    Some(s) => s,
                    None => {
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
                };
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
                for (i, arg) in args.iter().enumerate() {
                    if let Some(at) = self.check_expr(arg) {
                        if let Some(&expected) = sig.params.get(i) {
                            if at != expected {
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
                }
                Some(sig.ret_ty)
            }
        }
    }
}
