use crate::metadata::ShaderMetadata;
use crate::types::{AnimationKind, ShaderCategory, ShaderExecutionMode, ShaderMode};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Capabilities statically inferred by walking the validated `naga::Module` AST.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ShaderCapabilities {
    /// Reads continuous time uniforms (`iTime`, `iTimeDelta`, `iFrame`, `iChannelTime`, `iDate`).
    pub uses_continuous_time: bool,
    /// Reads cursor change timestamp (`iTimeCursorChange`) or cursor geometry (`iCurrentCursor`, `iPreviousCursor`).
    pub uses_cursor: bool,
    /// Reads `iTimeCursorChange` specifically (used for event-driven settle animation).
    pub uses_cursor_time: bool,
    /// Reads `iTimeKeyPress` from `BoxxyExt`.
    pub uses_keypress_time: bool,
    /// Reads `iTimeFocus` from `Globals`.
    pub uses_focus_time: bool,
    /// Reads `iCommand` (`OSC 133`) from `BoxxyExt`.
    pub uses_command_state: bool,
    /// Reads `iMouse` coordinates.
    pub uses_mouse: bool,
    /// Reads `iPalette` ANSI colors.
    pub uses_palette: bool,
    /// Reads `BoxxyExt` theme/character colors.
    pub uses_boxxy_theme: bool,
    /// Samples `iChannel0..3`.
    pub samples_channel: [bool; 4],
    /// Samples `iPreviousFrame` (triggers lazy history FBO allocation).
    pub uses_previous_frame: bool,
}

impl ShaderCapabilities {
    /// Infers the effective [`AnimationKind`], honoring explicit metadata overrides first.
    #[must_use]
    pub fn effective_animation(&self, meta: &ShaderMetadata) -> AnimationKind {
        if let Some(explicit) = meta.animation {
            return explicit;
        }
        if self.uses_continuous_time || self.uses_previous_frame {
            // If a cursor shader uses `iTime - iTimeCursorChange` without `/*! boxxy-shader */`
            // metadata (e.g. a drop-in Ghostty `cursor_blaze.glsl`), classify it as `OnEvent`
            // when it reads `iTimeCursorChange` and does not sample `iPreviousFrame`.
            if self.uses_cursor_time
                && !self.uses_previous_frame
                && meta.category == Some(ShaderCategory::Cursor)
            {
                return AnimationKind::OnEvent;
            }
            return AnimationKind::Continuous;
        }
        if self.uses_cursor_time || self.uses_keypress_time || self.uses_focus_time {
            return AnimationKind::OnEvent;
        }
        AnimationKind::Static
    }

    /// Resolves whether this shader runs as Stage 1 (`Background`) or Stage 2 (`FullContent`).
    #[must_use]
    pub const fn effective_mode(
        &self,
        meta: &ShaderMetadata,
        override_mode: ShaderExecutionMode,
        has_custom_channel0: bool,
    ) -> ShaderMode {
        match override_mode {
            ShaderExecutionMode::BackgroundOnly => ShaderMode::Background,
            ShaderExecutionMode::FullContent => ShaderMode::FullContent,
            ShaderExecutionMode::Auto => {
                if let Some(mode) = meta.mode {
                    return mode;
                }
                // Drop-in Ghostty shaders without metadata sample `iChannel0` expecting the
                // rendered terminal canvas, unless `channel0` is bound to a noise/image asset.
                if self.samples_channel[0] && !has_custom_channel0 {
                    ShaderMode::FullContent
                } else {
                    ShaderMode::Background
                }
            }
        }
    }
}

/// Walks the `naga::Module` IR starting from the fragment entry point (`main`) to determine
/// exact uniform and texture dependencies.
#[must_use]
pub fn inspect_module(module: &naga::Module) -> ShaderCapabilities {
    let mut caps = ShaderCapabilities::default();

    let Some(ep) = module
        .entry_points
        .iter()
        .find(|ep| ep.stage == naga::ShaderStage::Fragment)
    else {
        return caps;
    };

    // Map global handles to their semantic roles.
    let mut globals_gv: Option<(naga::Handle<naga::GlobalVariable>, naga::Handle<naga::Type>)> =
        None;
    let mut boxxy_gv: Option<(naga::Handle<naga::GlobalVariable>, naga::Handle<naga::Type>)> = None;

    for (gv_handle, gv) in module.global_variables.iter() {
        if let naga::TypeInner::Struct { .. } = module.types[gv.ty].inner {
            match module.types[gv.ty].name.as_deref() {
                Some("Globals") => globals_gv = Some((gv_handle, gv.ty)),
                Some("BoxxyExt") => boxxy_gv = Some((gv_handle, gv.ty)),
                _ => {}
            }
        }
    }

    // Collect all functions transitively reachable from `ep.function`.
    let mut reachable_funcs: Vec<naga::Handle<naga::Function>> = Vec::new();
    let mut visited: HashSet<naga::Handle<naga::Function>> = HashSet::new();
    let mut worklist: Vec<naga::Handle<naga::Function>> = Vec::new();
    collect_called_functions(&ep.function, &mut visited, &mut worklist);
    while let Some(fh) = worklist.pop() {
        reachable_funcs.push(fh);
        collect_called_functions(&module.functions[fh], &mut visited, &mut worklist);
    }

    inspect_function(&ep.function, module, globals_gv, boxxy_gv, &mut caps);
    for func_handle in reachable_funcs {
        inspect_function(
            &module.functions[func_handle],
            module,
            globals_gv,
            boxxy_gv,
            &mut caps,
        );
    }

    caps
}

