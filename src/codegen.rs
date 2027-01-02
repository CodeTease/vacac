use crate::collections::HashMap;
use crate::diagnostic::Diagnostic;
use crate::parser::{
    ArrayElementType, BinaryOp, Block, EnumDecl, Expr, ExternFunction, Function, GlobalDecl,
    LambdaCapture, LambdaKey, MatchPattern, Program, Span, Stmt, StructDecl, Type, UnaryOp,
    is_prelude_enum, is_std_intrinsic, is_std_opaque_struct,
};
use inkwell::attributes::{Attribute, AttributeLoc};
use inkwell::basic_block::BasicBlock;
use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::module::{Linkage, Module};
use inkwell::targets::{
    CodeModel, FileType, InitializationConfig, RelocMode, Target, TargetMachine,
};
use inkwell::types::{BasicMetadataTypeEnum, BasicType, BasicTypeEnum, FunctionType, StructType};
use inkwell::values::{
    ArrayValue, BasicMetadataValueEnum, BasicValue, BasicValueEnum, FloatValue, FunctionValue,
    GlobalValue, IntValue, PointerValue,
};
use inkwell::{AddressSpace, FloatPredicate, IntPredicate, OptimizationLevel};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ValueType {
    I64,
    F32,
    F64,
    Bool,
    Str,
    Unit,
    Array(usize),
    Enum(usize),
    Struct(usize),
    Tuple(usize),
    Vector(usize),
    Function(usize),
    Reference(usize),
    MutableReference(usize),
    Weak(usize),
    Future(usize),
    NativeTask(usize),
    RawPointer(usize),
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct FunctionShape {
    params: Vec<ValueType>,
    return_type: ValueType,
}

#[derive(Clone, Copy)]
struct ArrayShape {
    element: ArrayElementType,
    length: u32,
}

#[derive(Clone, Copy)]
struct VectorShape {
    element: ArrayElementType,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReferenceKind {
    Shared,
    Mutable,
}

#[derive(Clone, PartialEq, Eq)]
enum MutableReferenceOrigin {
    Place {
        binding_id: usize,
        projections: Vec<MutableReferenceProjection>,
    },
    Unknown,
}

#[derive(Clone, PartialEq, Eq)]
enum MutableReferenceProjection {
    Field(String),
    Index(Option<i64>),
}

impl MutableReferenceOrigin {
    fn overlaps(&self, other: &Self) -> bool {
        let (
            Self::Place {
                binding_id: left_id,
                projections: left,
            },
            Self::Place {
                binding_id: right_id,
                projections: right,
            },
        ) = (self, other)
        else {
            return true;
        };
        if left_id != right_id {
            return false;
        }
        for (left, right) in left.iter().zip(right) {
            match (left, right) {
                (
                    MutableReferenceProjection::Field(left),
                    MutableReferenceProjection::Field(right),
                ) if left == right => {}
                (
                    MutableReferenceProjection::Index(Some(left)),
                    MutableReferenceProjection::Index(Some(right)),
                ) if left == right => {}
                (MutableReferenceProjection::Field(_), MutableReferenceProjection::Field(_))
                | (
                    MutableReferenceProjection::Index(Some(_)),
                    MutableReferenceProjection::Index(Some(_)),
                ) => return false,
                _ => return true,
            }
        }
        true
    }
}

#[derive(Clone)]
struct Local<'ctx> {
    pointer: PointerValue<'ctx>,
    ty: ValueType,
    immutable: bool,
    loop_variable: bool,
    /// True when `pointer` names storage inside a managed allocation, such as
    /// a closure capture slot, rather than a stack alloca.
    heap_backed: bool,
    /// Managed base address of the containing allocation for a heap-backed
    /// local, used by the known-owner write barrier.
    heap_owner: Option<PointerValue<'ctx>>,
    binding_id: usize,
    mutable_reference_origin: Option<MutableReferenceOrigin>,
}

#[derive(Clone)]
struct CaptureLayout {
    name: String,
    ty: ValueType,
    immutable: bool,
    loop_variable: bool,
}

struct TypedValue<'ctx> {
    value: Option<BasicValueEnum<'ctx>>,
    ty: ValueType,
}

