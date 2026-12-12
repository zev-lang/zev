use std::collections::HashMap;

use crate::ast::*;

const MAX_DEPTH: usize = 64;
const MAX_STEPS: usize = 10_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CtfeVal {
    Int(i64),
    Bool(bool),
    Str(String),
}

pub struct CtfeEnv<'a> {
    pub const_fns: HashMap<String, &'a FnDecl>,
    pub consts: HashMap<String, CtfeVal>,
}

enum Flow {
    None,
    Return(CtfeVal),
}

impl<'a> CtfeEnv<'a> {
    pub fn from_program(prog: &'a Program) -> Self {
        let mut env = Self {
            const_fns: HashMap::new(),
            consts: HashMap::new(),
        };
        for item in &prog.items {
            if let Item::Fn(f) = item
                && f.is_const && f.body.is_some() {
                    env.const_fns.insert(f.name.clone(), f);
                }
        }
        for item in &prog.items {
            if let Item::Const { name, value, .. } = item
                && let Some(v) = env.eval(value) {
                    env.consts.insert(name.clone(), v);
                }
        }
        env
    }

    pub fn eval(&self, expr: &Expr) -> Option<CtfeVal> {
        let mut steps = 0usize;
        let mut locals = HashMap::new();
        self.eval_expr(expr, &mut locals, 0, &mut steps)
    }

    pub fn eval_int(&self, expr: &Expr) -> Option<i64> {
        match self.eval(expr)? {
            CtfeVal::Int(n) => Some(n),
            _ => None,
        }
    }

    fn parse_int_lit(s: &str) -> Option<i64> {
        let mut base = s;
        for suf in [
            "_i128", "_u128", "_isize", "_usize", "_i64", "_u64", "_i32", "_u32", "_i16", "_u16",
            "_i8", "_u8",
        ] {
            if let Some(stripped) = s.strip_suffix(suf) {
                base = stripped;
                break;
            }
        }
        let clean = base.replace('_', "");
        if let Some(hex) = clean.strip_prefix("0x").or_else(|| clean.strip_prefix("0X")) {
            i64::from_str_radix(hex, 16).ok()
        } else if let Some(bin) = clean.strip_prefix("0b").or_else(|| clean.strip_prefix("0B")) {
            i64::from_str_radix(bin, 2).ok()
        } else if let Some(oct) = clean.strip_prefix("0o").or_else(|| clean.strip_prefix("0O")) {
            i64::from_str_radix(oct, 8).ok()
        } else {
            clean.parse::<i64>().ok()
        }
    }