fn collect_called_functions(
    func: &naga::Function,
    visited: &mut HashSet<naga::Handle<naga::Function>>,
    out: &mut Vec<naga::Handle<naga::Function>>,
) {
    for (_, expr) in func.expressions.iter() {
        if let naga::Expression::CallResult(callee) = *expr
            && visited.insert(callee)
        {
            out.push(callee);
        }
    }
    collect_calls_in_block(&func.body, visited, out);
}

fn collect_calls_in_block(
    block: &naga::Block,
    visited: &mut HashSet<naga::Handle<naga::Function>>,
    out: &mut Vec<naga::Handle<naga::Function>>,
) {
    for stmt in block {
        match stmt {
            naga::Statement::Call { function, .. } => {
                if visited.insert(*function) {
                    out.push(*function);
                }
            }
            naga::Statement::Block(inner) => collect_calls_in_block(inner, visited, out),
            naga::Statement::If { accept, reject, .. } => {
                collect_calls_in_block(accept, visited, out);
                collect_calls_in_block(reject, visited, out);
            }
            naga::Statement::Switch { cases, .. } => {
                for case in cases {
                    collect_calls_in_block(&case.body, visited, out);
                }
            }
            naga::Statement::Loop {
                body, continuing, ..
            } => {
                collect_calls_in_block(body, visited, out);
                collect_calls_in_block(continuing, visited, out);
            }
            _ => {}
        }
    }
}

fn inspect_function(
    func: &naga::Function,
    module: &naga::Module,
    globals_gv: Option<(naga::Handle<naga::GlobalVariable>, naga::Handle<naga::Type>)>,
    boxxy_gv: Option<(naga::Handle<naga::GlobalVariable>, naga::Handle<naga::Type>)>,
    caps: &mut ShaderCapabilities,
) {
    // `naga::front::glsl` creates unused `AccessIndex` pointer expressions for all uniform
    // block members in scope. A uniform member is genuinely read if and only if an
    // `Expression::Load` dereferences a pointer rooted at that member, and a texture is
    // genuinely sampled if and only if `ImageSample`/`ImageLoad`/`ImageQuery` references it.
    let mut live = HashSet::new();
    for (_, local) in func.local_variables.iter() {
        if let Some(init) = local.init {
            mark_expr_tree(init, &func.expressions, &mut live);
        }
    }
    collect_live_exprs_in_block(&func.body, &func.expressions, &mut live);

    for expr_handle in live {
        match func.expressions[expr_handle] {
            naga::Expression::ImageSample { image, .. }
            | naga::Expression::ImageLoad { image, .. }
            | naga::Expression::ImageQuery { image, .. } => {
                if let naga::Expression::GlobalVariable(gv_handle) = func.expressions[image]
                    && let Some(name) = module.global_variables[gv_handle].name.as_deref()
                {
                    match name {
                        "iChannel0" | "_boxxy_tex_iChannel0" => caps.samples_channel[0] = true,
                        "iChannel1" | "_boxxy_tex_iChannel1" => caps.samples_channel[1] = true,
                        "iChannel2" | "_boxxy_tex_iChannel2" => caps.samples_channel[2] = true,
                        "iChannel3" | "_boxxy_tex_iChannel3" => caps.samples_channel[3] = true,
                        "iPreviousFrame" | "_boxxy_tex_iPreviousFrame" => {
                            caps.uses_previous_frame = true;
                        }
                        _ => {}
                    }
                }
            }
            naga::Expression::Load { mut pointer } => {
                // Peel array indexing / vector component pointer projections (`iPalette[i].rgb`)
                // back to the top-level struct member `AccessIndex { base: GlobalVariable, index }`.
                loop {
                    match func.expressions[pointer] {
                        naga::Expression::AccessIndex { base, index } => {
                            if let naga::Expression::GlobalVariable(gv_handle) =
                                func.expressions[base]
                            {
                                if let Some((g_handle, g_ty)) = globals_gv
                                    && gv_handle == g_handle
                                    && let Some(member_name) =
                                        struct_member_name(module, g_ty, index)
                                {
                                    record_globals_member(member_name, caps);
                                } else if let Some((b_handle, b_ty)) = boxxy_gv
                                    && gv_handle == b_handle
                                    && let Some(member_name) =
                                        struct_member_name(module, b_ty, index)
                                {
                                    record_boxxy_member(member_name, caps);
                                }
                                break;
                            }
                            pointer = base;
                        }
                        naga::Expression::Access { base, .. } => {
                            pointer = base;
                        }
                        _ => break,
                    }
                }
            }
            _ => {}
        }
    }
}