struct LoopTarget<'ctx> {
    continue_target: BasicBlock<'ctx>,
    break_target: BasicBlock<'ctx>,
    value_loop: bool,
    result_type: Option<ValueType>,
    incoming: Vec<(BasicValueEnum<'ctx>, BasicBlock<'ctx>)>,
    root_depth: gc::RootDepth,
}

struct Codegen<'ctx> {
    context: &'ctx Context,
    module: Module<'ctx>,
    builder: Builder<'ctx>,
    functions: HashMap<String, FunctionValue<'ctx>>,
    signatures: HashMap<String, (Vec<ValueType>, ValueType)>,
    enums: Vec<EnumDecl>,
    enum_ids: HashMap<String, usize>,
    enum_types: Vec<StructType<'ctx>>,
    enum_payload_types: Vec<Vec<StructType<'ctx>>>,
    structs: Vec<StructDecl>,
    struct_ids: HashMap<String, usize>,
    struct_types: Vec<StructType<'ctx>>,
    tuple_shapes: Vec<Vec<ValueType>>,
    tuple_shape_ids: HashMap<Vec<ValueType>, usize>,
    array_shapes: Vec<ArrayShape>,
    array_shape_ids: HashMap<(ArrayElementType, u32), usize>,
    vector_shapes: Vec<VectorShape>,
    vector_shape_ids: HashMap<ArrayElementType, usize>,
    function_shapes: Vec<FunctionShape>,
    function_shape_ids: HashMap<FunctionShape, usize>,
    reference_types: Vec<ValueType>,
    reference_type_ids: HashMap<ValueType, usize>,
    reference_targets_in_progress: crate::collections::HashSet<ValueType>,
    mutable_reference_types: Vec<ValueType>,
    mutable_reference_type_ids: HashMap<ValueType, usize>,
    weak_types: Vec<ValueType>,
    weak_type_ids: HashMap<ValueType, usize>,
    future_types: Vec<ValueType>,
    future_type_ids: HashMap<ValueType, usize>,
    native_task_types: Vec<ValueType>,
    native_task_type_ids: HashMap<ValueType, usize>,
    async_functions: HashMap<String, FunctionValue<'ctx>>,
    async_native_functions: HashMap<String, ExternFunction>,
    raw_pointer_types: Vec<(ValueType, bool)>,
    raw_pointer_type_ids: HashMap<(ValueType, bool), usize>,
    scopes: Vec<HashMap<String, Local<'ctx>>>,
    string_literals: HashMap<String, PointerValue<'ctx>>,
    loop_targets: Vec<LoopTarget<'ctx>>,
    current_function: Option<FunctionValue<'ctx>>,
    return_type: ValueType,
    module_context: String,
    function_visibility: HashMap<String, (String, bool)>,
    enum_visibility: HashMap<String, (String, bool)>,
    struct_visibility: HashMap<String, (String, bool)>,
    global_declarations: HashMap<String, GlobalDecl>,
    global_types: HashMap<String, ValueType>,
    globals: HashMap<String, GlobalValue<'ctx>>,
    global_constant_values: HashMap<String, ConstantValue>,
    global_states: HashMap<String, u8>,
    next_lambda_id: usize,
    next_binding_id: usize,
    lambda_captures: HashMap<LambdaKey, Vec<LambdaCapture>>,
    lambda_capture_types: HashMap<String, Vec<CaptureLayout>>,
    lambda_owner: String,
    function_adapters: HashMap<String, FunctionValue<'ctx>>,
    next_adapter_id: usize,
    c_string_wrappers: HashMap<String, FunctionValue<'ctx>>,
    extern_string_functions: HashMap<String, ExternFunction>,
    /// Names declared by the Vaca program, used for lazy C-library collision
    /// checks when a standard-library helper is emitted on demand.
    function_symbols: HashMap<String, Span>,
    extern_symbols: HashMap<String, Span>,
    precise_gc: bool,
    finalize_gc: bool,
    /// Whether any reachable std::thread::spawn specialization requires
    /// managed-container guards. Single-thread programs emit no such calls.
    threads_enabled: bool,
    gc_frame: gc::GcFrame<'ctx>,
    pending_gc_frames: Vec<gc::PendingGcFrame<'ctx>>,
    gc_scanners: HashMap<ValueType, Option<FunctionValue<'ctx>>>,
    gc_pointer_scanner: Option<FunctionValue<'ctx>>,
    next_gc_scanner_id: usize,
}

