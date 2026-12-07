use std::collections::HashSet;
use std::fmt::Write;
use std::fs;
use std::process::Command;

use zev_syntax::ast::*;

#[derive(Debug, Clone)]
pub struct VkKernelArtifact {
    pub fn_name: String,
    pub spirv_words: Vec<u32>,
    pub buffer_params: Vec<bool>, // true = mut (writeback), false = readonly
    pub scalar_params: Vec<(String, String)>, // (glsl_c_type, name)
    pub param_order: Vec<VkParamKind>,
}

#[derive(Debug, Clone)]
pub enum VkParamKind {
    Buffer(usize),
    Scalar(usize),
}

pub fn glslang_available() -> bool {
    Command::new("glslangValidator")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

pub fn compile_gpu_kernel_to_spirv(f: &FnDecl) -> Option<VkKernelArtifact> {
    if !glslang_available() {
        return None;
    }

    let mut glsl_header = String::from("#version 450\n");
    let mut need_u8 = false;
    let mut need_f16 = false;
    let mut glsl_decls = String::new();
    glsl_decls.push_str("layout(local_size_x = 64, local_size_y = 1, local_size_z = 1) in;\n\n");

    let mut buffer_params = Vec::new();
    let mut scalar_params = Vec::new();
    let mut param_order = Vec::new();
    let mut buffer_names = HashSet::new();
    let mut scalar_names = HashSet::new();
    let mut bool_scalars = HashSet::new();
    let mut shared_arrays = HashSet::new();
    let mut shared_decls = String::new();

    for p in &f.params {
        let Some(ty) = &p.ty else { return None };
        if let Some(elem_glsl) = device_slice_elem_glsl(ty) {
            if elem_glsl == "uint8_t" {
                need_u8 = true;
            } else if elem_glsl == "float16_t" {
                need_f16 = true;
            }
            let bidx = buffer_params.len();
            let readonly = if p.intent == Intent::Mut { "" } else { "readonly " };
            let _ = writeln!(
                glsl_decls,
                "layout(std430, binding = {bidx}) {readonly}buffer Buf_{} {{ {elem_glsl} data[]; }} buf_{};",
                p.name, p.name
            );
            buffer_params.push(p.intent == Intent::Mut);
            buffer_names.insert(p.name.clone());
            param_order.push(VkParamKind::Buffer(bidx));
        } else if let Some((glsl_ty, c_ty, is_bool)) = scalar_glsl_and_c(ty) {
            if glsl_ty == "uint8_t" {
                need_u8 = true;
            } else if glsl_ty == "float16_t" {
                need_f16 = true;
            }
            let sidx = scalar_params.len();
            scalar_params.push((c_ty, format!("{glsl_ty} {}", p.name)));
            scalar_names.insert(p.name.clone());
            if is_bool {
                bool_scalars.insert(p.name.clone());
            }
            param_order.push(VkParamKind::Scalar(sidx));
        } else {
            return None;
        }
    }

    if !scalar_params.is_empty() {
        glsl_decls.push_str("layout(push_constant) uniform Push {\n");
        for (_, decl) in &scalar_params {
            let _ = writeln!(glsl_decls, "    {decl};");
        }
        glsl_decls.push_str("} pc;\n\n");
    }

    let body = f.body.as_ref()?;
    let mut glsl_body = String::new();
    glsl_body.push_str("void main() {\n");
    let mut ctx = GlslCtx {
        bufs: &buffer_names,
        scalars: &scalar_names,
        bool_scalars: &bool_scalars,
        shared_arrays: &mut shared_arrays,
        shared_decls: &mut shared_decls,
        need_u8: &mut need_u8,
        need_f16: &mut need_f16,
    };
    emit_glsl_block(body, 1, &mut ctx, &mut glsl_body)?;
    glsl_body.push_str("}\n");

    if need_u8 {
        glsl_header.push_str("#extension GL_EXT_shader_8bit_storage : require\n");
        glsl_header.push_str("#extension GL_EXT_shader_explicit_arithmetic_types_int8 : require\n");
    }
    if need_f16 {
        glsl_header.push_str("#extension GL_EXT_shader_16bit_storage : require\n");
        glsl_header.push_str("#extension GL_EXT_shader_explicit_arithmetic_types_float16 : require\n");
    }
    let glsl = format!("{glsl_header}{glsl_decls}{shared_decls}\n{glsl_body}");

    let spirv_words = compile_glsl_to_spirv(&f.name, &glsl)?;

    Some(VkKernelArtifact {
        fn_name: f.name.clone(),
        spirv_words,
        buffer_params,
        scalar_params,
        param_order,
    })
}

fn compile_glsl_to_spirv(tag: &str, glsl: &str) -> Option<Vec<u32>> {
    let hash = crate::fnv1a_hash(glsl.as_bytes());
    let cache_path = crate::cache_dir().join(format!("{tag}_{hash:016x}.spv"));
    if let Ok(cached_bytes) = fs::read(&cache_path) {
        if !cached_bytes.is_empty() && cached_bytes.len() % 4 == 0 {
            return Some(
                cached_bytes
                    .chunks_exact(4)
                    .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                    .collect(),
            );
        }
    }

    if !glslang_available() {
        return None;
    }
    let pid = std::process::id();
    let comp_path = std::env::temp_dir().join(format!("zev_vk_{pid}_{tag}.comp"));
    let spv_path = std::env::temp_dir().join(format!("zev_vk_{pid}_{tag}.spv"));
    fs::write(&comp_path, glsl).ok()?;

    let out = Command::new("glslangValidator")
        .arg("-V")
        .arg("-S")
        .arg("comp")
        .arg("-o")
        .arg(&spv_path)
        .arg(&comp_path)
        .output()
        .ok()?;
    let _ = fs::remove_file(&comp_path);
    if !out.status.success() {
        let _ = fs::remove_file(&spv_path);
        return None;
    }

    let bytes = fs::read(&spv_path).ok()?;
    let _ = fs::remove_file(&spv_path);
    if bytes.len() % 4 != 0 {
        return None;
    }
    if let Some(parent) = cache_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(&cache_path, &bytes);
    Some(
        bytes
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect(),
    )
}

pub fn compile_npu_matmul_to_spirv(elem_c: &str) -> Option<Vec<u32>> {
    if elem_c != "float" {
        return None;
    }
    let glsl = r#"#version 450
layout(local_size_x = 64, local_size_y = 1, local_size_z = 1) in;
layout(std430, binding = 0) readonly buffer BufA { float data[]; } a;
layout(std430, binding = 1) readonly buffer BufB { float data[]; } b;
layout(std430, binding = 2) buffer BufC { float data[]; } c;
layout(push_constant) uniform Push {
    uint m;
    uint k;
    uint n;
} pc;
void main() {
    uint idx = uint(gl_GlobalInvocationID.x);
    if (idx >= pc.m * pc.n) return;
    uint row = idx / pc.n;
    uint col = idx % pc.n;
    float acc = 0.0;
    for (uint i = 0u; i < pc.k; i++) {
        acc += a.data[row * pc.k + i] * b.data[i * pc.n + col];
    }
    c.data[idx] = acc;
}
"#;
    compile_glsl_to_spirv("npu_matmul_f32", glsl)
}

pub fn compile_npu_relu_to_spirv(elem_c: &str) -> Option<Vec<u32>> {
    if elem_c != "float" {
        return None;
    }
    let glsl = r#"#version 450
layout(local_size_x = 64, local_size_y = 1, local_size_z = 1) in;
layout(std430, binding = 0) readonly buffer BufA { float data[]; } a;
layout(std430, binding = 1) buffer BufC { float data[]; } c;
layout(push_constant) uniform Push {
    uint len;
} pc;
void main() {
    uint idx = uint(gl_GlobalInvocationID.x);
    if (idx >= pc.len) return;
    float v = a.data[idx];
    c.data[idx] = v > 0.0 ? v : 0.0;
}
"#;
    compile_glsl_to_spirv("npu_relu_f32", glsl)
}

struct GlslCtx<'a> {
    bufs: &'a HashSet<String>,
    scalars: &'a HashSet<String>,
    bool_scalars: &'a HashSet<String>,
    shared_arrays: &'a mut HashSet<String>,
    shared_decls: &'a mut String,
    need_u8: &'a mut bool,
    need_f16: &'a mut bool,
}