fn collect_live_exprs_in_block(
    block: &naga::Block,
    arena: &naga::Arena<naga::Expression>,
    live: &mut HashSet<naga::Handle<naga::Expression>>,
) {
    for stmt in block {
        match stmt {
            naga::Statement::Emit(range) => {
                for h in range.clone() {
                    mark_expr_tree(h, arena, live);
                }
            }
            naga::Statement::Block(inner) => collect_live_exprs_in_block(inner, arena, live),
            naga::Statement::If {
                condition,
                accept,
                reject,
            } => {
                mark_expr_tree(*condition, arena, live);
                collect_live_exprs_in_block(accept, arena, live);
                collect_live_exprs_in_block(reject, arena, live);
            }
            naga::Statement::Switch { selector, cases } => {
                mark_expr_tree(*selector, arena, live);
                for case in cases {
                    collect_live_exprs_in_block(&case.body, arena, live);
                }
            }
            naga::Statement::Loop {
                body,
                continuing,
                break_if,
            } => {
                collect_live_exprs_in_block(body, arena, live);
                collect_live_exprs_in_block(continuing, arena, live);
                if let Some(cond) = break_if {
                    mark_expr_tree(*cond, arena, live);
                }
            }
            naga::Statement::Return { value: Some(v) } => {
                mark_expr_tree(*v, arena, live);
            }
            naga::Statement::Store { pointer, value } => {
                mark_expr_tree(*pointer, arena, live);
                mark_expr_tree(*value, arena, live);
            }
            naga::Statement::ImageStore {
                image,
                coordinate,
                array_index,
                value,
            } => {
                mark_expr_tree(*image, arena, live);
                mark_expr_tree(*coordinate, arena, live);
                if let Some(ai) = array_index {
                    mark_expr_tree(*ai, arena, live);
                }
                mark_expr_tree(*value, arena, live);
            }
            naga::Statement::Call { arguments, .. }
            | naga::Statement::DebugPrintf { arguments, .. } => {
                for arg in arguments {
                    mark_expr_tree(*arg, arena, live);
                }
            }
            naga::Statement::Atomic {
                pointer,
                fun,
                value,
                ..
            } => {
                mark_expr_tree(*pointer, arena, live);
                mark_expr_tree(*value, arena, live);
                if let naga::AtomicFunction::Exchange { compare: Some(cmp) } = *fun {
                    mark_expr_tree(cmp, arena, live);
                }
            }
            naga::Statement::SubgroupBallot {
                predicate: Some(pred),
                ..
            } => {
                mark_expr_tree(*pred, arena, live);
            }
            naga::Statement::SubgroupCollectiveOperation { argument, .. }
            | naga::Statement::SubgroupBallotFindBit { argument, .. } => {
                mark_expr_tree(*argument, arena, live);
            }
            _ => {}
        }
    }
}