/// An emitted-code optimization level selected on the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptLevel {
    O0,
    O1,
    O2,
    O3,
}

/// Create the LLVM context for a compiler build.
///
/// Local value and block names are debug aids only. Discarding them outside
/// `--emit-llvm` saves symbol-table and memory work while retaining global
/// function and variable names, which are part of the module ABI.
fn compiler_context(discard_value_names: bool) -> Context {
    let context = Context::create();
    if discard_value_names {
        // Safety: `context` owns a valid LLVMContextRef and stays alive for
        // the entire build; the flag affects only values created afterwards.
        unsafe {
            inkwell::llvm_sys::core::LLVMContextSetDiscardValueNames(context.raw(), 1);
        }
    }
    context
}

pub fn emit_object(
    program: &Program,
    path: &Path,
    level: Option<OptLevel>,
    precise_gc: bool,
    finalize_gc: bool,
) -> Result<bool, Diagnostic> {
    output::emit_object(program, path, level, precise_gc, finalize_gc)
}

pub fn check(program: &Program, precise_gc: bool) -> Result<(), Diagnostic> {
    let context = compiler_context(true);
    Codegen::build_module(&context, program, precise_gc, false).map(|_| ())
}

pub fn emit_llvm(
    program: &Program,
    path: &Path,
    level: Option<OptLevel>,
    precise_gc: bool,
    finalize_gc: bool,
) -> Result<(), Diagnostic> {
    output::emit_llvm(program, path, level, precise_gc, finalize_gc)
}

mod aggregates;
mod arrays;
mod calls;
mod declarations;
mod equality;
mod expression_helpers;
mod expressions;
mod gc;
mod gc_effect;
mod globals;
mod loops;
mod matching;
mod operators;
mod output;
mod places;
mod results;
mod runtime;
mod statements;

fn codegen_span_of_expr(expr: &Expr) -> Span {
    match expr {
        Expr::Integer(_, span)
        | Expr::Float32(_, span)
        | Expr::Float(_, span)
        | Expr::Bool(_, span)
        | Expr::String(_, span)
        | Expr::Null { span, .. }
        | Expr::Unit(span)
        | Expr::Tuple(_, span)
        | Expr::Array(_, span)
        | Expr::Variable(_, span, _)
        | Expr::Index { span, .. }
        | Expr::Field { span, .. }
        | Expr::Struct { span, .. }
        | Expr::Unary { span, .. }
        | Expr::Binary { span, .. }
        | Expr::Call { span, .. }
        | Expr::TraitCall { span, .. }
        | Expr::CallValue { span, .. }
        | Expr::Lambda { span, .. }
        | Expr::If { span, .. }
        | Expr::Match { span, .. }
        | Expr::Try { span, .. }
        | Expr::Loop { span, .. }
        | Expr::Variant { span, .. }
        | Expr::Await { span, .. } => *span,
    }
}