fn device_slice_elem_glsl(ty: &TypeExpr) -> Option<&'static str> {
    if let TypeExpr::Named { name, args } = ty {
        if name == "DeviceSlice" {
            if let Some(TypeArg::Type(TypeExpr::Named { name: elem, .. })) = args.first() {
                return match elem.as_str() {
                    "u8" => Some("uint8_t"),
                    "i32" => Some("int"),
                    "u32" | "usize" => Some("uint"),
                    "f16" => Some("float16_t"),
                    "f32" => Some("float"),
                    _ => None,
                };
            }
        }
    }
    None
}

fn scalar_glsl_and_c(ty: &TypeExpr) -> Option<(&'static str, String, bool)> {
    if let TypeExpr::Named { name, .. } = ty {
        match name.as_str() {
            "u8" => Some(("uint8_t", "uint8_t".to_string(), false)),
            "i32" => Some(("int", "int32_t".to_string(), false)),
            "u32" | "usize" => Some(("uint", "uint32_t".to_string(), false)),
            "f16" => Some(("float16_t", "_Float16".to_string(), false)),
            "f32" => Some(("float", "float".to_string(), false)),
            "bool" => Some(("uint", "uint32_t".to_string(), true)),
            _ => None,
        }
    } else {
        None
    }
}

fn emit_glsl_block(
    block: &Block,
    indent: usize,
    ctx: &mut GlslCtx,
    out: &mut String,
) -> Option<()> {
    for s in &block.stmts {
        emit_glsl_stmt(s, indent, ctx, out)?;
    }
    Some(())
}

