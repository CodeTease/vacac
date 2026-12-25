use crate::collections::{HashMap, HashSet};
use inkwell::module::Module;
use inkwell::values::{CallSiteValue, FunctionValue, InstructionOpcode};
use std::collections::VecDeque;

/// External declarations whose implementations are guaranteed not to allocate
/// from the managed heap, trigger a collection, or call back into generated
/// code. Side effects such as writing heap slots or updating GC bookkeeping
/// are allowed; the property is GC inertness, not functional purity.
///
/// Anything not listed here is conservatively treated as a possible safepoint.
/// The standard C routines may only be classified here when the compiler emits
/// the call itself (their names are reserved from user declarations), and
/// native interposition must preserve their normal non-reentrant behavior.
const GC_INERT_DECLARATIONS: &[&str] = &[
    // Collector control and bookkeeping. Allocation, collection, weak-handle
    // creation, and final shutdown deliberately stay may-collect.
    "vaca_gc_enter",
    "vaca_gc_leave",
    "vaca_gc_mark",
    "vaca_gc_mark_address",
    "vaca_gc_slot_barrier",
    "vaca_gc_owner_slot_barrier",
    "vaca_gc_vec_slot_barrier",
    "vaca_gc_vec_push_commit",
    "vaca_gc_vec_truncate",
    "vaca_gc_push_root",
    "vaca_gc_pop_root",
    "vaca_gc_weak_get",
    "vaca_gc_weak_is_alive",
    // Termination never resumes generated code or scans the abandoned stack.
    "vaca_gc_exit",
    // Leaf C library calls emitted by compiler-generated helpers.
    "strlen",
    "strcmp",
    "memcpy",
];

/// Set of defined functions that may reach a collection safepoint.
#[derive(Default)]
pub(super) struct GcEffects {
    may_collect: HashSet<String>,
}

impl GcEffects {
    pub(super) fn may_collect(&self, function: FunctionValue<'_>) -> bool {
        self.may_collect
            .contains(function.get_name().to_string_lossy().as_ref())
    }

    /// Propagate direct external/indirect safepoints backwards over calls
    /// between functions defined in this module. Any unknown call boundary is
    /// may-collect, including calls through function values and user FFI.
    pub(super) fn analyze(module: &Module<'_>) -> Self {
        let mut defined = HashSet::default();
        for function in module.get_functions() {
            if function.count_basic_blocks() > 0 {
                defined.insert(function.get_name().to_string_lossy().into_owned());
            }
        }

        let mut callers: HashMap<String, Vec<String>> = HashMap::default();
        let mut may_collect = HashSet::default();
        for function in module.get_functions() {
            if function.count_basic_blocks() == 0 {
                continue;
            }
            let caller = function.get_name().to_string_lossy().into_owned();
            for block in function.get_basic_blocks() {
                let mut instruction = block.get_first_instruction();
                while let Some(current) = instruction {
                    instruction = current.get_next_instruction();
                    if !matches!(
                        current.get_opcode(),
                        InstructionOpcode::Call
                            | InstructionOpcode::Invoke
                            | InstructionOpcode::CallBr
                    ) {
                        continue;
                    }
                    let Ok(call) = CallSiteValue::try_from(current) else {
                        // A call-like instruction we cannot inspect is a
                        // potential safepoint.
                        may_collect.insert(caller.clone());
                        continue;
                    };
                    let Some(callee) = call.get_called_fn_value() else {
                        // Indirect calls may enter native code that allocates
                        // or invokes a Vaca callback.
                        may_collect.insert(caller.clone());
                        continue;
                    };
                    let name = callee.get_name().to_string_lossy().into_owned();
                    if defined.contains(&name) {
                        callers.entry(name).or_default().push(caller.clone());
                    } else if !is_gc_inert_declaration(callee) {
                        may_collect.insert(caller.clone());
                    }
                }
            }
        }

        let mut queue: VecDeque<String> = may_collect.iter().cloned().collect();
        while let Some(callee) = queue.pop_front() {
            if let Some(users) = callers.get(&callee) {
                for user in users {
                    if may_collect.insert(user.clone()) {
                        queue.push_back(user.clone());
                    }
                }
            }
        }

        Self { may_collect }
    }
}