    fn eval_expr(
        &self,
        expr: &Expr,
        locals: &mut HashMap<String, CtfeVal>,
        depth: usize,
        steps: &mut usize,
    ) -> Option<CtfeVal> {
        *steps += 1;
        if depth > MAX_DEPTH || *steps > MAX_STEPS {
            return None;
        }
        match expr {
            Expr::Int(s) => Self::parse_int_lit(s).map(CtfeVal::Int),
            Expr::Bool(b) => Some(CtfeVal::Bool(*b)),
            Expr::String(s) => Some(CtfeVal::Str(s.clone())),
            Expr::Ident(name) => locals
                .get(name)
                .cloned()
                .or_else(|| self.consts.get(name).cloned()),
            Expr::Cast { expr: inner, .. } => self.eval_expr(inner, locals, depth, steps),
            Expr::Unary { op, expr: inner } => {
                let v = self.eval_expr(inner, locals, depth, steps)?;
                match (op.as_str(), v) {
                    ("-", CtfeVal::Int(n)) => n.checked_neg().map(CtfeVal::Int),
                    ("not", CtfeVal::Bool(b)) => Some(CtfeVal::Bool(!b)),
                    _ => None,
                }
            }
            Expr::Binary { left, op, right } => {
                if op == "and" {
                    let l = self.eval_expr(left, locals, depth, steps)?;
                    return match l {
                        CtfeVal::Bool(false) => Some(CtfeVal::Bool(false)),
                        CtfeVal::Bool(true) => self.eval_expr(right, locals, depth, steps),
                        _ => None,
                    };
                }
                if op == "or" {
                    let l = self.eval_expr(left, locals, depth, steps)?;
                    return match l {
                        CtfeVal::Bool(true) => Some(CtfeVal::Bool(true)),
                        CtfeVal::Bool(false) => self.eval_expr(right, locals, depth, steps),
                        _ => None,
                    };
                }
                let l = self.eval_expr(left, locals, depth, steps)?;
                let r = self.eval_expr(right, locals, depth, steps)?;
                match (op.as_str(), l, r) {
                    ("+", CtfeVal::Int(a), CtfeVal::Int(b)) => a.checked_add(b).map(CtfeVal::Int),
                    ("-", CtfeVal::Int(a), CtfeVal::Int(b)) => a.checked_sub(b).map(CtfeVal::Int),
                    ("*", CtfeVal::Int(a), CtfeVal::Int(b)) => a.checked_mul(b).map(CtfeVal::Int),
                    ("/", CtfeVal::Int(a), CtfeVal::Int(b)) if b != 0 => {
                        a.checked_div(b).map(CtfeVal::Int)
                    }
                    ("%", CtfeVal::Int(a), CtfeVal::Int(b)) if b != 0 => {
                        a.checked_rem(b).map(CtfeVal::Int)
                    }
                    ("<<", CtfeVal::Int(a), CtfeVal::Int(b)) if (0..64).contains(&b) => {
                        Some(CtfeVal::Int(a.wrapping_shl(b as u32)))
                    }
                    (">>", CtfeVal::Int(a), CtfeVal::Int(b)) if (0..64).contains(&b) => {
                        Some(CtfeVal::Int(a.wrapping_shr(b as u32)))
                    }
                    ("&", CtfeVal::Int(a), CtfeVal::Int(b)) => Some(CtfeVal::Int(a & b)),
                    ("|", CtfeVal::Int(a), CtfeVal::Int(b)) => Some(CtfeVal::Int(a | b)),
                    ("^", CtfeVal::Int(a), CtfeVal::Int(b)) => Some(CtfeVal::Int(a ^ b)),
                    ("==", CtfeVal::Int(a), CtfeVal::Int(b)) => Some(CtfeVal::Bool(a == b)),
                    ("!=", CtfeVal::Int(a), CtfeVal::Int(b)) => Some(CtfeVal::Bool(a != b)),
                    ("<", CtfeVal::Int(a), CtfeVal::Int(b)) => Some(CtfeVal::Bool(a < b)),
                    ("<=", CtfeVal::Int(a), CtfeVal::Int(b)) => Some(CtfeVal::Bool(a <= b)),
                    (">", CtfeVal::Int(a), CtfeVal::Int(b)) => Some(CtfeVal::Bool(a > b)),
                    (">=", CtfeVal::Int(a), CtfeVal::Int(b)) => Some(CtfeVal::Bool(a >= b)),
                    ("==", CtfeVal::Bool(a), CtfeVal::Bool(b)) => Some(CtfeVal::Bool(a == b)),
                    ("!=", CtfeVal::Bool(a), CtfeVal::Bool(b)) => Some(CtfeVal::Bool(a != b)),
                    ("==", CtfeVal::Str(a), CtfeVal::Str(b)) => Some(CtfeVal::Bool(a == b)),
                    ("!=", CtfeVal::Str(a), CtfeVal::Str(b)) => Some(CtfeVal::Bool(a != b)),
                    _ => None,
                }
            }
            Expr::If {
                cond,
                then_block,
                else_expr,
            } => {
                let CtfeVal::Bool(c) = self.eval_expr(cond, locals, depth, steps)? else {
                    return None;
                };
                if c {
                    let mut sub = locals.clone();
                    let (val, _) = self.eval_block_expr(then_block, &mut sub, depth + 1, steps)?;
                    for (k, v) in sub {
                        if locals.contains_key(&k) {
                            locals.insert(k, v);
                        }
                    }
                    val
                } else if let Some(el) = else_expr {
                    self.eval_expr(el, locals, depth + 1, steps)
                } else {
                    None
                }
            }
            Expr::Block(b) => {
                let mut sub = locals.clone();
                let (val, _) = self.eval_block_expr(b, &mut sub, depth + 1, steps)?;
                for (k, v) in sub {
                    if locals.contains_key(&k) {
                        locals.insert(k, v);
                    }
                }
                val
            }
            Expr::Call { callee, args, .. } => {
                let Expr::Ident(fname) = callee.as_ref() else {
                    return None;
                };
                let f = self.const_fns.get(fname)?;
                let body = f.body.as_ref()?;
                if args.len() != f.params.len() {
                    return None;
                }
                let mut fn_locals = HashMap::new();
                for (p, a) in f.params.iter().zip(args.iter()) {
                    let val = self.eval_expr(&a.value, locals, depth + 1, steps)?;
                    fn_locals.insert(p.name.clone(), val);
                }
                let (tail, flow) = self.eval_block_expr(body, &mut fn_locals, depth + 1, steps)?;
                match flow {
                    Flow::Return(v) => Some(v),
                    Flow::None => tail,
                }
            }
            _ => None,
        }
    }