fn emit_glsl_stmt(
    stmt: &Stmt,
    indent: usize,
    ctx: &mut GlslCtx,
    out: &mut String,
) -> Option<()> {
    let pad = "    ".repeat(indent);
    match stmt {
        Stmt::Binding {
            pattern, ty, value, ..
        } => {
            let Pattern::Ident(name) = pattern else { return None };
            if let Expr::Call {
                callee, type_args, ..
            } = value
            {
                if let Expr::Field { obj, name: mname } = callee.as_ref() {
                    if matches!(obj.as_ref(), Expr::Ident(m) if m == "gpu") && mname == "shared" {
                        let elem_ty = type_args.first().and_then(|a| match a {
                            TypeArg::Type(t) => scalar_glsl_and_c(t).map(|(g, _, _)| g),
                            _ => None,
                        })?;
                        let size_str = type_args.get(1).and_then(|a| match a {
                            TypeArg::Int(n) => Some(n.as_str()),
                            _ => None,
                        })?;
                        if elem_ty == "uint8_t" {
                            *ctx.need_u8 = true;
                        } else if elem_ty == "float16_t" {
                            *ctx.need_f16 = true;
                        }
                        let _ = writeln!(ctx.shared_decls, "shared {elem_ty} {name}[{size_str}];");
                        ctx.shared_arrays.insert(name.clone());
                        return Some(());
                    }
                }
            }
            let gty = ty
                .as_ref()
                .and_then(|t| scalar_glsl_and_c(t).map(|(g, _, is_b)| if is_b { "bool" } else { g }))
                .unwrap_or("uint");
            if gty == "uint8_t" {
                *ctx.need_u8 = true;
            } else if gty == "float16_t" {
                *ctx.need_f16 = true;
            }
            let val = emit_glsl_expr(value, ctx)?;
            let _ = writeln!(out, "{pad}{gty} {name} = {val};");
            Some(())
        }
        Stmt::Assign {
            target, op, value, ..
        } => {
            let lhs = emit_glsl_expr(target, ctx)?;
            let rhs = emit_glsl_expr(value, ctx)?;
            let _ = writeln!(out, "{pad}{lhs} {op} {rhs};");
            Some(())
        }
        Stmt::If {
            cond,
            then_block,
            else_branch,
            ..
        } => {
            let c = emit_glsl_expr(cond, ctx)?;
            let _ = writeln!(out, "{pad}if ({c}) {{");
            emit_glsl_block(then_block, indent + 1, ctx, out)?;
            if let Some(eb) = else_branch {
                let _ = writeln!(out, "{pad}}} else {{");
                emit_glsl_stmt(eb, indent + 1, ctx, out)?;
            }
            let _ = writeln!(out, "{pad}}}");
            Some(())
        }
        Stmt::While { cond, body, .. } => {
            let c = emit_glsl_expr(cond, ctx)?;
            let _ = writeln!(out, "{pad}while ({c}) {{");
            emit_glsl_block(body, indent + 1, ctx, out)?;
            let _ = writeln!(out, "{pad}}}");
            Some(())
        }
        Stmt::For {
            var_name,
            iter,
            body,
            ..
        } => {
            if let Expr::Range {
                start,
                end,
                inclusive,
            } = iter
            {
                let s = emit_glsl_expr(start, ctx)?;
                let e = emit_glsl_expr(end, ctx)?;
                let cmp = if *inclusive { "<=" } else { "<" };
                let _ = writeln!(
                    out,
                    "{pad}for (uint {var_name} = uint({s}); {var_name} {cmp} uint({e}); {var_name}++) {{"
                );
                emit_glsl_block(body, indent + 1, ctx, out)?;
                let _ = writeln!(out, "{pad}}}");
                Some(())
            } else {
                None
            }
        }
        Stmt::Break(_) => {
            let _ = writeln!(out, "{pad}break;");
            Some(())
        }
        Stmt::Continue(_) => {
            let _ = writeln!(out, "{pad}continue;");
            Some(())
        }
        Stmt::Return(None, _) => {
            let _ = writeln!(out, "{pad}return;");
            Some(())
        }
        Stmt::Expr(e, _) => {
            if let Expr::Call { callee, .. } = e {
                if let Expr::Field { obj, name } = callee.as_ref() {
                    if matches!(obj.as_ref(), Expr::Ident(m) if m == "gpu") && name == "barrier" {
                        let _ = writeln!(out, "{pad}barrier(); memoryBarrierShared();");
                        return Some(());
                    }
                }
            }
            let es = emit_glsl_expr(e, ctx)?;
            let _ = writeln!(out, "{pad}{es};");
            Some(())
        }
        _ => None,
    }
}