impl<'ctx> Codegen<'ctx> {
    fn type_name(&self, ty: ValueType) -> String {
        match ty {
            ValueType::I64 => "i64".into(),
            ValueType::F32 => "f32".into(),
            ValueType::F64 => "f64".into(),
            ValueType::Bool => "bool".into(),
            ValueType::Str => "str".into(),
            ValueType::Unit => "unit".into(),
            ValueType::Array(index) => self.array_shape_name(index),
            ValueType::Vector(index) => format!(
                "Vec<{}>",
                self.array_element_type_name(self.vector_shapes[index].element)
            ),
            ValueType::Enum(index) => self.enums[index].name.clone(),
            ValueType::Struct(index) => self.structs[index].name.clone(),
            ValueType::Tuple(index) => {
                let elements = self.tuple_shapes[index]
                    .iter()
                    .map(|ty| self.type_name(*ty))
                    .collect::<Vec<_>>();
                let trailing_comma = if elements.len() == 1 { "," } else { "" };
                format!("({}{trailing_comma})", elements.join(", "))
            }
            ValueType::Function(index) => {
                let shape = &self.function_shapes[index];
                format!(
                    "fn({}) -> {}",
                    shape
                        .params
                        .iter()
                        .map(|ty| self.type_name(*ty))
                        .collect::<Vec<_>>()
                        .join(", "),
                    self.type_name(shape.return_type)
                )
            }
            ValueType::Reference(index) => {
                format!("&{}", self.type_name(self.reference_types[index]))
            }
            ValueType::MutableReference(index) => {
                format!(
                    "&mut {}",
                    self.type_name(self.mutable_reference_types[index])
                )
            }
            ValueType::Weak(index) => {
                format!("Weak<{}>", self.type_name(self.weak_types[index]))
            }
            ValueType::Future(index) => {
                format!("Future<{}>", self.type_name(self.future_types[index]))
            }
            ValueType::NativeTask(index) => {
                format!(
                    "NativeTask<{}>",
                    self.type_name(self.native_task_types[index])
                )
            }
            ValueType::RawPointer(index) => {
                let (target, mutable) = self.raw_pointer_types[index];
                format!(
                    "*{} {}",
                    if mutable { "mut" } else { "const" },
                    self.type_name(target)
                )
            }
        }
    }

    fn array_element_type_name(&self, element: ArrayElementType) -> String {
        match element {
            ArrayElementType::I64 => "i64".into(),
            ArrayElementType::F32 => "f32".into(),
            ArrayElementType::F64 => "f64".into(),
            ArrayElementType::Bool => "bool".into(),
            ArrayElementType::Str => "str".into(),
            ArrayElementType::Enum(index) => self.enums[index].name.clone(),
            ArrayElementType::Struct(index) => self.structs[index].name.clone(),
            ArrayElementType::Array(index) => self.array_shape_name(index),
            ArrayElementType::Vector(index) => format!(
                "Vec<{}>",
                self.array_element_type_name(self.vector_shapes[index].element)
            ),
            ArrayElementType::Tuple(index) => format!(
                "({})",
                self.tuple_shapes[index]
                    .iter()
                    .map(|ty| self.type_name(*ty))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            ArrayElementType::Function(index) => {
                let shape = &self.function_shapes[index];
                format!(
                    "fn({}) -> {}",
                    shape
                        .params
                        .iter()
                        .map(|ty| self.type_name(*ty))
                        .collect::<Vec<_>>()
                        .join(", "),
                    self.type_name(shape.return_type)
                )
            }
            ArrayElementType::Reference(index) => {
                format!("&{}", self.type_name(self.reference_types[index]))
            }
            ArrayElementType::MutableReference(index) => {
                format!(
                    "&mut {}",
                    self.type_name(self.mutable_reference_types[index])
                )
            }
            ArrayElementType::Weak(index) => {
                format!("Weak<{}>", self.type_name(self.weak_types[index]))
            }
            ArrayElementType::Future(index) => {
                format!("Future<{}>", self.type_name(self.future_types[index]))
            }
            ArrayElementType::NativeTask(index) => {
                format!(
                    "NativeTask<{}>",
                    self.type_name(self.native_task_types[index])
                )
            }
            ArrayElementType::RawPointer(index) => {
                let (target, mutable) = self.raw_pointer_types[index];
                format!(
                    "*{} {}",
                    if mutable { "mut" } else { "const" },
                    self.type_name(target)
                )
            }
        }
    }

    fn array_shape_name(&self, index: usize) -> String {
        let shape = self.array_shapes[index];
        let element = self.array_element_type_name(shape.element);
        format!("[{element}; {}]", shape.length)
    }
}

#[derive(Clone)]
struct ConstantValue {
    ty: ValueType,
    data: ConstantData,
}

#[derive(Clone)]
enum ConstantData {
    I64(i64),
    F32(f32),
    F64(f64),
    Bool(bool),
    Str(String),
    GlobalReference(String),
    Array(Vec<ConstantValue>),
    Tuple(Vec<ConstantValue>),
    Struct(Vec<ConstantValue>),
    Enum {
        variant: usize,
        payload: Vec<ConstantValue>,
    },
}
