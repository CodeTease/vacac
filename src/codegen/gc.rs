use super::*;
use inkwell::values::InstructionOpcode;

type RootSlot<'ctx> = (PointerValue<'ctx>, BasicTypeEnum<'ctx>, FunctionValue<'ctx>);

#[derive(Clone, Copy)]
pub(super) struct RootDepth {
    locals: usize,
    temps: usize,
}

pub(super) struct PendingGcFrame<'ctx> {
    function: FunctionValue<'ctx>,
    slots: Vec<RootSlot<'ctx>>,
}

#[derive(Default)]
pub(super) struct GcFrame<'ctx> {
    slots: Vec<RootSlot<'ctx>>,
    locals: Vec<RootSlot<'ctx>>,
    temps: Vec<RootSlot<'ctx>>,
    /// Temporary slots released by a completed statement. `end_temporaries`
    /// clears them when the insertion block is still open; a slot reused from
    /// this pool is overwritten before any later operation can allocate.
    spare_temps: Vec<RootSlot<'ctx>>,
}

impl<'ctx> Codegen<'ctx> {
    pub(super) fn declare_gc_runtime(&self) {
        let ptr = self.context.ptr_type(AddressSpace::default());
        let int = self.i64_type();
        let c_int = self.context.i32_type();
        let void = self.context.void_type();
        for (name, signature) in [
            (
                "vaca_gc_alloc",
                ptr.fn_type(&[int.into(), ptr.into()], false),
            ),
            (
                "vaca_gc_bytes",
                ptr.fn_type(&[ptr.into(), int.into()], false),
            ),
            (
                "vaca_gc_vec_new",
                ptr.fn_type(&[ptr.into(), int.into()], false),
            ),
            (
                "vaca_gc_vec_push",
                void.fn_type(&[ptr.into(), ptr.into(), int.into(), int.into()], false),
            ),
            (
                "vaca_gc_vec_reserve",
                void.fn_type(&[ptr.into(), int.into()], false),
            ),
            (
                "vaca_gc_vec_push_commit",
                void.fn_type(&[ptr.into(), ptr.into(), ptr.into(), int.into()], false),
            ),
            (
                "vaca_gc_vec_truncate",
                void.fn_type(&[ptr.into(), int.into()], false),
            ),
            (
                "vaca_gc_enter",
                void.fn_type(&[ptr.into(), ptr.into(), int.into()], false),
            ),
            ("vaca_gc_leave", void.fn_type(&[ptr.into()], false)),
            (
                "vaca_gc_init",
                void.fn_type(&[ptr.into(), c_int.into()], false),
            ),
            ("vaca_gc_finish", void.fn_type(&[], false)),
            ("vaca_gc_collect", void.fn_type(&[], false)),
            ("vaca_gc_safepoint", void.fn_type(&[], false)),
            ("vaca_gc_mutator_attach", void.fn_type(&[], false)),
            ("vaca_gc_mutator_detach", void.fn_type(&[], false)),
            ("vaca_gc_blocked_enter", void.fn_type(&[], false)),
            ("vaca_gc_blocked_exit", void.fn_type(&[], false)),
            ("vaca_gc_stat", int.fn_type(&[int.into()], false)),
            ("vaca_gc_mark", void.fn_type(&[ptr.into()], false)),
            ("vaca_gc_mark_address", void.fn_type(&[ptr.into()], false)),
            (
                "vaca_gc_set_finalizer",
                void.fn_type(&[ptr.into(), ptr.into()], false),
            ),
            ("vaca_gc_weak_new", ptr.fn_type(&[ptr.into()], false)),
            (
                "vaca_gc_weak_get",
                ptr.fn_type(&[ptr.into(), ptr.into()], false),
            ),
            ("vaca_gc_weak_is_alive", int.fn_type(&[ptr.into()], false)),
            (
                "vaca_gc_slot_barrier",
                void.fn_type(&[ptr.into(), ptr.into()], false),
            ),
            (
                "vaca_gc_owner_slot_barrier",
                void.fn_type(&[ptr.into(), ptr.into(), ptr.into()], false),
            ),
            (
                "vaca_gc_vec_slot_barrier",
                void.fn_type(&[ptr.into(), ptr.into(), ptr.into()], false),
            ),
            ("vaca_gc_push_root", void.fn_type(&[ptr.into()], false)),
            ("vaca_gc_pop_root", void.fn_type(&[], false)),
        ] {
            self.module.add_function(name, signature, None);
        }
    }

