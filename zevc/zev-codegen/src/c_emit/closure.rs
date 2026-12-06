use std::collections::HashSet;

use zev_syntax::ast::*;

use crate::c_emit::{CEmitter, ClosureInfo};

impl CEmitter {
    pub(super) fn emit_closure_expr(
        &mut self,
        params: &[Param],
        ret: Option<&TypeExpr>,
        body: &Block,
    ) -> Result<String, String> {
        let mut bound: HashSet<String> = params.iter().map(|p| p.name.clone()).collect();
        let mut captures = Vec::new();
        let mut seen_caps = HashSet::new();
        self.collect_closure_captures(body, &mut bound, &mut seen_caps, &mut captures);

        let cid = self.tmp_counter;
        self.tmp_counter += 1;
        let env_name = format!("ZevClosureEnv_{cid}");
        let fn_name = format!("zev_closure_fn_{cid}");

        let ret_ty = ret.cloned();
        let ret_c = ret_ty
            .as_ref()
            .map(|t| self.c_type(t))
            .unwrap_or_else(|| "void".to_string());

        let mut param_c_tys = Vec::new();
        let mut param_sigs = vec!["void* __zev_env".to_string()];
        for p in params {
            let mut c_ty = p
                .ty
                .as_ref()
                .map(|t| self.c_type(t))
                .unwrap_or_else(|| "int64_t".to_string());
            if p.intent == Intent::Mut {
                c_ty.push('*');
            }
            param_c_tys.push(c_ty.clone());
            param_sigs.push(format!("{c_ty} {}", p.name));
        }
        let finfo = self.get_or_register_fn_type(&param_c_tys, &ret_c);
        let c_name = finfo.c_name;

        let mut def_buf = String::new();
        if !captures.is_empty() {
            def_buf.push_str("typedef struct {\n");
            for (cname, cty) in &captures {
                let c_ty = self.c_type(cty);
                def_buf.push_str(&format!("    {c_ty} {cname};\n"));
            }
            def_buf.push_str(&format!("}} {env_name};\n"));
        }

        let saved_out = std::mem::take(&mut self.out);
        let saved_indent = self.indent;
        let saved_mut_vars = std::mem::take(&mut self.mut_vars);
        let saved_var_types = std::mem::take(&mut self.var_types);
        let saved_ret = self.current_fn_ret.clone();

        for p in params {
            if p.intent == Intent::Mut {
                self.mut_vars.insert(p.name.clone());
            }
            if let Some(ty) = &p.ty {
                self.var_types.insert(p.name.clone(), ty.clone());
            }
        }
        for (cname, cty) in &captures {
            self.var_types.insert(cname.clone(), cty.clone());
        }
        self.current_fn_ret = ret_ty.clone();
        self.indent = 1;

        self.out.push_str(&format!(
            "static {ret_c} {fn_name}({}) {{\n",
            param_sigs.join(", ")
        ));
        if !captures.is_empty() {
            self.out.push_str(&format!(
                "    {env_name}* __env = ({env_name}*)__zev_env;\n"
            ));
            for (cname, cty) in &captures {
                let c_ty = self.c_type(cty);
                self.out
                    .push_str(&format!("    {c_ty} {cname} = __env->{cname};\n"));
            }
        } else {
            self.out.push_str("    (void)__zev_env;\n");
        }
        for s in &body.stmts {
            self.emit_stmt(s)?;
        }
        self.out.push_str("}\n");

        let fn_def = std::mem::replace(&mut self.out, saved_out);
        self.indent = saved_indent;
        self.mut_vars = saved_mut_vars;
        self.var_types = saved_var_types;
        self.current_fn_ret = saved_ret;

        def_buf.push_str(&fn_def);
        self.task_fns.push(def_buf);
        self.last_closure_info = Some(ClosureInfo {
            c_name: c_name.clone(),
            ret_ty,
        });

        if captures.is_empty() {
            Ok(format!("(({c_name}){{ .env = NULL, .fn = {fn_name} }})"))
        } else {
            let env_var = self.next_tmp("cenv");
            self.pre_stmts.push(format!(
                "{env_name}* {env_var} = ({env_name}*)malloc(sizeof({env_name}));"
            ));
            for (cname, _) in &captures {
                self.pre_stmts
                    .push(format!("{env_var}->{cname} = {cname};"));
            }
            Ok(format!(
                "(({c_name}){{ .env = {env_var}, .fn = {fn_name} }})"
            ))
        }
    }