#[allow(clippy::too_many_lines)]
fn mark_expr_tree(
    handle: naga::Handle<naga::Expression>,
    arena: &naga::Arena<naga::Expression>,
    live: &mut HashSet<naga::Handle<naga::Expression>>,
) {
    use naga::Expression as E;
    if !live.insert(handle) {
        return;
    }
    match arena[handle] {
        E::Compose { ref components, .. } => {
            for &c in components {
                mark_expr_tree(c, arena, live);
            }
        }
        E::Access { base, index } => {
            mark_expr_tree(base, arena, live);
            mark_expr_tree(index, arena, live);
        }
        E::AccessIndex { base, .. }
        | E::Splat { value: base, .. }
        | E::Swizzle { vector: base, .. }
        | E::Load { pointer: base }
        | E::Unary { expr: base, .. }
        | E::As { expr: base, .. }
        | E::Bitcast { expr: base, .. }
        | E::HitObjectQuery {
            hit_object: base, ..
        }
        | E::Derivative { expr: base, .. }
        | E::Relational { argument: base, .. }
        | E::ArrayLength(base) => {
            mark_expr_tree(base, arena, live);
        }
        E::Binary { left, right, .. } => {
            mark_expr_tree(left, arena, live);
            mark_expr_tree(right, arena, live);
        }
        E::Select {
            condition,
            accept,
            reject,
        } => {
            mark_expr_tree(condition, arena, live);
            mark_expr_tree(accept, arena, live);
            mark_expr_tree(reject, arena, live);
        }
        E::Math {
            arg,
            arg1,
            arg2,
            arg3,
            ..
        } => {
            mark_expr_tree(arg, arena, live);
            if let Some(a) = arg1 {
                mark_expr_tree(a, arena, live);
            }
            if let Some(a) = arg2 {
                mark_expr_tree(a, arena, live);
            }
            if let Some(a) = arg3 {
                mark_expr_tree(a, arena, live);
            }
        }
        E::ImageSample {
            image,
            sampler,
            coordinate,
            array_index,
            offset,
            level,
            depth_ref,
            ..
        } => {
            mark_expr_tree(image, arena, live);
            mark_expr_tree(sampler, arena, live);
            mark_expr_tree(coordinate, arena, live);
            if let Some(a) = array_index {
                mark_expr_tree(a, arena, live);
            }
            if let Some(o) = offset {
                mark_expr_tree(o, arena, live);
            }
            match level {
                naga::SampleLevel::Exact(e) | naga::SampleLevel::Bias(e) => {
                    mark_expr_tree(e, arena, live);
                }
                naga::SampleLevel::Gradient { x, y } => {
                    mark_expr_tree(x, arena, live);
                    mark_expr_tree(y, arena, live);
                }
                _ => {}
            }
            if let Some(d) = depth_ref {
                mark_expr_tree(d, arena, live);
            }
        }
        E::ImageLoad {
            image,
            coordinate,
            array_index,
            sample,
            level,
        } => {
            mark_expr_tree(image, arena, live);
            mark_expr_tree(coordinate, arena, live);
            if let Some(a) = array_index {
                mark_expr_tree(a, arena, live);
            }
            if let Some(s) = sample {
                mark_expr_tree(s, arena, live);
            }
            if let Some(l) = level {
                mark_expr_tree(l, arena, live);
            }
        }
        E::ImageQuery { image, query } => {
            mark_expr_tree(image, arena, live);
            if let naga::ImageQuery::Size { level: Some(l) } = query {
                mark_expr_tree(l, arena, live);
            }
        }
        _ => {}
    }
}

fn struct_member_name(
    module: &naga::Module,
    ty_handle: naga::Handle<naga::Type>,
    index: u32,
) -> Option<&str> {
    if let naga::TypeInner::Struct { ref members, .. } = module.types[ty_handle].inner {
        members.get(index as usize)?.name.as_deref()
    } else {
        None
    }
}

fn record_globals_member(name: &str, caps: &mut ShaderCapabilities) {
    match name {
        "iTime" | "iTimeDelta" | "iFrame" | "iChannelTime" | "iDate" => {
            caps.uses_continuous_time = true;
        }
        "iCurrentCursor"
        | "iPreviousCursor"
        | "iCurrentCursorColor"
        | "iPreviousCursorColor"
        | "iCurrentCursorStyle"
        | "iPreviousCursorStyle"
        | "iCursorVisible" => {
            caps.uses_cursor = true;
        }
        "iTimeCursorChange" => {
            caps.uses_cursor = true;
            caps.uses_cursor_time = true;
        }
        "iTimeFocus" => {
            caps.uses_focus_time = true;
        }
        "iMouse" => {
            caps.uses_mouse = true;
        }
        "iPalette" => {
            caps.uses_palette = true;
        }
        _ => {}
    }
}

fn record_boxxy_member(name: &str, caps: &mut ShaderCapabilities) {
    match name {
        "iTimeKeyPress" => {
            caps.uses_keypress_time = true;
        }
        "iCommand" => {
            caps.uses_command_state = true;
        }
        "iBoxxyAccentColor"
        | "iBoxxySecondaryColor"
        | "iBoxxyHighlightColor"
        | "iBoxxyCharacterColor"
        | "iBoxxyClawState" => {
            caps.uses_boxxy_theme = true;
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use crate::compiler::compile_shader_source;

    #[test]
    fn bitcast_intrinsics_preserve_live_uniform_tracking() {
        let src = r"
void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    uint bits = floatBitsToUint(iTime);
    float restored = uintBitsToFloat(bits ^ 0x55aa55aau);
    fragColor = vec4(vec3(fract(restored)), 1.0);
}
";
        let compiled =
            compile_shader_source("test_bitcast", src, false).expect("shader compiles via naga 31");
        assert!(!compiled.fragment_wgsl.is_empty());
        assert!(
            compiled.capabilities.uses_continuous_time,
            "Expression::Bitcast must keep operand uniform loads live"
        );
    }
}
