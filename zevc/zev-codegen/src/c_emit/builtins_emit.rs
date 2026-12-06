use zev_syntax::ast::*;

use crate::c_emit::CEmitter;

impl CEmitter {
    pub(super) fn emit_io_print(&mut self, newline: bool, args: &[CallArg]) -> Result<String, String> {
        if args.is_empty() {
            return Ok(if newline {
                "printf(\"\\n\")".to_string()
            } else {
                "0".to_string()
            });
        }
        let arg = &args[0].value;
        let rendered = self.emit_expr_str(arg)?;
        let nl = if newline { "\\n" } else { "" };
        let fmt = match arg {
            Expr::String(_) => format!("\"%s{nl}\""),
            Expr::Float(_) => format!("\"%f{nl}\""),
            Expr::Bool(_) => format!("\"%d{nl}\""),
            _ => format!("\"%lld{nl}\""),
        };
        let cast = match arg {
            Expr::String(_) => rendered,
            Expr::Float(_) => format!("(double)({rendered})"),
            _ => format!("(long long)({rendered})"),
        };
        Ok(format!("printf({fmt}, {cast})"))
    }

    pub(super) fn try_emit_builtin_call(
        &mut self,
        obj: &Expr,
        name: &str,
        type_args: &[TypeArg],
        args: &[CallArg],
    ) -> Result<Option<String>, String> {
        if name == "len" && args.is_empty() && self.slice_elem_c_of_expr(obj).is_some() {
            let o = self.emit_expr_str(obj)?;
            return Ok(Some(format!("((size_t)({o}.len))")));
        }

        if let Expr::GenericRef { name: gname, args: gargs } = obj {
            if gname == "Simd" {
                let (lanes, elem_c) = self.extract_simd_args(gargs);
                let sv = self.get_or_register_simd(&elem_c, lanes);
                if name == "splat" {
                    let v = args
                        .first()
                        .map(|a| self.emit_expr_str(&a.value))
                        .transpose()?
                        .unwrap_or_else(|| "0".to_string());
                    return Ok(Some(format!("{}({v})", sv.splat_fn)));
                }
                if name == "from" {
                    let mut vals = Vec::new();
                    for a in args {
                        vals.push(self.emit_expr_str(&a.value)?);
                    }
                    return Ok(Some(format!("({}){{ {} }}", sv.c_name, vals.join(", "))));
                }
            }
            if gname == "Channel" && name == "new" {
                let elem_c = gargs
                    .first()
                    .and_then(|a| match a {
                        TypeArg::Type(t) => Some(self.c_type(t)),
                        _ => None,
                    })
                    .unwrap_or_else(|| "int32_t".to_string());
                let cinfo = self.get_or_register_channel(&elem_c);
                let cap_s = args
                    .first()
                    .map(|a| self.emit_expr_str(&a.value))
                    .transpose()?
                    .unwrap_or_else(|| "16".to_string());
                return Ok(Some(format!("{}((size_t)({}))", cinfo.new_fn, cap_s)));
            }
        }

        if let Expr::Ident(mod_name) = obj {
            if mod_name == "env" && name == "arg_count" {
                return Ok(Some("((size_t)__zev_argc)".to_string()));
            }
            if mod_name == "env" && name == "arg" && !args.is_empty() {
                let idx_s = self.emit_expr_str(&args[0].value)?;
                return Ok(Some(format!(
                    "(((size_t)({idx_s}) < (size_t)__zev_argc) ? (const char*)__zev_argv[(size_t)({idx_s})] : \"\")"
                )));
            }
            if mod_name == "io" && (name == "println" || name == "print") {
                return Ok(Some(self.emit_io_print(name == "println", args)?));
            }
            if mod_name == "bytes" && name == "split_once" && args.len() >= 2 {
                let s = self.emit_expr_str(&args[0].value)?;
                let d = self.emit_expr_str(&args[1].value)?;
                return Ok(Some(format!("zev_bytes_split_once({s}, {d})")));
            }
            if mod_name == "TcpListener" && name == "bind" {
                let port = args
                    .first()
                    .map(|a| self.emit_expr_str(&a.value))
                    .transpose()?
                    .unwrap_or_else(|| "8080".to_string());
                return Ok(Some(format!("zev_tcp_bind((uint16_t)({port}))")));
            }
            if mod_name == "TcpStream" && name == "connect" && args.len() >= 2 {
                let host = self.emit_expr_str(&args[0].value)?;
                let port = self.emit_expr_str(&args[1].value)?;
                return Ok(Some(format!("zev_tcp_connect({host}, (uint16_t)({port}))")));
            }
            if mod_name == "File" && (name == "create" || name == "open") {
                let p = args
                    .first()
                    .map(|a| self.emit_expr_str(&a.value))
                    .transpose()?
                    .unwrap_or_else(|| "\"\"".to_string());
                return Ok(Some(format!("zev_file_{name}({p})")));
            }
            if name == "alloc" && self.active_regions.contains(mod_name) {
                let elem_c = type_args
                    .first()
                    .and_then(|a| match a {
                        TypeArg::Type(t) => Some(self.c_type(t)),
                        _ => None,
                    })
                    .unwrap_or_else(|| "uint8_t".to_string());
                let count_s = args
                    .first()
                    .map(|a| self.emit_expr_str(&a.value))
                    .transpose()?
                    .unwrap_or_else(|| "1".to_string());
                let sinfo = self.get_or_register_slice(&elem_c);
                return Ok(Some(format!(
                    "({}){{ .ptr = ({elem_c}*)zev_arena_alloc(&{mod_name}, sizeof({elem_c}) * (size_t)({count_s}), _Alignof({elem_c})), .len = (size_t)({count_s}) }}",
                    sinfo.c_name
                )));
            }
        }

        Ok(None)
    }
}