    pub(super) fn gc_runtime(&self, name: &str) -> FunctionValue<'ctx> {
        self.module
            .get_function(name)
            .expect("missing GC runtime declaration")
    }

    /// Cooperative stop-the-world poll used only where multiple mutators are
    /// possible. Single-thread programs retain their existing frame shapes.
    pub(super) fn emit_gc_safepoint(&mut self) -> Result<(), Diagnostic> {
        if self.precise_gc && self.threads_enabled {
            self.builder
                .build_call(self.gc_runtime("vaca_gc_safepoint"), &[], "")
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub(super) fn gc_scanner_pointer(
        &self,
        scanner: Option<FunctionValue<'ctx>>,
    ) -> PointerValue<'ctx> {
        scanner.map_or_else(
            || self.context.ptr_type(AddressSpace::default()).const_null(),
            |scan| scan.as_global_value().as_pointer_value(),
        )
    }

    /// Record a managed store destination for the generational write barrier.
    /// Stack locals and globals are rescanned as roots and need no barrier.
    pub(super) fn emit_gc_slot_barrier(
        &mut self,
        slot: PointerValue<'ctx>,
        ty: ValueType,
    ) -> Result<(), Diagnostic> {
        if !self.precise_gc {
            return Ok(());
        }
        let Some(scanner) = self.gc_scanner(ty)? else {
            return Ok(());
        };
        self.builder
            .build_call(
                self.gc_runtime("vaca_gc_slot_barrier"),
                &[
                    slot.into(),
                    scanner.as_global_value().as_pointer_value().into(),
                ],
                "",
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Barrier for a store into a known closure or aggregate allocation.
    pub(super) fn emit_gc_owner_slot_barrier(
        &mut self,
        owner: PointerValue<'ctx>,
        slot: PointerValue<'ctx>,
        ty: ValueType,
    ) -> Result<(), Diagnostic> {
        if !self.precise_gc {
            return Ok(());
        }
        let Some(scanner) = self.gc_scanner(ty)? else {
            return Ok(());
        };
        self.builder
            .build_call(
                self.gc_runtime("vaca_gc_owner_slot_barrier"),
                &[
                    owner.into(),
                    slot.into(),
                    scanner.as_global_value().as_pointer_value().into(),
                ],
                "",
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Barrier for a store into a vector element buffer. The handle is stable
    /// across buffer growth, so the runtime can recover the current buffer.
    pub(super) fn emit_gc_vec_slot_barrier(
        &mut self,
        vector: PointerValue<'ctx>,
        slot: PointerValue<'ctx>,
        ty: ValueType,
    ) -> Result<(), Diagnostic> {
        if !self.precise_gc {
            return Ok(());
        }
        let Some(scanner) = self.gc_scanner(ty)? else {
            return Ok(());
        };
        self.builder
            .build_call(
                self.gc_runtime("vaca_gc_vec_slot_barrier"),
                &[
                    vector.into(),
                    slot.into(),
                    scanner.as_global_value().as_pointer_value().into(),
                ],
                "",
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub(super) fn root_depth(&self) -> RootDepth {
        RootDepth {
            locals: self.gc_frame.locals.len(),
            temps: self.gc_frame.temps.len(),
        }
    }

    pub(super) fn clear_roots(&self, depth: RootDepth) -> Result<(), Diagnostic> {
        for &(slot, ty, _) in self.gc_frame.locals[depth.locals..]
            .iter()
            .chain(&self.gc_frame.temps[depth.temps..])
        {
            self.builder
                .build_store(slot, ty.const_zero())
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub(super) fn end_root_scope(&mut self, depth: RootDepth) -> Result<(), Diagnostic> {
        if self
            .builder
            .get_insert_block()
            .is_some_and(|bb| bb.get_terminator().is_none())
        {
            for &(slot, ty, _) in &self.gc_frame.locals[depth.locals..] {
                self.builder
                    .build_store(slot, ty.const_zero())
                    .map_err(|e| e.to_string())?;
            }
        }
        // Temporaries are deliberately not released here. A block's tail value
        // may still be in a temporary root slot until the enclosing expression
        // re-roots it; clearing at block exit would leave a window where a
        // managed value is only in an SSA register. Statement boundaries clear
        // temporaries explicitly, and loops clear at their back-edge.
        self.gc_frame.locals.truncate(depth.locals);
        Ok(())
    }

    pub(super) fn end_temporaries(&mut self, depth: RootDepth) -> Result<(), Diagnostic> {
        let released = self.gc_frame.temps.split_off(depth.temps);
        if self
            .builder
            .get_insert_block()
            .is_some_and(|bb| bb.get_terminator().is_none())
        {
            for &(slot, ty, _) in &released {
                self.builder
                    .build_store(slot, ty.const_zero())
                    .map_err(|e| e.to_string())?;
            }
        }
        self.gc_frame.spare_temps.extend(released);
        Ok(())
    }

    pub(super) fn root_slot(
        &mut self,
        slot: PointerValue<'ctx>,
        ty: ValueType,
        local: bool,
    ) -> Result<(), Diagnostic> {
        if self.precise_gc
            && let Some(scanner) = self.gc_scanner(ty)?
        {
            let root = (slot, self.llvm_type(ty).unwrap(), scanner);
            self.gc_frame.slots.push(root);
            if local {
                self.gc_frame.locals.push(root);
            } else {
                self.gc_frame.temps.push(root);
            }
        }
        Ok(())
    }

    /// Root a managed base pointer held only in an SSA value. Lambda calls pass
    /// their environment as a parameter; the callee's capture slots point into
    /// that allocation, so the environment must stay reachable independently
    /// of the caller's temporary roots.
    pub(super) fn root_managed_pointer(
        &mut self,
        pointer: PointerValue<'ctx>,
        local: bool,
    ) -> Result<(), Diagnostic> {
        if !self.precise_gc {
            return Ok(());
        }
        let ptr_type = self.context.ptr_type(AddressSpace::default());
        let slot = self.create_entry_alloca_of_type(ptr_type.into(), "gc.pointer.root")?;
        self.builder
            .build_store(slot, pointer)
            .map_err(|e| e.to_string())?;
        let root = (slot, ptr_type.into(), self.gc_pointer_scanner()?);
        self.gc_frame.slots.push(root);
        if local {
            self.gc_frame.locals.push(root);
        } else {
            self.gc_frame.temps.push(root);
        }
        Ok(())
    }

    fn gc_pointer_scanner(&mut self) -> Result<FunctionValue<'ctx>, Diagnostic> {
        if let Some(scanner) = self.gc_pointer_scanner {
            return Ok(scanner);
        }
        let scanner = self.new_scanner("scan.pointer");
        let builder = self.context.create_builder();
        builder.position_at_end(self.context.append_basic_block(scanner, "entry"));
        let pointer_type = self.context.ptr_type(AddressSpace::default());
        let pointer = builder
            .build_load(
                pointer_type,
                scanner.get_nth_param(0).unwrap().into_pointer_value(),
                "gc.pointer",
            )
            .map_err(|e| e.to_string())?;
        builder
            .build_call(self.gc_runtime("vaca_gc_mark"), &[pointer.into()], "")
            .map_err(|e| e.to_string())?;
        builder.build_return(None).map_err(|e| e.to_string())?;
        self.gc_pointer_scanner = Some(scanner);
        Ok(scanner)
    }

    pub(super) fn root_value(&mut self, value: &TypedValue<'ctx>) -> Result<(), Diagnostic> {
        if !self.precise_gc {
            return Ok(());
        }
        let Some(data) = value.value else {
            return Ok(());
        };
        let Some(ty) = self.llvm_type(value.ty) else {
            return Ok(());
        };
        let Some(scanner) = self.gc_scanner(value.ty)? else {
            return Ok(());
        };
        // Reuse a slot released by an earlier statement when its layout and
        // scanner match. `end_temporaries` zeroed the released contents, and
        // the store below overwrites the slot before any later operation can
        // allocate and collect.
        let spare = self
            .gc_frame
            .spare_temps
            .iter()
            .position(|&(_, spare_ty, spare_scanner)| spare_ty == ty && spare_scanner == scanner);
        let root = if let Some(index) = spare {
            self.gc_frame.spare_temps.remove(index)
        } else {
            let slot = self.create_entry_alloca_of_type(ty, "gc.temporary")?;
            let root = (slot, ty, scanner);
            self.gc_frame.slots.push(root);
            root
        };
        self.gc_frame.temps.push(root);
        self.builder
            .build_store(root.0, data)
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    // Collect the frame after lowering, so every slot can be initialized before
    // publishing the frame. Handle explicit, implicit and `?` returns alike.
    // Materialization is deferred until all generated bodies are known.
    pub(super) fn finish_gc_frame(
        &mut self,
        function: FunctionValue<'ctx>,
    ) -> Result<(), Diagnostic> {
        let slots = std::mem::take(&mut self.gc_frame).slots;
        if !slots.is_empty() {
            self.pending_gc_frames
                .push(PendingGcFrame { function, slots });
        }
        Ok(())
    }

    /// Publish roots only for functions that can reach a collection. An inert
    /// function never observes a safepoint, so its slots need not escape into
    /// a frame that would inhibit promotion of its locals.
    pub(super) fn emit_pending_gc_frames(&mut self) -> Result<(), Diagnostic> {
        if !self.precise_gc || self.pending_gc_frames.is_empty() {
            return Ok(());
        }
        let effects = super::gc_effect::GcEffects::analyze(&self.module);
        let pending = std::mem::take(&mut self.pending_gc_frames);
        for frame in pending {
            if effects.may_collect(frame.function) {
                self.emit_gc_frame(frame)?;
            }
        }
        Ok(())
    }

    fn emit_gc_frame(&mut self, frame: PendingGcFrame<'ctx>) -> Result<(), Diagnostic> {
        let PendingGcFrame { function, slots } = frame;
        let ptr = self.context.ptr_type(AddressSpace::default());
        let int = self.i64_type();
        let root = self.context.struct_type(&[ptr.into(), ptr.into()], false);
        let frame_type = self
            .context
            .struct_type(&[ptr.into(), ptr.into(), int.into()], false);
        let roots_type = root.array_type(slots.len() as u32);
        let builder = self.context.create_builder();
        let mut instruction = function
            .get_first_basic_block()
            .and_then(|bb| bb.get_first_instruction());
        while let Some(current) = instruction {
            if current.get_opcode() != InstructionOpcode::Alloca {
                break;
            }
            instruction = current.get_next_instruction();
        }
        builder.position_before(&instruction.ok_or("missing GC entry body")?);
        let frame = builder
            .build_alloca(frame_type, "gc.frame")
            .map_err(|e| e.to_string())?;
        let roots = builder
            .build_alloca(roots_type, "gc.roots")
            .map_err(|e| e.to_string())?;
        for (index, (slot, ty, scan)) in slots.iter().copied().enumerate() {
            builder
                .build_store(slot, ty.const_zero())
                .map_err(|e| e.to_string())?;
            // SAFETY: the index is within the frame's fixed-size descriptor array.
            let entry = unsafe {
                builder.build_gep(
                    roots_type,
                    roots,
                    &[int.const_zero(), int.const_int(index as u64, false)],
                    "gc.root",
                )
            }
            .map_err(|e| e.to_string())?;
            let address = builder
                .build_struct_gep(root, entry, 0, "gc.address")
                .map_err(|e| e.to_string())?;
            let scanner = builder
                .build_struct_gep(root, entry, 1, "gc.scanner")
                .map_err(|e| e.to_string())?;
            builder
                .build_store(address, slot)
                .map_err(|e| e.to_string())?;
            builder
                .build_store(scanner, scan.as_global_value().as_pointer_value())
                .map_err(|e| e.to_string())?;
        }
        builder
            .build_call(
                self.gc_runtime("vaca_gc_enter"),
                &[
                    frame.into(),
                    roots.into(),
                    int.const_int(slots.len() as u64, false).into(),
                ],
                "",
            )
            .map_err(|e| e.to_string())?;
        for block in function.get_basic_blocks() {
            if let Some(exit) = block.get_terminator()
                && exit.get_opcode() == InstructionOpcode::Return
            {
                builder.position_before(&exit);
                builder
                    .build_call(self.gc_runtime("vaca_gc_leave"), &[frame.into()], "")
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    /// Close a native root scope on every return path of a generated helper.
    pub(super) fn finish_gc_root_scope(
        &self,
        function: FunctionValue<'ctx>,
    ) -> Result<(), Diagnostic> {
        if !self.precise_gc {
            return Ok(());
        }
        let builder = self.context.create_builder();
        for block in function.get_basic_blocks() {
            if let Some(exit) = block.get_terminator()
                && exit.get_opcode() == InstructionOpcode::Return
            {
                builder.position_before(&exit);
                builder
                    .build_call(self.gc_runtime("vaca_gc_pop_root"), &[], "")
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    pub(super) fn new_scanner(&mut self, kind: &str) -> FunctionValue<'ctx> {
        let label = format!("vaca.gc.{kind}.{}", self.next_gc_scanner_id);
        self.next_gc_scanner_id += 1;
        let ptr = self.context.ptr_type(AddressSpace::default());
        self.module.add_function(
            &label,
            self.context.void_type().fn_type(&[ptr.into()], false),
            Some(Linkage::Internal),
        )
    }

    fn field_scanners(
        &mut self,
        fields: impl IntoIterator<Item = ValueType>,
    ) -> Result<Vec<(u32, FunctionValue<'ctx>)>, Diagnostic> {
        let mut scanners = Vec::new();
        for (index, ty) in fields.into_iter().enumerate() {
            if let Some(scan) = self.gc_scanner(ty)? {
                scanners.push((index as u32, scan));
            }
        }
        Ok(scanners)
    }

    fn scan_fields(
        builder: &Builder<'ctx>,
        slot: PointerValue<'ctx>,
        layout: StructType<'ctx>,
        fields: &[(u32, FunctionValue<'ctx>)],
    ) -> Result<(), Diagnostic> {
        for &(index, scan) in fields {
            let address = builder
                .build_struct_gep(layout, slot, index, "gc.field")
                .map_err(|e| e.to_string())?;
            builder
                .build_call(scan, &[address.into()], "")
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub(super) fn gc_scanner(
        &mut self,
        ty: ValueType,
    ) -> Result<Option<FunctionValue<'ctx>>, Diagnostic> {
        if let Some(scanner) = self.gc_scanners.get(&ty) {
            return Ok(*scanner);
        }
        let scanner = self.build_scanner(ty)?;
        self.gc_scanners.insert(ty, scanner);
        Ok(scanner)
    }

    fn build_scanner(&mut self, ty: ValueType) -> Result<Option<FunctionValue<'ctx>>, Diagnostic> {
        let ptr = self.context.ptr_type(AddressSpace::default());
        let builder = self.context.create_builder();
        let scan = match ty {
            ValueType::Vector(_)
            | ValueType::Str
            | ValueType::RawPointer(_)
            | ValueType::Reference(_)
            | ValueType::MutableReference(_)
            | ValueType::Weak(_)
            | ValueType::Future(_)
            | ValueType::NativeTask(_)
            | ValueType::Function(_) => {
                let scan = self.new_scanner("scan");
                builder.position_at_end(self.context.append_basic_block(scan, "entry"));
                let mut slot = scan.get_nth_param(0).unwrap().into_pointer_value();
                if matches!(ty, ValueType::Function(_)) {
                    slot = builder
                        .build_struct_gep(
                            self.llvm_type(ty).unwrap().into_struct_type(),
                            slot,
                            1,
                            "gc.environment",
                        )
                        .map_err(|e| e.to_string())?;
                }
                let data = builder
                    .build_load(ptr, slot, "gc.pointer")
                    .map_err(|e| e.to_string())?;
                let mark = if matches!(
                    ty,
                    ValueType::Str
                        | ValueType::RawPointer(_)
                        | ValueType::Reference(_)
                        | ValueType::MutableReference(_)
                ) {
                    "vaca_gc_mark_address"
                } else {
                    "vaca_gc_mark"
                };
                builder
                    .build_call(self.gc_runtime(mark), &[data.into()], "")
                    .map_err(|e| e.to_string())?;
                scan
            }
            ValueType::Struct(_) | ValueType::Tuple(_) => {
                let fields = match ty {
                    ValueType::Struct(id) => self.structs[id]
                        .fields
                        .clone()
                        .iter()
                        .map(|field| self.resolve_type(&field.ty, field.span))
                        .collect::<Result<Vec<_>, _>>()?,
                    ValueType::Tuple(id) => self.tuple_shapes[id].clone(),
                    _ => unreachable!(),
                };
                let fields = self.field_scanners(fields)?;
                if fields.is_empty() {
                    return Ok(None);
                }
                let scan = self.new_scanner("scan");
                builder.position_at_end(self.context.append_basic_block(scan, "entry"));
                Self::scan_fields(
                    &builder,
                    scan.get_nth_param(0).unwrap().into_pointer_value(),
                    self.llvm_type(ty).unwrap().into_struct_type(),
                    &fields,
                )?;
                scan
            }
            ValueType::Array(id) => {
                let shape = self.array_shapes[id];
                if shape.length == 0 {
                    return Ok(None);
                }
                let Some(element) = self.gc_scanner(shape.element.into())? else {
                    return Ok(None);
                };
                let scan = self.new_scanner("scan");
                let entry = self.context.append_basic_block(scan, "entry");
                let body = self.context.append_basic_block(scan, "element");
                let end = self.context.append_basic_block(scan, "end");
                builder.position_at_end(entry);
                builder
                    .build_unconditional_branch(body)
                    .map_err(|e| e.to_string())?;
                builder.position_at_end(body);
                let int = self.i64_type();
                let index = builder.build_phi(int, "index").map_err(|e| e.to_string())?;
                let current = index.as_basic_value().into_int_value();
                // SAFETY: the loop visits the elements in [0, shape.length).
                let address = unsafe {
                    builder.build_gep(
                        self.llvm_type(ty).unwrap(),
                        scan.get_nth_param(0).unwrap().into_pointer_value(),
                        &[int.const_zero(), current],
                        "gc.element",
                    )
                }
                .map_err(|e| e.to_string())?;
                builder
                    .build_call(element, &[address.into()], "")
                    .map_err(|e| e.to_string())?;
                let next = builder
                    .build_int_add(current, int.const_int(1, false), "next")
                    .map_err(|e| e.to_string())?;
                let more = builder
                    .build_int_compare(
                        IntPredicate::ULT,
                        next,
                        int.const_int(u64::from(shape.length), false),
                        "more",
                    )
                    .map_err(|e| e.to_string())?;
                builder
                    .build_conditional_branch(more, body, end)
                    .map_err(|e| e.to_string())?;
                index.add_incoming(&[(&int.const_zero(), entry), (&next, body)]);
                builder.position_at_end(end);
                scan
            }
            ValueType::Enum(id) => {
                let mut variants = Vec::new();
                for (index, variant) in self.enums[id].variants.clone().iter().enumerate() {
                    let fields = variant
                        .payload
                        .iter()
                        .map(|ty| self.resolve_type(ty, variant.span))
                        .collect::<Result<Vec<_>, _>>()?;
                    let fields = self.field_scanners(fields)?;
                    if !fields.is_empty() {
                        variants.push((index, fields));
                    }
                }
                if variants.is_empty() {
                    return Ok(None);
                }
                let scan = self.new_scanner("scan");
                let slot = scan.get_nth_param(0).unwrap().into_pointer_value();
                let entry = self.context.append_basic_block(scan, "entry");
                let end = self.context.append_basic_block(scan, "end");
                let layout = self.enum_types[id];
                let mut cases = Vec::new();
                let tag_type = self.context.i32_type();
                for (index, fields) in variants {
                    let body = self.context.append_basic_block(scan, "variant");
                    cases.push((tag_type.const_int(index as u64, false), body));
                    builder.position_at_end(body);
                    let payload = builder
                        .build_struct_gep(layout, slot, index as u32 + 1, "gc.payload")
                        .map_err(|e| e.to_string())?;
                    Self::scan_fields(
                        &builder,
                        payload,
                        self.enum_payload_types[id][index],
                        &fields,
                    )?;
                    builder
                        .build_unconditional_branch(end)
                        .map_err(|e| e.to_string())?;
                }
                builder.position_at_end(entry);
                let tag = builder
                    .build_struct_gep(layout, slot, 0, "gc.tag")
                    .map_err(|e| e.to_string())?;
                let tag = builder
                    .build_load(tag_type, tag, "tag")
                    .map_err(|e| e.to_string())?
                    .into_int_value();
                builder
                    .build_switch(tag, end, &cases)
                    .map_err(|e| e.to_string())?;
                builder.position_at_end(end);
                scan
            }
            // Safe references borrow already rooted lexical storage. They
            // cannot point into a vector or escape the lifetime of that storage.
            _ => return Ok(None),
        };
        builder.build_return(None).map_err(|e| e.to_string())?;
        Ok(Some(scan))
    }

    pub(super) fn gc_environment_scanner(
        &mut self,
        layout: StructType<'ctx>,
        captures: &[CaptureLayout],
    ) -> Result<Option<FunctionValue<'ctx>>, Diagnostic> {
        let fields = self.field_scanners(captures.iter().map(|capture| capture.ty))?;
        if fields.is_empty() {
            return Ok(None);
        }
        let scan = self.new_scanner("captures");
        let builder = self.context.create_builder();
        builder.position_at_end(self.context.append_basic_block(scan, "entry"));
        Self::scan_fields(
            &builder,
            scan.get_nth_param(0).unwrap().into_pointer_value(),
            layout,
            &fields,
        )?;
        builder.build_return(None).map_err(|e| e.to_string())?;
        Ok(Some(scan))
    }

    pub(super) fn gc_global_scanner(
        &mut self,
        program: &Program,
    ) -> Result<Option<FunctionValue<'ctx>>, Diagnostic> {
        let mut slots = Vec::new();
        for declaration in &program.globals {
            if let Some(scan) = self.gc_scanner(self.global_types[&declaration.name])? {
                slots.push((self.globals[&declaration.name].as_pointer_value(), scan));
            }
        }
        if slots.is_empty() {
            return Ok(None);
        }
        let scan = self.new_scanner("globals");
        let builder = self.context.create_builder();
        builder.position_at_end(self.context.append_basic_block(scan, "entry"));
        for (slot, scanner) in slots {
            builder
                .build_call(scanner, &[slot.into()], "")
                .map_err(|e| e.to_string())?;
        }
        builder.build_return(None).map_err(|e| e.to_string())?;
        Ok(Some(scan))
    }
}