fn is_gc_inert_declaration(function: FunctionValue<'_>) -> bool {
    if function.get_intrinsic_id() != 0 {
        return true;
    }
    let name = function.get_name().to_string_lossy();
    GC_INERT_DECLARATIONS.contains(&name.as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use inkwell::context::Context;

    fn no_arg_void(context: &Context) -> inkwell::types::FunctionType<'_> {
        context.void_type().fn_type(&[], false)
    }

    fn declared<'ctx>(
        context: &'ctx Context,
        module: &Module<'ctx>,
        name: &str,
    ) -> FunctionValue<'ctx> {
        module.add_function(name, no_arg_void(context), None)
    }

    fn define<'ctx>(context: &'ctx Context, module: &Module<'ctx>, name: &str, calls: &[&str]) {
        let function = module
            .get_function(name)
            .unwrap_or_else(|| module.add_function(name, no_arg_void(context), None));
        let block = context.append_basic_block(function, "entry");
        let builder = context.create_builder();
        builder.position_at_end(block);
        for callee in calls {
            let callee = module.get_function(callee).expect("callee");
            builder.build_call(callee, &[], "").expect("call");
        }
        builder.build_return(None).expect("return");
    }

    fn may(effects: &GcEffects, module: &Module<'_>, name: &str) -> bool {
        effects.may_collect(module.get_function(name).expect("function"))
    }

    #[test]
    fn inert_and_unknown_declarations_are_classified() {
        let context = Context::create();
        let module = context.create_module("effects");
        declared(&context, &module, "strlen");
        declared(&context, &module, "unknown_callback");
        define(&context, &module, "reads", &["strlen"]);
        define(&context, &module, "calls_c", &["unknown_callback"]);
        let effects = GcEffects::analyze(&module);
        assert!(!may(&effects, &module, "reads"));
        assert!(may(&effects, &module, "calls_c"));
    }

    #[test]
    fn effects_propagate_through_calls_and_recursion() {
        let context = Context::create();
        let module = context.create_module("effects");
        declared(&context, &module, "vaca_gc_alloc");
        declared(&context, &module, "vaca_gc_slot_barrier");
        define(&context, &module, "allocates", &["vaca_gc_alloc"]);
        define(&context, &module, "middle", &["allocates"]);
        define(&context, &module, "entry", &["middle"]);
        declared(&context, &module, "pure_a");
        declared(&context, &module, "pure_b");
        define(
            &context,
            &module,
            "pure_a",
            &["pure_b", "vaca_gc_slot_barrier"],
        );
        define(&context, &module, "pure_b", &["pure_a"]);
        let effects = GcEffects::analyze(&module);
        assert!(may(&effects, &module, "allocates"));
        assert!(may(&effects, &module, "middle"));
        assert!(may(&effects, &module, "entry"));
        assert!(!may(&effects, &module, "pure_a"));
        assert!(!may(&effects, &module, "pure_b"));
    }

    #[test]
    fn indirect_calls_are_safepoints() {
        let context = Context::create();
        let module = context.create_module("effects");
        let callee = module.add_function("callback", no_arg_void(&context), None);
        let function = module.add_function("indirect", no_arg_void(&context), None);
        let block = context.append_basic_block(function, "entry");
        let builder = context.create_builder();
        builder.position_at_end(block);
        builder
            .build_indirect_call(
                no_arg_void(&context),
                callee.as_global_value().as_pointer_value(),
                &[],
                "",
            )
            .expect("indirect call");
        builder.build_return(None).expect("return");
        let effects = GcEffects::analyze(&module);
        assert!(may(&effects, &module, "indirect"));
    }
}