    fn collect_closure_captures(
        &self,
        block: &Block,
        bound: &mut HashSet<String>,
        seen: &mut HashSet<String>,
        out: &mut Vec<(String, TypeExpr)>,
    ) {
        for s in &block.stmts {
            match s {
                Stmt::Binding { pattern, value, .. } => {
                    self.collect_closure_captures_expr(value, bound, seen, out);
                    if let Pattern::Ident(n) = pattern {
                        bound.insert(n.clone());
                    }
                }
                Stmt::Assign { target, value, .. } => {
                    self.collect_closure_captures_expr(target, bound, seen, out);
                    self.collect_closure_captures_expr(value, bound, seen, out);
                }
                Stmt::Return(Some(e), _) | Stmt::Defer(e, _) | Stmt::Expr(e, _) => {
                    self.collect_closure_captures_expr(e, bound, seen, out);
                }
                Stmt::If {
                    cond,
                    then_block,
                    else_branch,
                    ..
                } => {
                    self.collect_closure_captures_expr(cond, bound, seen, out);
                    self.collect_closure_captures(then_block, bound, seen, out);
                    if let Some(eb) = else_branch {
                        let tmp = Block {
                            stmts: vec![(**eb).clone()],
                            span: block.span,
                        };
                        self.collect_closure_captures(&tmp, bound, seen, out);
                    }
                }
                Stmt::While { cond, body, .. } => {
                    self.collect_closure_captures_expr(cond, bound, seen, out);
                    self.collect_closure_captures(body, bound, seen, out);
                }
                Stmt::For {
                    var_name,
                    iter,
                    body,
                    ..
                } => {
                    self.collect_closure_captures_expr(iter, bound, seen, out);
                    bound.insert(var_name.clone());
                    self.collect_closure_captures(body, bound, seen, out);
                }
                Stmt::Loop { body, .. } | Stmt::Unsafe { body, .. } => {
                    self.collect_closure_captures(body, bound, seen, out);
                }
                _ => {}
            }
        }
    }

    fn collect_closure_captures_expr(
        &self,
        expr: &Expr,
        bound: &mut HashSet<String>,
        seen: &mut HashSet<String>,
        out: &mut Vec<(String, TypeExpr)>,
    ) {
        match expr {
            Expr::Ident(n) => {
                if !bound.contains(n) && !seen.contains(n) {
                    if let Some(ty) = self.var_types.get(n) {
                        seen.insert(n.clone());
                        out.push((n.clone(), ty.clone()));
                    }
                }
            }
            Expr::Unary { expr: inner, .. }
            | Expr::Cast { expr: inner, .. }
            | Expr::Try(inner) => {
                self.collect_closure_captures_expr(inner, bound, seen, out);
            }
            Expr::Binary { left, right, .. } | Expr::Range { start: left, end: right, .. } => {
                self.collect_closure_captures_expr(left, bound, seen, out);
                self.collect_closure_captures_expr(right, bound, seen, out);
            }
            Expr::Field { obj, .. } => {
                self.collect_closure_captures_expr(obj, bound, seen, out);
            }
            Expr::Index { obj, index } => {
                self.collect_closure_captures_expr(obj, bound, seen, out);
                self.collect_closure_captures_expr(index, bound, seen, out);
            }
            Expr::Call { callee, args, .. } => {
                self.collect_closure_captures_expr(callee, bound, seen, out);
                for a in args {
                    self.collect_closure_captures_expr(&a.value, bound, seen, out);
                }
            }
            Expr::Tuple(items) | Expr::Array(items) => {
                for item in items {
                    self.collect_closure_captures_expr(item, bound, seen, out);
                }
            }
            Expr::StructLit { fields, .. } => {
                for (_, v) in fields {
                    self.collect_closure_captures_expr(v, bound, seen, out);
                }
            }
            _ => {}
        }
    }
}