fn emit_glsl_expr(expr: &Expr, ctx: &mut GlslCtx) -> Option<String> {
    match expr {
        Expr::Int(n) => Some(n.clone()),
        Expr::Float(f) => Some(f.clone()),
        Expr::Bool(b) => Some(b.to_string()),
        Expr::Ident(n) => {
            if ctx.bufs.contains(n) {
                Some(format!("buf_{n}"))
            } else if ctx.bool_scalars.contains(n) {
                Some(format!("(pc.{n} != 0u)"))
            } else if ctx.scalars.contains(n) {
                Some(format!("pc.{n}"))
            } else {
                Some(n.clone())
            }
        }
        Expr::Unary { op, expr } => {
            let e = emit_glsl_expr(expr, ctx)?;
            let gop = if op == "not" { "!" } else { op.as_str() };
            Some(format!("({gop}{e})"))
        }
        Expr::Binary { left, op, right } => {
            let l = emit_glsl_expr(left, ctx)?;
            let r = emit_glsl_expr(right, ctx)?;
            let gop = match op.as_str() {
                "and" => "&&",
                "or" => "||",
                other => other,
            };
            Some(format!("({l} {gop} {r})"))
        }
        Expr::Cast { expr: inner, ty } => {
            let e = emit_glsl_expr(inner, ctx)?;
            let (gty, _, is_b) = scalar_glsl_and_c(ty)?;
            if gty == "uint8_t" {
                *ctx.need_u8 = true;
            } else if gty == "float16_t" {
                *ctx.need_f16 = true;
            }
            let cast_ty = if is_b { "bool" } else { gty };
            Some(format!("{cast_ty}({e})"))
        }
        Expr::Index { obj, index } => {
            let i = emit_glsl_expr(index, ctx)?;
            if let Expr::Ident(n) = obj.as_ref() {
                if ctx.shared_arrays.contains(n) {
                    return Some(format!("{n}[{i}]"));
                }
            }
            let o = emit_glsl_expr(obj, ctx)?;
            Some(format!("{o}.data[{i}]"))
        }
        Expr::Call { callee, .. } => {
            if let Expr::Field { obj, name } = callee.as_ref() {
                if let Expr::Ident(m) = obj.as_ref() {
                    if m == "gpu" {
                        return match name.as_str() {
                            "global_id" => Some("uint(gl_GlobalInvocationID.x)".to_string()),
                            "local_id" => Some("uint(gl_LocalInvocationID.x)".to_string()),
                            "group_id" => Some("uint(gl_WorkGroupID.x)".to_string()),
                            _ => None,
                        };
                    }
                }
            }
            None
        }
        _ => None,
    }
}

pub fn emit_vulkan_runtime_c() -> &'static str {
    r#"
#include <vulkan/vulkan.h>