    fn eval_block_expr(
        &self,
        block: &Block,
        locals: &mut HashMap<String, CtfeVal>,
        depth: usize,
        steps: &mut usize,
    ) -> Option<(Option<CtfeVal>, Flow)> {
        let len = block.stmts.len();
        for (idx, s) in block.stmts.iter().enumerate() {
            *steps += 1;
            if *steps > MAX_STEPS {
                return None;
            }
            if idx + 1 == len
                && let Stmt::Expr(tail, _) = s {
                    let v = self.eval_expr(tail, locals, depth, steps)?;
                    return Some((Some(v), Flow::None));
                }
            match self.eval_stmt(s, locals, depth, steps)? {
                Flow::None => {}
                Flow::Return(v) => return Some((Some(v.clone()), Flow::Return(v))),
            }
        }
        Some((None, Flow::None))
    }

    fn eval_stmt(
        &self,
        stmt: &Stmt,
        locals: &mut HashMap<String, CtfeVal>,
        depth: usize,
        steps: &mut usize,
    ) -> Option<Flow> {
        match stmt {
            Stmt::Binding {
                pattern: Pattern::Ident(name),
                value,
                ..
            } => {
                let v = self.eval_expr(value, locals, depth, steps)?;
                locals.insert(name.clone(), v);
                Some(Flow::None)
            }
            Stmt::Assign {
                target: Expr::Ident(name),
                op,
                value,
                ..
            } => {
                let rhs = self.eval_expr(value, locals, depth, steps)?;
                if op == "=" {
                    locals.insert(name.clone(), rhs);
                } else {
                    let cur = locals.get(name)?.clone();
                    let next = match (op.as_str(), cur, rhs) {
                        ("+=", CtfeVal::Int(a), CtfeVal::Int(b)) => CtfeVal::Int(a.checked_add(b)?),
                        ("-=", CtfeVal::Int(a), CtfeVal::Int(b)) => CtfeVal::Int(a.checked_sub(b)?),
                        ("*=", CtfeVal::Int(a), CtfeVal::Int(b)) => CtfeVal::Int(a.checked_mul(b)?),
                        _ => return None,
                    };
                    locals.insert(name.clone(), next);
                }
                Some(Flow::None)
            }
            Stmt::Return(Some(e), _) => {
                let v = self.eval_expr(e, locals, depth, steps)?;
                Some(Flow::Return(v))
            }
            Stmt::If {
                cond,
                then_block,
                else_branch,
                ..
            } => {
                let CtfeVal::Bool(c) = self.eval_expr(cond, locals, depth, steps)? else {
                    return None;
                };
                if c {
                    let (_, flow) = self.eval_block_expr(then_block, locals, depth, steps)?;
                    Some(flow)
                } else if let Some(eb) = else_branch {
                    self.eval_stmt(eb, locals, depth, steps)
                } else {
                    Some(Flow::None)
                }
            }
            Stmt::While { cond, body, .. } => {
                loop {
                    *steps += 1;
                    if *steps > MAX_STEPS {
                        return None;
                    }
                    let CtfeVal::Bool(c) = self.eval_expr(cond, locals, depth, steps)? else {
                        return None;
                    };
                    if !c {
                        break;
                    }
                    let (_, flow) = self.eval_block_expr(body, locals, depth, steps)?;
                    if let Flow::Return(_) = flow {
                        return Some(flow);
                    }
                }
                Some(Flow::None)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Lexer, Parser};

    #[test]
    fn ctfe_respects_recursion_and_step_limits() {
        let src = r#"
const fn inf_rec(n: i64) -> i64 {
    return inf_rec(n + 1)
}
const fn inf_loop() -> i64 {
    var i: i64 = 0
    while true {
        i = i + 1
    }
    return i
}
const A: i64 = inf_rec(0)
const B: i64 = inf_loop()
const C: i64 = 1 + 2 * 3
"#;
        let (toks, _) = Lexer::new("ctfe.zev", src).tokenize();
        let (prog, _) = Parser::new("ctfe.zev", &toks).parse_program();
        let env = CtfeEnv::from_program(&prog);
        assert!(!env.consts.contains_key("A"));
        assert!(!env.consts.contains_key("B"));
        assert_eq!(env.consts.get("C"), Some(&CtfeVal::Int(7)));
    }

    #[test]
    fn format_type_expr_formats_all_variants() {
        let ty = TypeExpr::ErrorUnion {
            ok: Box::new(TypeExpr::View {
                region: Some("R".to_string()),
                inner: Box::new(TypeExpr::Named {
                    name: "Slice".to_string(),
                    args: vec![TypeArg::Type(TypeExpr::Named {
                        name: "u8".to_string(),
                        args: Vec::new(),
                    })],
                }),
            }),
            err: Box::new(TypeExpr::Fn {
                params: vec![TypeExpr::Named {
                    name: "i32".to_string(),
                    args: Vec::new(),
                }],
                ret: Box::new(TypeExpr::Unit),
            }),
        };
        assert_eq!(crate::fmt::format_type_expr(&ty), "view<R> Slice<u8> ! fn(i32)");
    }
}
