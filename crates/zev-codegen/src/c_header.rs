use std::fmt::Write as _;

use zev_syntax::ast::{Item, Program, TypeExpr};

fn c_hdr_ty(ty: &TypeExpr) -> String {
    match ty {
        TypeExpr::Unit | TypeExpr::Never => "void".to_string(),
        TypeExpr::Named { name, .. } => match name.as_str() {
            "i8" => "int8_t".to_string(),
            "i16" => "int16_t".to_string(),
            "i32" => "int32_t".to_string(),
            "i64" => "int64_t".to_string(),
            "isize" => "intptr_t".to_string(),
            "u8" => "uint8_t".to_string(),
            "u16" => "uint16_t".to_string(),
            "u32" => "uint32_t".to_string(),
            "u64" => "uint64_t".to_string(),
            "usize" => "size_t".to_string(),
            "f32" => "float".to_string(),
            "f64" => "double".to_string(),
            "bool" => "bool".to_string(),
            "char" => "char".to_string(),
            "str" => "const char*".to_string(),
            other => other.to_string(),
        },
        TypeExpr::RawPtr { .. } => "void*".to_string(),
        _ => "int64_t".to_string(),
    }
}

pub fn emit_c_header(prog: &Program) -> String {
    let mut h = String::from(
        "#pragma once\n#include <stdint.h>\n#include <stdbool.h>\n#include <stddef.h>\n\n",
    );
    for item in &prog.items {
        if let Item::Struct(s) = item {
            if s.is_pub && s.generics.is_empty() {
                let _ = writeln!(h, "typedef struct {{");
                for f in &s.fields {
                    let _ = writeln!(h, "    {} {};", c_hdr_ty(&f.ty), f.name);
                }
                let _ = writeln!(h, "}} {};\n", s.name);
            }
        }
    }
    for item in &prog.items {
        if let Item::Fn(f) = item {
            if f.is_pub && f.generics.is_empty() && f.name != "main" {
                let ret = f
                    .ret_type
                    .as_ref()
                    .map(c_hdr_ty)
                    .unwrap_or_else(|| "void".to_string());
                let params: Vec<String> = f
                    .params
                    .iter()
                    .map(|p| {
                        let ty = p
                            .ty
                            .as_ref()
                            .map(c_hdr_ty)
                            .unwrap_or_else(|| "int64_t".to_string());
                        format!("{ty} {}", p.name)
                    })
                    .collect();
                let sig = if params.is_empty() {
                    "void".to_string()
                } else {
                    params.join(", ")
                };
                let _ = writeln!(h, "{ret} {}({sig});", f.name);
            }
        }
    }
    h
}
