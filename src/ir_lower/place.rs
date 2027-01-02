use crate::ast::*;
use crate::ir::*;

use super::FuncLowerer;

impl<'a> FuncLowerer<'a> {
    pub(super) fn lower_struct_fields_into(
        &mut self,
        ptr: VReg,
        base_off: i32,
        sname: &str,
        fields: &[(String, Expr)],
    ) {
        let layout = self.structs.get(sname).expect("sema validated").clone();
        for (fname, fexpr) in fields {
            let (fty, off) = layout.field(fname).expect("sema validated");
            let total_off = base_off + off as i32;
            if let ExprKind::StructInit {
                name: sub_name,
                fields: sub_fields,
                ..
            } = &fexpr.kind
            {
                self.lower_struct_fields_into(ptr, total_off, sub_name, sub_fields);
            } else if matches!(
                fty,
                Type::Str | Type::Slice(_) | Type::Option(_) | Type::Result(_, _) | Type::Enum(_)
            ) {
                let (w0, w1) = self.lower_pair_expr(fexpr);
                self.emit(Inst::StoreMem {
                    ptr,
                    offset: total_off,
                    src: w0,
                });
                self.emit(Inst::StoreMem {
                    ptr,
                    offset: total_off + 8,
                    src: w1,
                });
            } else {
                let val = self.lower_expr(fexpr);
                self.emit_store_field(ptr, total_off, val, fty, Some(sname));
            }
        }
    }

    /// Resolve a potentially chained field access (`r.origin.x`) into `(base_ptr, byte_offset, field_ty)`.
    pub(super) fn lower_field_addr(&mut self, expr: &Expr) -> (VReg, i32, Type) {
        match &expr.kind {
            ExprKind::Field { base, field } => {
                let (ptr, base_off, base_ty) = self.lower_field_addr(base);
                let sname = match base_ty {
                    Type::Struct(s) => s,
                    Type::Ref(inner) | Type::Mut(inner) => match *inner {
                        Type::Struct(s) => s,
                        _ => unreachable!(),
                    },
                    _ => unreachable!(),
                };
                let layout = self.structs.get(&sname).expect("sema validated");
                let (fty, foff) = layout.field(field).expect("sema validated");
                (ptr, base_off + foff as i32, fty.clone())
            }
            ExprKind::Ident(name) => {
                let (slot, bty, is_indirect) = self.lookup_var_ext(name);
                let ptr = self.new_vreg();
                match &bty {
                    Type::Struct(_) if !is_indirect => {
                        self.emit(Inst::AddrOfSlot { dst: ptr, slot });
                    }
                    _ => {
                        self.emit(Inst::LoadSlot { dst: ptr, slot });
                    }
                }
                (ptr, 0, bty)
            }
            _ => {
                let bty = self.infer_expr_type(expr);
                if let Type::Struct(ref sname) = bty
                    && !self.enums.contains_key(sname)
                {
                    let words = self.option_result_words(&bty);
                    let slot = self.new_slot(words);
                    let ptr = self.new_vreg();
                    self.emit(Inst::AddrOfSlot { dst: ptr, slot });
                    self.lower_sret_into(ptr, expr, &bty);
                    return (ptr, 0, bty);
                }
                let ptr = self.lower_expr(expr);
                (ptr, 0, bty)
            }
        }
    }
}