typedef struct {
    void* ptr;
    size_t byte_len;
    bool writeback;
} ZevVkBuf;

static uint32_t zev_vk_find_mem(VkPhysicalDevice phys, uint32_t type_bits, VkMemoryPropertyFlags props) {
    VkPhysicalDeviceMemoryProperties mp;
    vkGetPhysicalDeviceMemoryProperties(phys, &mp);
    for (uint32_t i = 0; i < mp.memoryTypeCount; i++) {
        if ((type_bits & (1u << i)) && (mp.memoryTypes[i].propertyFlags & props) == props) {
            return i;
        }
    }
    return UINT32_MAX;
}

static bool zev_vk_dispatch(
    const uint32_t* spv,
    size_t spv_bytes,
    uint32_t total_threads,
    ZevVkBuf* bufs,
    uint32_t num_bufs,
    const void* push_data,
    uint32_t push_bytes
) {
    if (total_threads == 0) return true;
    if (num_bufs == 0) return false;
    VkApplicationInfo app = { .sType = VK_STRUCTURE_TYPE_APPLICATION_INFO, .pApplicationName = "zev", .apiVersion = VK_API_VERSION_1_0 };
    VkInstanceCreateInfo ici = { .sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, .pApplicationInfo = &app };
    VkInstance inst = VK_NULL_HANDLE;
    if (vkCreateInstance(&ici, NULL, &inst) != VK_SUCCESS) return false;

    uint32_t dev_count = 0;
    vkEnumeratePhysicalDevices(inst, &dev_count, NULL);
    if (dev_count == 0) { vkDestroyInstance(inst, NULL); return false; }
    VkPhysicalDevice* devs = (VkPhysicalDevice*)malloc(sizeof(VkPhysicalDevice) * dev_count);
    vkEnumeratePhysicalDevices(inst, &dev_count, devs);
    VkPhysicalDevice phys = devs[0];
    for (uint32_t i = 0; i < dev_count; i++) {
        VkPhysicalDeviceProperties props;
        vkGetPhysicalDeviceProperties(devs[i], &props);
        if (props.deviceType == VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU || props.deviceType == VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU) {
            phys = devs[i];
            break;
        }
    }
    free(devs);

    uint32_t qf_count = 0;
    vkGetPhysicalDeviceQueueFamilyProperties(phys, &qf_count, NULL);
    VkQueueFamilyProperties* qfs = (VkQueueFamilyProperties*)malloc(sizeof(VkQueueFamilyProperties) * qf_count);
    vkGetPhysicalDeviceQueueFamilyProperties(phys, &qf_count, qfs);
    uint32_t qfamily = UINT32_MAX;
    for (uint32_t i = 0; i < qf_count; i++) {
        if (qfs[i].queueFlags & VK_QUEUE_COMPUTE_BIT) { qfamily = i; break; }
    }
    free(qfs);
    if (qfamily == UINT32_MAX) { vkDestroyInstance(inst, NULL); return false; }

    float prio = 1.0f;
    VkDeviceQueueCreateInfo qci = { .sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, .queueFamilyIndex = qfamily, .queueCount = 1, .pQueuePriorities = &prio };
    VkDeviceCreateInfo dci = { .sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, .queueCreateInfoCount = 1, .pQueueCreateInfos = &qci };
    VkDevice dev = VK_NULL_HANDLE;
    if (vkCreateDevice(phys, &dci, NULL, &dev) != VK_SUCCESS) { vkDestroyInstance(inst, NULL); return false; }

    VkQueue queue;
    vkGetDeviceQueue(dev, qfamily, 0, &queue);

    VkShaderModuleCreateInfo smci = { .sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO, .codeSize = spv_bytes, .pCode = spv };
    VkShaderModule sm = VK_NULL_HANDLE;
    if (vkCreateShaderModule(dev, &smci, NULL, &sm) != VK_SUCCESS) { vkDestroyDevice(dev, NULL); vkDestroyInstance(inst, NULL); return false; }

    VkDescriptorSetLayoutBinding* bindings = (VkDescriptorSetLayoutBinding*)calloc(num_bufs, sizeof(VkDescriptorSetLayoutBinding));
    for (uint32_t i = 0; i < num_bufs; i++) {
        bindings[i].binding = i;
        bindings[i].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
        bindings[i].descriptorCount = 1;
        bindings[i].stageFlags = VK_SHADER_STAGE_COMPUTE_BIT;
    }
    VkDescriptorSetLayoutCreateInfo dslci = { .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO, .bindingCount = num_bufs, .pBindings = bindings };
    VkDescriptorSetLayout dsl = VK_NULL_HANDLE;
    vkCreateDescriptorSetLayout(dev, &dslci, NULL, &dsl);
    free(bindings);

    VkPushConstantRange pcr = { .stageFlags = VK_SHADER_STAGE_COMPUTE_BIT, .offset = 0, .size = push_bytes };
    VkPipelineLayoutCreateInfo plci = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
        .setLayoutCount = 1,
        .pSetLayouts = &dsl,
        .pushConstantRangeCount = push_bytes > 0 ? 1u : 0u,
        .pPushConstantRanges = push_bytes > 0 ? &pcr : NULL
    };
    VkPipelineLayout pl = VK_NULL_HANDLE;
    vkCreatePipelineLayout(dev, &plci, NULL, &pl);

    VkComputePipelineCreateInfo cpci = {
        .sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO,
        .stage = { .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, .stage = VK_SHADER_STAGE_COMPUTE_BIT, .module = sm, .pName = "main" },
        .layout = pl
    };
    VkPipeline pipe = VK_NULL_HANDLE;
    vkCreateComputePipelines(dev, VK_NULL_HANDLE, 1, &cpci, NULL, &pipe);

    VkBuffer* vk_bufs = (VkBuffer*)calloc(num_bufs, sizeof(VkBuffer));
    VkDeviceMemory* vk_mems = (VkDeviceMemory*)calloc(num_bufs, sizeof(VkDeviceMemory));
    VkDescriptorBufferInfo* dbis = (VkDescriptorBufferInfo*)calloc(num_bufs, sizeof(VkDescriptorBufferInfo));

    for (uint32_t i = 0; i < num_bufs; i++) {
        VkDeviceSize sz = bufs[i].byte_len > 0 ? (VkDeviceSize)bufs[i].byte_len : 4;
        VkBufferCreateInfo bci = { .sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .size = sz, .usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT, .sharingMode = VK_SHARING_MODE_EXCLUSIVE };
        vkCreateBuffer(dev, &bci, NULL, &vk_bufs[i]);
        VkMemoryRequirements mr;
        vkGetBufferMemoryRequirements(dev, vk_bufs[i], &mr);
        uint32_t mtype = zev_vk_find_mem(phys, mr.memoryTypeBits, VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT);
        if (mtype == UINT32_MAX) {
            for (uint32_t j = 0; j <= i; j++) {
                if (vk_bufs[j]) vkDestroyBuffer(dev, vk_bufs[j], NULL);
                if (vk_mems[j]) vkFreeMemory(dev, vk_mems[j], NULL);
            }
            free(vk_bufs); free(vk_mems); free(dbis);
            vkDestroyPipeline(dev, pipe, NULL);
            vkDestroyPipelineLayout(dev, pl, NULL);
            vkDestroyDescriptorSetLayout(dev, dsl, NULL);
            vkDestroyShaderModule(dev, sm, NULL);
            vkDestroyDevice(dev, NULL);
            vkDestroyInstance(inst, NULL);
            return false;
        }
        VkMemoryAllocateInfo mai = { .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, .allocationSize = mr.size, .memoryTypeIndex = mtype };
        if (vkAllocateMemory(dev, &mai, NULL, &vk_mems[i]) != VK_SUCCESS || vkBindBufferMemory(dev, vk_bufs[i], vk_mems[i], 0) != VK_SUCCESS) {
            for (uint32_t j = 0; j <= i; j++) {
                if (vk_bufs[j]) vkDestroyBuffer(dev, vk_bufs[j], NULL);
                if (vk_mems[j]) vkFreeMemory(dev, vk_mems[j], NULL);
            }
            free(vk_bufs); free(vk_mems); free(dbis);
            vkDestroyPipeline(dev, pipe, NULL);
            vkDestroyPipelineLayout(dev, pl, NULL);
            vkDestroyDescriptorSetLayout(dev, dsl, NULL);
            vkDestroyShaderModule(dev, sm, NULL);
            vkDestroyDevice(dev, NULL);
            vkDestroyInstance(inst, NULL);
            return false;
        }
        if (bufs[i].ptr && bufs[i].byte_len > 0) {
            void* mapped = NULL;
            if (vkMapMemory(dev, vk_mems[i], 0, sz, 0, &mapped) == VK_SUCCESS && mapped != NULL) {
                memcpy(mapped, bufs[i].ptr, bufs[i].byte_len);
                vkUnmapMemory(dev, vk_mems[i]);
            }
        }
        dbis[i].buffer = vk_bufs[i];
        dbis[i].offset = 0;
        dbis[i].range = sz;
    }

    VkDescriptorPoolSize dps = { .type = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, .descriptorCount = num_bufs };
    VkDescriptorPoolCreateInfo dpci = { .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO, .maxSets = 1, .poolSizeCount = 1, .pPoolSizes = &dps };
    VkDescriptorPool dp = VK_NULL_HANDLE;
    vkCreateDescriptorPool(dev, &dpci, NULL, &dp);

    VkDescriptorSetAllocateInfo dsai = { .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO, .descriptorPool = dp, .descriptorSetCount = 1, .pSetLayouts = &dsl };
    VkDescriptorSet ds = VK_NULL_HANDLE;
    vkAllocateDescriptorSets(dev, &dsai, &ds);

    VkWriteDescriptorSet* writes = (VkWriteDescriptorSet*)calloc(num_bufs, sizeof(VkWriteDescriptorSet));
    for (uint32_t i = 0; i < num_bufs; i++) {
        writes[i].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
        writes[i].dstSet = ds;
        writes[i].dstBinding = i;
        writes[i].descriptorCount = 1;
        writes[i].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
        writes[i].pBufferInfo = &dbis[i];
    }
    vkUpdateDescriptorSets(dev, num_bufs, writes, 0, NULL);
    free(writes);

    VkCommandPoolCreateInfo cmdpci = { .sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO, .queueFamilyIndex = qfamily };
    VkCommandPool cmdp = VK_NULL_HANDLE;
    vkCreateCommandPool(dev, &cmdpci, NULL, &cmdp);

    VkCommandBufferAllocateInfo cbai = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, .commandPool = cmdp, .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY, .commandBufferCount = 1 };
    VkCommandBuffer cb = VK_NULL_HANDLE;
    vkAllocateCommandBuffers(dev, &cbai, &cb);

    VkCommandBufferBeginInfo cbbi = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO, .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT };
    vkBeginCommandBuffer(cb, &cbbi);
    vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_COMPUTE, pipe);
    vkCmdBindDescriptorSets(cb, VK_PIPELINE_BIND_POINT_COMPUTE, pl, 0, 1, &ds, 0, NULL);
    if (push_bytes > 0 && push_data) {
        vkCmdPushConstants(cb, pl, VK_SHADER_STAGE_COMPUTE_BIT, 0, push_bytes, push_data);
    }
    uint32_t groups = (total_threads + 63u) / 64u;
    vkCmdDispatch(cb, groups, 1, 1);
    vkEndCommandBuffer(cb);

    VkSubmitInfo si = { .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 1, .pCommandBuffers = &cb };
    vkQueueSubmit(queue, 1, &si, VK_NULL_HANDLE);
    vkQueueWaitIdle(queue);

    for (uint32_t i = 0; i < num_bufs; i++) {
        if (bufs[i].writeback && bufs[i].ptr && bufs[i].byte_len > 0) {
            void* mapped = NULL;
            if (vkMapMemory(dev, vk_mems[i], 0, (VkDeviceSize)bufs[i].byte_len, 0, &mapped) == VK_SUCCESS && mapped != NULL) {
                memcpy(bufs[i].ptr, mapped, bufs[i].byte_len);
                vkUnmapMemory(dev, vk_mems[i]);
            }
        }
        vkDestroyBuffer(dev, vk_bufs[i], NULL);
        vkFreeMemory(dev, vk_mems[i], NULL);
    }
    free(vk_bufs);
    free(vk_mems);
    free(dbis);

    vkDestroyCommandPool(dev, cmdp, NULL);
    vkDestroyDescriptorPool(dev, dp, NULL);
    vkDestroyPipeline(dev, pipe, NULL);
    vkDestroyPipelineLayout(dev, pl, NULL);
    vkDestroyDescriptorSetLayout(dev, dsl, NULL);
    vkDestroyShaderModule(dev, sm, NULL);
    vkDestroyDevice(dev, NULL);
    vkDestroyInstance(inst, NULL);
    return true;
}
"#
}
