//! From the body of a kernel to its machine code, with Cranelift.
//!
//! One pass checks the types and writes the instructions. What it cannot
//! translate, or not to the very result of the evaluator, it refuses, with the
//! reason; the kernel is then interpreted.
//!
//! A number and a boolean are values of the processor, and a string is the
//! address of one: they never change. A vector does, because
//! `(setq v (vector-set v i x))` writes into it, and Lisp must not notice. So
//! each variable that holds a vector has a [`Place`] of its own, and so has
//! each vector that an expression makes. From one place to another a vector is
//! copied, or moved, if nobody will read it again where it is.
//!
//! The code finds everything through the [`Runtime`] it is given, the other
//! kernels of the unit too. So there is no address in its bytes, and they mean
//! the same wherever they are loaded.
use super::runtime::{
    Buffer, FAIL_DIVISION, FAIL_INDEX, FAIL_ROOT, FAIL_STACK, Operation, ROUNDS, Runtime,
};
use crate::environment::Name;
use crate::eval::parse_let_binding;
use crate::kernel::{Signature, Type};
use crate::utils::is_reserved_binding_name;
use crate::{LispContext, LispExp};
use cranelift_codegen::Context;
use cranelift_codegen::control::ControlPlane;
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::types::{F64, I8, I32, I64};
use cranelift_codegen::ir::{self, AbiParam, Block, Inst, InstBuilder, MemFlagsData, Value};
use cranelift_codegen::isa::{CallConv, OwnedTargetIsa, TargetIsa};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use std::collections::BTreeMap;
use std::mem::offset_of;
use std::sync::LazyLock;

/// The most bytes of stack that one kernel can take. It looks at the limit
/// with them already taken, so there must be as many below it.
const LARGEST_FRAME: u32 = 64 * 1024;

/// R, or why there is no code.
type Refused<R> = Result<R, String>;

/// A kernel to translate.
pub(super) struct Source<T: LispContext> {
    pub(super) name: Name,
    pub(super) params: Vec<Name>,
    pub(super) signature: Signature,
    /// With the macros expanded.
    pub(super) body: Vec<LispExp<T>>,
    /// The functions that it calls: where a kernel is in the unit, and `None`
    /// for a primitive.
    pub(super) calls: BTreeMap<Name, Option<usize>>,
}

/// This processor, or why there is no code for it.
pub(super) fn isa() -> Refused<&'static OwnedTargetIsa> {
    static ISA: LazyLock<Refused<OwnedTargetIsa>> = LazyLock::new(|| {
        let isa = cranelift_native::builder()?
            .finish(flags()?)
            .map_err(|error| error.to_string())?;
        if isa.pointer_type() != I64 {
            return Err("kernels are compiled for 64-bit processors only".into());
        }
        Ok(isa)
    });
    ISA.as_ref().map_err(Clone::clone)
}

fn flags() -> Refused<settings::Flags> {
    let mut flags = settings::builder();
    let position_independent = if cfg!(target_arch = "x86_64") {
        "true"
    } else {
        // cranelift-jit panics if it is anywhere else.
        "false"
    };
    for (name, value) in [
        ("opt_level", "speed"),
        ("is_pic", position_independent),
        // A frame larger than a page touches each of its pages, or it could
        // step over the guard of the stack. Not with a call to a function,
        // which would be an address in the code.
        ("enable_probestack", "true"),
        ("probestack_strategy", "inline"),
    ] {
        flags.set(name, value).map_err(|error| error.to_string())?;
    }
    Ok(settings::Flags::new(flags))
}

/// The machine code of UNIT: that of each kernel, and then the way into the
/// first one, as `runtime.rs` calls it.
pub(super) fn compile<T: LispContext>(
    isa: &dyn TargetIsa,
    unit: &[Source<T>],
) -> Refused<Vec<Vec<u8>>> {
    let mut parts = Vec::with_capacity(unit.len() + 1);
    for (index, kernel) in unit.iter().enumerate() {
        let code = compile_kernel(isa, unit, index).map_err(|why| match index {
            0 => why,
            _ => format!("in the kernel `{}': {why}", kernel.name),
        })?;
        parts.push(code);
    }
    parts.push(compile_way_in(isa, &unit[0].signature)?);
    Ok(parts)
}

fn compile_kernel<T: LispContext>(
    isa: &dyn TargetIsa,
    unit: &[Source<T>],
    index: usize,
) -> Refused<Vec<u8>> {
    // A kernel asks for its places when it begins, and how many it needs is
    // known when it is translated: so once to count them and, if there are
    // any, once more.
    let (function, places) = translate(isa, unit, index, 0)?;
    if places == 0 {
        return emit(isa, function);
    }
    let (function, _) = translate(isa, unit, index, places)?;
    emit(isa, function)
}

fn emit(isa: &dyn TargetIsa, function: ir::Function) -> Refused<Vec<u8>> {
    let mut context = Context::for_function(function);
    let code = context
        .compile(isa, &mut ControlPlane::default())
        .map_err(|error| error.inner.to_string())?;
    if !code.buffer.relocs().is_empty() {
        return Err("its machine code would hold an address".into());
    }
    let frame = code.buffer.frame_layout();
    if frame.is_some_and(|frame| frame.frame_to_fp_offset > LARGEST_FRAME) {
        return Err("it needs too much stack".into());
    }
    Ok(code.code_buffer().to_vec())
}

/// What holds a KIND in a register.
fn register(kind: Type) -> ir::Type {
    match kind {
        Type::Number => F64,
        Type::Boolean => I8,
        Type::Vector | Type::String => I64,
    }
}

/// How the code of a kernel is called: with the runtime, the arguments and,
/// if the result is a vector, the place to put it in.
fn interface(signature: &Signature, convention: CallConv) -> ir::Signature {
    let mut interface = ir::Signature::new(convention);
    let params = signature.params.iter().map(|kind| register(*kind));
    let params = [I64].into_iter().chain(params);
    interface.params.extend(params.map(AbiParam::new));
    let results = match signature.result {
        Type::Vector => &mut interface.params,
        _ => &mut interface.returns,
    };
    results.push(AbiParam::new(register(signature.result)));
    interface
}

/// The function that `Enter` is in `runtime.rs`.
fn compile_way_in(isa: &dyn TargetIsa, signature: &Signature) -> Refused<Vec<u8>> {
    let convention = isa.default_call_conv();
    let mut function = ir::Function::new();
    function.signature = ir::Signature::new(convention);
    function.signature.params.extend([AbiParam::new(I64); 3]);

    let mut context = FunctionBuilderContext::new();
    let mut builder = FunctionBuilder::new(&mut function, &mut context);
    let start = builder.create_block();
    builder.append_block_params_for_function_params(start);
    builder.switch_to_block(start);
    let [runtime, words, result] = *builder.block_params(start) else {
        unreachable!("it has three parameters");
    };

    let flags = MemFlagsData::trusted();
    let mut args = vec![runtime];
    for (index, kind) in signature.params.iter().enumerate() {
        let offset = (index * size_of::<u64>()) as i32;
        args.push(match kind {
            Type::Number => builder.ins().load(F64, flags, words, offset),
            Type::Boolean => {
                let word = builder.ins().load(I64, flags, words, offset);
                builder.ins().ireduce(I8, word)
            }
            Type::Vector | Type::String => builder.ins().load(I64, flags, words, offset),
        });
    }
    if signature.result == Type::Vector {
        args.push(result);
    }
    let table = offset_of!(Runtime, table) as i32;
    let table = builder.ins().load(I64, flags, runtime, table);
    let kernel = builder.ins().load(I64, flags, table, 0);
    let interface = builder.import_signature(interface(signature, convention));
    let call = builder.ins().call_indirect(interface, kernel, &args);
    if let Some(&answer) = builder.inst_results(call).first() {
        let answer = match signature.result {
            Type::Boolean => builder.ins().uextend(I64, answer),
            _ => answer,
        };
        builder.ins().store(flags, answer, result, 0);
    }
    builder.ins().return_(&[]);
    builder.seal_all_blocks();
    builder.finalize(isa.frontend_config());
    emit(isa, function)
}

/// Where a vector is.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// At this address, which the caller gave. It is an argument, and only
    /// read; or it is for the result, and only written, with the last thing
    /// that the kernel does.
    Outer(Value),
    /// Among those of the kernel, the one with this number.
    Own(u32),
}

/// What an expression is worth.
#[derive(Clone, Copy)]
enum Operand {
    /// Of any type but a vector.
    Register(Type, Value),
    Vector(Place),
}

impl Operand {
    fn kind(self) -> Type {
        match self {
            Self::Register(kind, _) => kind,
            Self::Vector(_) => Type::Vector,
        }
    }
}

/// What holds a value while the kernel runs: the type never changes.
#[derive(Clone, Copy, PartialEq)]
enum Held {
    Register(Type, Variable),
    Vector(Place),
}

/// A variable of Lisp.
struct Local {
    name: Name,
    held: Held,
}

/// What an expression is translated for.
#[derive(Clone, Copy)]
enum Goal {
    /// For its effects.
    Effect,
    Value,
    /// To leave its value there. So many variables were in scope: those that
    /// the expression adds end with it.
    Put(Held, usize),
    /// To end the kernel with its value.
    Return,
}

/// `if`, `when`, `unless`, `cond`, `and` or `or`. They are all clauses, tried
/// in order, and what to do when none is taken.
struct Conditional<'e, T: LispContext> {
    clauses: Vec<Clause<'e, T>>,
    otherwise: &'e [LispExp<T>],
}

struct Clause<'e, T: LispContext> {
    test: &'e LispExp<T>,
    /// Whether to take the clause when the test is true, or when it is nil.
    wanted: bool,
    /// `None`: the value of the clause is that of the test.
    body: Option<&'e [LispExp<T>]>,
}

impl<'e, T: LispContext> Conditional<'e, T> {
    /// HEAD with ARGS, which is the form E; or `None`, if it is no such form.
    fn new(e: &LispExp<T>, head: &str, args: &'e [LispExp<T>]) -> Refused<Option<Self>> {
        let clause = |test, wanted, body| Clause { test, wanted, body };
        let (clauses, otherwise) = match (head, args) {
            ("if", [test, then, otherwise @ ..]) => {
                let then = Some(std::slice::from_ref(then));
                (vec![clause(test, true, then)], otherwise)
            }
            ("when", [test, body @ ..]) => (vec![clause(test, true, Some(body))], &[][..]),
            ("unless", [test, body @ ..]) => (vec![clause(test, false, Some(body))], &[][..]),
            ("cond", clauses) => {
                let clauses = clauses.iter().map(|part| {
                    let LispExp::Form(part) = part else {
                        return Err(malformed(e));
                    };
                    match part.split_first() {
                        Some((test, [])) => Ok(clause(test, true, None)),
                        Some((test, body)) => Ok(clause(test, true, Some(body))),
                        None => Err(malformed(e)),
                    }
                });
                (clauses.collect::<Refused<_>>()?, &[][..])
            }
            ("and", [tests @ .., last]) => {
                let clauses = tests.iter().map(|test| clause(test, false, Some(&[])));
                (clauses.collect(), std::slice::from_ref(last))
            }
            ("or", [tests @ .., last]) => {
                let clauses = tests.iter().map(|test| clause(test, true, None));
                (clauses.collect(), std::slice::from_ref(last))
            }
            ("if" | "when" | "unless", _) => return Err(malformed(e)),
            _ => return Ok(None),
        };
        Ok(Some(Self::decided(clauses, otherwise)))
    }

    /// Without the clauses that a constant test never takes, and those that
    /// come after one that it always does: `(t ...)` in a `cond` has no nil to
    /// give after it.
    fn decided(clauses: Vec<Clause<'e, T>>, otherwise: &'e [LispExp<T>]) -> Self {
        let mut left = Vec::with_capacity(clauses.len());
        for clause in clauses {
            let truth = match clause.test {
                LispExp::Number(_) => true,
                LispExp::Symbol(name) if name.as_str() == "t" => true,
                test if test.is_nil() => false,
                _ => {
                    left.push(clause);
                    continue;
                }
            };
            if truth == clause.wanted {
                let test = std::slice::from_ref(clause.test);
                return Self {
                    clauses: left,
                    otherwise: clause.body.unwrap_or(test),
                };
            }
        }
        Self {
            clauses: left,
            otherwise,
        }
    }
}

/// The function that the form E calls, or the special form that it is, and the
/// arguments.
fn call_in<T: LispContext>(e: &LispExp<T>) -> Option<(&Name, &[LispExp<T>])> {
    let LispExp::Form(form) = e else {
        return None;
    };
    match form.split_first() {
        Some((LispExp::Symbol(head), args)) => Some((head, args)),
        _ => None,
    }
}

/// Whether there is in E a `setq`: of NAME, if that is given.
fn assigns<T: LispContext>(e: &LispExp<T>, name: Option<&Name>) -> bool {
    let LispExp::Form(form) = e else {
        return false;
    };
    let here = match call_in(e) {
        Some((head, pairs)) if head.as_str() == "setq" => name.is_none_or(|name| {
            let mut names = pairs.iter().step_by(2);
            names.any(|e| matches!(e, LispExp::Symbol(assigned) if assigned == name))
        }),
        _ => false,
    };
    here || form.iter().any(|e| assigns(e, name))
}

/// E, as short as the reason for a refusal has room for.
fn shown<T: LispContext>(e: &LispExp<T>) -> String {
    const LONGEST: usize = 60;
    let text = format!("{e:?}");
    match text.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text,
    }
}

fn malformed<T: LispContext>(e: &LispExp<T>) -> String {
    format!("malformed: {}", shown(e))
}

fn mismatch<T: LispContext>(e: &LispExp<T>, is: Type, wanted: Type) -> String {
    format!("{} is a {}, not a {}", shown(e), is.name(), wanted.name())
}

/// Whether the processor rounds a number with one instruction. An x86-64 from
/// before 2008 does not, nor do some virtual ones, and there Cranelift calls a
/// function of the C library.
fn has_rounding(isa: &dyn TargetIsa) -> bool {
    let flags = isa.isa_flags();
    let mut sse41 = flags.iter().filter(|flag| flag.name == "has_sse41");
    sse41.all(|flag| flag.as_bool() == Some(true))
}

/// The function for the kernel at INDEX of UNIT, with PLACES for the vectors,
/// and how many it needs.
fn translate<T: LispContext>(
    isa: &dyn TargetIsa,
    unit: &[Source<T>],
    index: usize,
    places: u32,
) -> Refused<(ir::Function, u32)> {
    let kernel = &unit[index];
    let result = kernel.signature.result;
    if result == Type::String {
        return Err("a kernel that returns a string is not compiled".into());
    }

    let mut function = ir::Function::new();
    function.signature = interface(&kernel.signature, isa.default_call_conv());
    let mut context = FunctionBuilderContext::new();
    let mut builder = FunctionBuilder::new(&mut function, &mut context);
    let entry = builder.create_block();
    builder.append_block_params_for_function_params(entry);
    builder.switch_to_block(entry);
    let given = builder.block_params(entry).to_vec();
    let answer = match result {
        Type::Vector => Held::Vector(Place::Outer(given[given.len() - 1])),
        _ => Held::Register(result, builder.declare_var(register(result))),
    };
    let mut to = Translator {
        unit,
        index,
        convention: isa.default_call_conv(),
        rounds: has_rounding(isa),
        runtime: given[0],
        first_place: builder.ins().iconst(I64, 0),
        places: 0,
        scope: Vec::new(),
        answer,
        start: builder.create_block(),
        returned: builder.create_block(),
        failed: builder.create_block(),
        builder,
    };
    to.enter(&given[1..], places);
    to.body(&kernel.body, Goal::Return)?;
    to.leave(places);

    let needed = to.places;
    to.builder.seal_all_blocks();
    to.builder.finalize(isa.frontend_config());
    Ok((function, needed))
}

/// The translation of a kernel, which writes where the builder is.
struct Translator<'a, T: LispContext> {
    unit: &'a [Source<T>],
    /// The kernel, among those of the unit.
    index: usize,
    convention: CallConv,
    /// What [`has_rounding`] says.
    rounds: bool,
    /// The address of the [`Runtime`].
    runtime: Value,
    /// The address of the first place of the kernel, and how many it has.
    first_place: Value,
    places: u32,
    /// The variables, the innermost last. The first are the parameters.
    scope: Vec<Local>,
    /// What holds the result.
    answer: Held,
    /// Where the body starts, with the parameters in their variables.
    start: Block,
    /// Where the kernel returns, with the result where it goes.
    returned: Block,
    /// Where it returns after a failure, which the runtime knows already.
    failed: Block,
    builder: FunctionBuilder<'a>,
}

impl<T: LispContext> Translator<'_, T> {
    // The kernel.

    /// What comes before the body: GIVEN are the arguments.
    fn enter(&mut self, given: &[Value], places: u32) {
        let stack = self.builder.ins().get_stack_pointer(I64);
        let limit = self.load(I64, self.runtime, offset_of!(Runtime, stack_limit));
        let below = IntCC::UnsignedLessThan;
        let ended = self.builder.ins().icmp(below, stack, limit);
        self.fail_if(&[ended], FAIL_STACK, &[]);
        if places > 0 {
            let count = self.builder.ins().iconst(I64, i64::from(places));
            let call = self.ask(offset_of!(Runtime, enter), &[count], Some(I64));
            self.first_place = self.builder.inst_results(call)[0];
        }

        let kernel = &self.unit[self.index];
        for ((name, kind), value) in kernel
            .params
            .iter()
            .zip(&kernel.signature.params)
            .zip(given)
        {
            let held = match kind {
                Type::Vector => {
                    let place = Place::Outer(*value);
                    // The one of the caller must stay as it is.
                    if kernel.body.iter().any(|e| assigns(e, Some(name))) {
                        self.hold(Operand::Vector(place))
                    } else {
                        Held::Vector(place)
                    }
                }
                _ => self.hold(Operand::Register(*kind, *value)),
            };
            self.bind(name, held);
        }
        self.jump(self.start);
        self.at(self.start);
        self.count_round();
    }

    /// What comes after the body.
    fn leave(&mut self, places: u32) {
        self.at(self.returned);
        if places > 0 {
            self.ask(offset_of!(Runtime, leave), &[], None);
        }
        let results = match self.answer {
            Held::Register(_, variable) => vec![self.builder.use_var(variable)],
            Held::Vector(_) => vec![],
        };
        self.builder.ins().return_(&results);

        self.at(self.failed);
        self.builder.set_cold_block(self.failed);
        let results = match self.answer {
            Held::Register(Type::Number, _) => vec![self.number(0.0)],
            Held::Register(..) => vec![self.boolean(false)],
            Held::Vector(_) => vec![],
        };
        self.builder.ins().return_(&results);
    }

    // Expressions.

    /// E, for GOAL: the answer is the value, if that is what it is for.
    ///
    /// After [`Goal::Return`] the block has ended: nothing can follow.
    fn expression(&mut self, e: &LispExp<T>, goal: Goal) -> Refused<Option<Operand>> {
        let Some((head, args)) = call_in(e) else {
            let value = self.atom(e)?;
            return self.give(e, value, goal);
        };
        if let Some(conditional) = Conditional::new(e, head, args)? {
            return self.conditional(&conditional, goal);
        }
        match (head.as_str(), args) {
            // Without arguments: with them they are conditionals.
            ("and", _) => {
                let value = Operand::Register(Type::Boolean, self.boolean(true));
                self.give(e, value, goal)
            }
            ("or", _) => self.body(&[], goal),
            ("progn", body) => self.body(body, goal),
            ("let", [bindings, body @ ..]) => self.bindings(e, bindings, false, body, goal),
            ("let*", [bindings, body @ ..]) => self.bindings(e, bindings, true, body, goal),
            ("setq", pairs) => match pairs.as_chunks() {
                (pairs @ [.., [last, _]], []) => {
                    for [name, value] in pairs {
                        let held = self.variable(name)?;
                        self.expression(value, Goal::Put(held, self.scope.len()))?;
                    }
                    let held = self.variable(last)?;
                    let value = self.read(held);
                    self.give(e, value, goal)
                }
                _ => Err(malformed(e)),
            },
            ("while", [test, body @ ..]) => match goal {
                Goal::Effect => self.repeat(test, body).map(|()| None),
                _ => Err("the value of `while' is not compiled".into()),
            },
            ("dotimes", [LispExp::Form(spec), body @ ..]) => match &spec[..] {
                [LispExp::Symbol(name), count, value @ ..]
                    if value.len() < 2 && !is_reserved_binding_name(name) =>
                {
                    self.count_to(name, count, value, body, goal)
                }
                _ => Err(malformed(e)),
            },
            ("let" | "let*" | "while" | "dotimes", _) => Err(malformed(e)),
            _ => match self.callee(head) {
                Some(callee) => self.call(e, callee, args, goal),
                None => {
                    let value = self.operation(e, head, args, goal)?;
                    self.give(e, value, goal)
                }
            },
        }
    }

    fn value(&mut self, e: &LispExp<T>) -> Refused<Operand> {
        let value = self.expression(e, Goal::Value)?;
        Ok(value.expect("a value is the goal"))
    }

    /// The value of E, which must be a KIND and that no vector.
    fn scalar(&mut self, e: &LispExp<T>, kind: Type) -> Refused<Value> {
        match self.value(e)? {
            Operand::Register(is, value) if is == kind => Ok(value),
            other => Err(mismatch(e, other.kind(), kind)),
        }
    }

    /// The vector that E is worth, which must not change while LATER are
    /// evaluated: in `(f v (progn (setq v ...) 1))` the first argument is the
    /// vector of before.
    fn vector(&mut self, e: &LispExp<T>, later: &[LispExp<T>]) -> Refused<Place> {
        match self.value(e)? {
            Operand::Vector(place @ Place::Own(_)) if later.iter().any(|e| assigns(e, None)) => {
                Ok(self.detached(place))
            }
            Operand::Vector(place) => Ok(place),
            other => Err(mismatch(e, other.kind(), Type::Vector)),
        }
    }

    /// An expression that is not a call.
    fn atom(&mut self, e: &LispExp<T>) -> Refused<Operand> {
        match e {
            LispExp::Number(n) => Ok(Operand::Register(Type::Number, self.number(*n))),
            LispExp::Symbol(name) if name.as_str() == "t" => {
                Ok(Operand::Register(Type::Boolean, self.boolean(true)))
            }
            e if e.is_nil() => Ok(Operand::Register(Type::Boolean, self.boolean(false))),
            LispExp::Symbol(_) => {
                let held = self.variable(e)?;
                Ok(self.read(held))
            }
            _ => Err(format!("{} is not compiled", shown(e))),
        }
    }

    /// FORMS in order, the last one for GOAL. Without any it is nil.
    fn body(&mut self, forms: &[LispExp<T>], goal: Goal) -> Refused<Option<Operand>> {
        let Some((last, others)) = forms.split_last() else {
            return self.expression(&LispExp::nil(), goal);
        };
        self.effects(others)?;
        self.expression(last, goal)
    }

    fn effects(&mut self, forms: &[LispExp<T>]) -> Refused<()> {
        for e in forms {
            self.expression(e, Goal::Effect)?;
        }
        Ok(())
    }

    /// Do with VALUE, that E is worth, what GOAL says.
    fn give(&mut self, e: &LispExp<T>, value: Operand, goal: Goal) -> Refused<Option<Operand>> {
        let held = match goal {
            Goal::Effect => return Ok(None),
            Goal::Value => return Ok(Some(value)),
            Goal::Put(held, _) => held,
            Goal::Return => self.answer,
        };
        match (held, value) {
            (Held::Register(kind, variable), Operand::Register(is, value)) if is == kind => {
                self.builder.def_var(variable, value);
            }
            (Held::Vector(place), Operand::Vector(from)) => self.put(place, from, goal),
            (Held::Register(kind, _), _) => return Err(mismatch(e, value.kind(), kind)),
            (Held::Vector(_), _) => return Err(mismatch(e, value.kind(), Type::Vector)),
        }
        if let Goal::Return = goal {
            self.jump(self.returned);
        }
        Ok(None)
    }

    // Variables.

    fn find(&self, name: &Name) -> Option<usize> {
        self.scope.iter().rposition(|local| local.name == *name)
    }

    /// The variable that the symbol E names.
    fn variable(&self, e: &LispExp<T>) -> Refused<Held> {
        match e {
            LispExp::Symbol(name) => match self.find(name) {
                Some(index) => Ok(self.scope[index].held),
                None => Err(format!("`{name}' is not a local variable")),
            },
            _ => Err(format!("{} is not a variable", shown(e))),
        }
    }

    fn bind(&mut self, name: &Name, held: Held) {
        let name = name.clone();
        self.scope.push(Local { name, held });
    }

    fn read(&mut self, held: Held) -> Operand {
        match held {
            Held::Register(kind, variable) => {
                Operand::Register(kind, self.builder.use_var(variable))
            }
            Held::Vector(place) => Operand::Vector(place),
        }
    }

    /// Something new that holds VALUE.
    fn hold(&mut self, value: Operand) -> Held {
        match value {
            Operand::Register(kind, value) => Held::Register(kind, self.new_variable(value)),
            Operand::Vector(place) => Held::Vector(self.detached(place)),
        }
    }

    /// `let`, or `let*` if SEQUENTIAL, which is the form E.
    fn bindings(
        &mut self,
        e: &LispExp<T>,
        bindings: &LispExp<T>,
        sequential: bool,
        body: &[LispExp<T>],
        goal: Goal,
    ) -> Refused<Option<Operand>> {
        let bindings = match bindings {
            LispExp::Form(bindings) => &bindings[..],
            none if none.is_nil() => &[],
            _ => return Err(malformed(e)),
        };
        let outside = self.scope.len();
        let mut new = Vec::with_capacity(bindings.len());
        for (index, binding) in bindings.iter().enumerate() {
            let (name, value) = parse_let_binding(binding, index).map_err(|_| malformed(e))?;
            let value = self.value(value.unwrap_or(&LispExp::nil()))?;
            let held = self.hold(value);
            if sequential {
                self.bind(name, held);
            } else {
                new.push((name, held));
            }
        }
        for (name, held) in new {
            self.bind(name, held);
        }
        let value = self.body(body, goal)?;
        self.scope.truncate(outside);
        Ok(value)
    }

    // Control.

    fn conditional(&mut self, c: &Conditional<'_, T>, goal: Goal) -> Refused<Option<Operand>> {
        let end = self.new_block();
        // The first clause that has a value says what holds it for all.
        let mut common = goal;
        for clause in &c.clauses {
            let (taken, next) = (self.new_block(), self.new_block());
            let value = match clause.body {
                Some(body) => {
                    let (yes, no) = match clause.wanted {
                        true => (taken, next),
                        false => (next, taken),
                    };
                    self.test(clause.test, yes, no)?;
                    self.at(taken);
                    self.body(body, common)?
                }
                None => {
                    let value = self.value(clause.test)?;
                    let truth = self.truth(value);
                    self.branch(truth, taken, next);
                    self.at(taken);
                    self.give(clause.test, value, common)?
                }
            };
            common = self.end_branch(value, common, end);
            self.at(next);
        }
        let value = self.body(c.otherwise, common)?;
        common = self.end_branch(value, common, end);
        if let Goal::Return = goal {
            return Ok(None);
        }
        self.at(end);
        match (goal, common) {
            (Goal::Value, Goal::Put(held, _)) => Ok(Some(self.read(held))),
            _ => Ok(None),
        }
    }

    /// Go from a branch, with its VALUE if it was for that, to END; and what
    /// the branches after it are for.
    fn end_branch(&mut self, value: Option<Operand>, goal: Goal, end: Block) -> Goal {
        let goal = match value {
            Some(value) => Goal::Put(self.hold(value), self.scope.len()),
            None => goal,
        };
        if !matches!(goal, Goal::Return) {
            self.jump(end);
        }
        goal
    }

    /// Go to YES if E is true, and to NO if it is nil.
    fn test(&mut self, e: &LispExp<T>, yes: Block, no: Block) -> Refused<()> {
        match call_in(e) {
            Some((head, [tests @ .., last])) if matches!(head.as_str(), "and" | "or") => {
                for e in tests {
                    let next = self.new_block();
                    match head.as_str() {
                        "and" => self.test(e, next, no)?,
                        _ => self.test(e, yes, next)?,
                    }
                    self.at(next);
                }
                self.test(last, yes, no)
            }
            Some((head, [e]))
                if matches!(head.as_str(), "not" | "null") && self.callee(head).is_none() =>
            {
                self.test(e, no, yes)
            }
            _ => {
                let value = self.value(e)?;
                let truth = self.truth(value);
                self.branch(truth, yes, no);
                Ok(())
            }
        }
    }

    /// Whether VALUE is not nil, as a boolean.
    fn truth(&mut self, value: Operand) -> Value {
        match value {
            Operand::Register(Type::Boolean, value) => value,
            _ => self.boolean(true),
        }
    }

    fn repeat(&mut self, test: &LispExp<T>, body: &[LispExp<T>]) -> Refused<()> {
        let (again, round, end) = (self.new_block(), self.new_block(), self.new_block());
        self.jump(again);
        self.at(again);
        self.test(test, round, end)?;
        self.at(round);
        self.count_round();
        self.effects(body)?;
        self.jump(again);
        self.at(end);
        Ok(())
    }

    /// `dotimes`. The body can assign the variable, and the rounds are as many.
    fn count_to(
        &mut self,
        name: &Name,
        count: &LispExp<T>,
        value: &[LispExp<T>],
        body: &[LispExp<T>],
        goal: Goal,
    ) -> Refused<Option<Operand>> {
        let count = self.scalar(count, Type::Number)?;
        let count = self.builder.ins().fcvt_to_sint_sat(I64, count);
        let zero = self.builder.ins().iconst(I64, 0);
        let done = self.new_variable(zero);
        let zero = self.number(0.0);
        let variable = self.new_variable(zero);
        let outside = self.scope.len();
        self.bind(name, Held::Register(Type::Number, variable));

        let (again, round, end) = (self.new_block(), self.new_block(), self.new_block());
        self.jump(again);
        self.at(again);
        let index = self.builder.use_var(done);
        let more = self.builder.ins().icmp(IntCC::SignedLessThan, index, count);
        self.branch(more, round, end);
        self.at(round);
        self.count_round();
        let number = self.builder.ins().fcvt_from_sint(F64, index);
        self.builder.def_var(variable, number);
        self.effects(body)?;
        let index = self.builder.ins().iadd_imm_s(index, 1);
        self.builder.def_var(done, index);
        self.jump(again);
        self.at(end);

        let value = self.body(value, goal)?;
        self.scope.truncate(outside);
        Ok(value)
    }

    /// Where in the unit the kernel is that the function NAME is, if it is one.
    fn callee(&self, name: &Name) -> Option<usize> {
        *self.unit[self.index].calls.get(name)?
    }

    /// The form E, which calls with ARGS the kernel at CALLEE of the unit.
    fn call(
        &mut self,
        e: &LispExp<T>,
        callee: usize,
        args: &[LispExp<T>],
        goal: Goal,
    ) -> Refused<Option<Operand>> {
        let signature = &self.unit[callee].signature;
        if args.len() != signature.params.len() {
            return Err(malformed(e));
        }
        if matches!(goal, Goal::Return) && callee == self.index && self.starts_again(args) {
            self.start_again(args)?;
            return Ok(None);
        }

        let mut values = vec![self.runtime];
        for (index, (e, kind)) in args.iter().zip(&signature.params).enumerate() {
            values.push(match kind {
                Type::Vector => {
                    let place = self.vector(e, &args[index + 1..])?;
                    self.address(place)
                }
                _ => self.scalar(e, *kind)?,
            });
        }
        let place = match signature.result {
            Type::Vector => {
                let place = self.place_for(goal);
                values.push(self.address(place));
                Some(place)
            }
            _ => None,
        };
        let table = self.load(I64, self.runtime, offset_of!(Runtime, table));
        let code = self.load(I64, table, callee * size_of::<*const u8>());
        let interface = interface(signature, self.convention);
        let call = self.call_address(code, interface, &values);
        let value = match place {
            Some(place) => Operand::Vector(place),
            None => Operand::Register(signature.result, self.builder.inst_results(call)[0]),
        };
        self.give(e, value, goal)
    }

    /// Whether the kernel, which ends by calling itself with ARGS, can go back
    /// to its start instead. Not with other vectors: they would have to be
    /// copied into the places of the parameters.
    fn starts_again(&self, args: &[LispExp<T>]) -> bool {
        args.iter().enumerate().all(|(index, e)| {
            let assigned = match self.scope[index].held {
                Held::Register(..) => return true,
                Held::Vector(place) => matches!(place, Place::Own(_)),
            };
            matches!(e, LispExp::Symbol(name) if self.find(name) == Some(index))
                && !(assigned && args.iter().any(|e| assigns(e, None)))
        })
    }

    fn start_again(&mut self, args: &[LispExp<T>]) -> Refused<()> {
        let mut values = Vec::with_capacity(args.len());
        for (index, e) in args.iter().enumerate() {
            if let Held::Register(kind, variable) = self.scope[index].held {
                values.push((variable, self.scalar(e, kind)?));
            }
        }
        for (variable, value) in values {
            self.builder.def_var(variable, value);
        }
        self.jump(self.start);
        Ok(())
    }

    // Primitives.

    /// The form E, which calls the primitive HEAD with ARGS. A vector that it
    /// makes goes where GOAL wants it.
    fn operation(
        &mut self,
        e: &LispExp<T>,
        head: &str,
        args: &[LispExp<T>],
        goal: Goal,
    ) -> Refused<Operand> {
        match (head, args) {
            ("not" | "null", [arg]) => {
                let value = self.value(arg)?;
                let truth = self.truth(value);
                let value = self.builder.ins().bxor_imm_u(truth, 1);
                Ok(Operand::Register(Type::Boolean, value))
            }
            ("length", [arg]) => {
                let length = match self.value(arg)? {
                    Operand::Vector(place) => {
                        let place = self.address(place);
                        let length = self.load(I64, place, offset_of!(Buffer, len));
                        self.builder.ins().fcvt_from_sint(F64, length)
                    }
                    Operand::Register(Type::String, text) => {
                        let call = self.ask(offset_of!(Runtime, chars), &[text], Some(F64));
                        self.builder.inst_results(call)[0]
                    }
                    other => return Err(mismatch(arg, other.kind(), Type::Vector)),
                };
                Ok(Operand::Register(Type::Number, length))
            }
            ("aref", [vector, index]) => {
                let place = self.vector(vector, std::slice::from_ref(index))?;
                let index = self.scalar(index, Type::Number)?;
                let index = self.index_in(place, index);
                let element = self.element(place, index);
                let value = self.load(F64, element, 0);
                Ok(Operand::Register(Type::Number, value))
            }
            ("vector-set", [vector, index, value]) => {
                let from = self.vector(vector, &args[1..])?;
                let index = self.scalar(index, Type::Number)?;
                let value = self.scalar(value, Type::Number)?;
                let index = self.index_in(from, index);
                let place = self.place_for(goal);
                self.put(place, from, goal);
                let element = self.element(place, index);
                self.store(value, element, 0);
                Ok(Operand::Vector(place))
            }
            ("make-vector", [count, init]) => {
                let count = self.scalar(count, Type::Number)?;
                let init = self.scalar(init, Type::Number)?;
                let place = self.place_for(goal);
                let address = self.address(place);
                self.ask(offset_of!(Runtime, fill), &[address, count, init], None);
                Ok(Operand::Vector(place))
            }
            ("string-to-vector", [text]) => {
                let text = self.scalar(text, Type::String)?;
                let place = self.place_for(goal);
                let address = self.address(place);
                self.ask(offset_of!(Runtime, codes), &[address, text], None);
                Ok(Operand::Vector(place))
            }
            ("not" | "null" | "length" | "aref", _) => Err(malformed(e)),
            ("vector-set" | "make-vector" | "string-to-vector", _) => Err(malformed(e)),
            ("=" | "<" | ">" | "<=" | ">=", _) => {
                let numbers = self.numbers(args)?;
                let value = self
                    .comparison(head, &numbers)
                    .ok_or_else(|| malformed(e))?;
                Ok(Operand::Register(Type::Boolean, value))
            }
            (
                "+" | "-" | "*" | "/" | "mod" | "%" | "1+" | "1-" | "abs" | "min" | "max" | "sqrt"
                | "expt" | "floor" | "ceiling" | "truncate" | "round",
                _,
            ) => {
                let numbers = self.numbers(args)?;
                let value = self
                    .arithmetic(head, &numbers)
                    .ok_or_else(|| malformed(e))?;
                Ok(Operand::Register(Type::Number, value))
            }
            _ => Err(format!("`{head}' is not compiled")),
        }
    }

    fn numbers(&mut self, args: &[LispExp<T>]) -> Refused<Vec<Value>> {
        let numbers = args.iter().map(|e| self.scalar(e, Type::Number));
        numbers.collect()
    }

    /// `None`: they are too few, or too many.
    fn comparison(&mut self, head: &str, numbers: &[Value]) -> Option<Value> {
        let how = match head {
            "<" => FloatCC::LessThan,
            ">" => FloatCC::GreaterThan,
            "<=" => FloatCC::LessThanOrEqual,
            ">=" => FloatCC::GreaterThanOrEqual,
            _ => FloatCC::Equal,
        };
        numbers.first()?;
        let mut all = None;
        for pair in numbers.windows(2) {
            let this = self.builder.ins().fcmp(how, pair[0], pair[1]);
            all = Some(match all {
                Some(all) => self.builder.ins().band(all, this),
                None => this,
            });
        }
        Some(all.unwrap_or_else(|| self.boolean(true)))
    }

    /// As [`Self::comparison`]. The result is that of `base/math.rs`, to the
    /// last bit.
    fn arithmetic(&mut self, head: &str, numbers: &[Value]) -> Option<Value> {
        Some(match (head, numbers) {
            ("+", []) => self.number(0.0),
            ("+", [first, others @ ..]) => {
                // The primitive starts from 0, and 0 + -0 is 0. It is the same
                // to add it to the second number; and a loop that sums into
                // the first does not have to wait for it.
                let zero = self.number(0.0);
                let Some((second, others)) = others.split_first() else {
                    return Some(self.builder.ins().fadd(zero, *first));
                };
                let second = self.builder.ins().fadd(zero, *second);
                let sum = self.builder.ins().fadd(*first, second);
                others
                    .iter()
                    .fold(sum, |sum, n| self.builder.ins().fadd(sum, *n))
            }
            ("-", [n]) => self.builder.ins().fneg(*n),
            ("-", [first, others @ ..]) => others
                .iter()
                .fold(*first, |left, n| self.builder.ins().fsub(left, *n)),
            ("*", []) => self.number(1.0),
            ("*", [first, others @ ..]) => others
                .iter()
                .fold(*first, |product, n| self.builder.ins().fmul(product, *n)),
            ("/", [n]) => {
                let one = self.number(1.0);
                self.quotient(one, *n)
            }
            ("/", [first, others @ ..]) => others
                .iter()
                .fold(*first, |quotient, n| self.quotient(quotient, *n)),
            ("1+", [n]) => {
                let one = self.number(1.0);
                self.builder.ins().fadd(*n, one)
            }
            ("1-", [n]) => {
                let one = self.number(1.0);
                self.builder.ins().fsub(*n, one)
            }
            ("abs", [n]) => self.builder.ins().fabs(*n),
            ("sqrt", [n]) => {
                let zero = self.number(0.0);
                let negative = self.builder.ins().fcmp(FloatCC::LessThan, *n, zero);
                self.fail_if(&[negative], FAIL_ROOT, &[]);
                self.builder.ins().sqrt(*n)
            }
            ("max", [first, others @ ..]) => {
                let than = FloatCC::GreaterThan;
                others.iter().fold(*first, |a, b| self.extreme(than, a, *b))
            }
            ("min", [first, others @ ..]) => {
                let than = FloatCC::LessThan;
                others.iter().fold(*first, |a, b| self.extreme(than, a, *b))
            }
            ("mod" | "%", [a, b]) => self.compute(Operation::Modulo, *a, *b),
            ("expt", [a, b]) => self.compute(Operation::Power, *a, *b),
            ("floor" | "ceiling" | "truncate", [n]) if self.rounds => {
                let whole = match head {
                    "floor" => self.builder.ins().floor(*n),
                    "ceiling" => self.builder.ins().ceil(*n),
                    _ => self.builder.ins().trunc(*n),
                };
                let zero = self.number(0.0);
                self.builder.ins().fadd(whole, zero)
            }
            ("floor", [n]) => self.compute(Operation::Floor, *n, *n),
            ("ceiling", [n]) => self.compute(Operation::Ceiling, *n, *n),
            ("truncate", [n]) => self.compute(Operation::Truncate, *n, *n),
            ("round", [n]) => self.compute(Operation::Round, *n, *n),
            ("floor", [n, d]) => self.compute(Operation::FloorOfQuotient, *n, *d),
            ("ceiling", [n, d]) => self.compute(Operation::CeilingOfQuotient, *n, *d),
            ("truncate", [n, d]) => self.compute(Operation::TruncateOfQuotient, *n, *d),
            ("round", [n, d]) => self.compute(Operation::RoundOfQuotient, *n, *d),
            _ => return None,
        })
    }

    fn quotient(&mut self, a: Value, b: Value) -> Value {
        let zero = self.number(0.0);
        let by_zero = self.builder.ins().fcmp(FloatCC::Equal, b, zero);
        self.fail_if(&[by_zero], FAIL_DIVISION, &[]);
        self.builder.ins().fdiv(a, b)
    }

    /// The one of A and B that is greater, or less, THAN the other. If one is
    /// not a number it is the other one, which `fmax` does not do.
    fn extreme(&mut self, than: FloatCC, a: Value, b: Value) -> Value {
        let beyond = self.builder.ins().fcmp(than, a, b);
        let alone = self.builder.ins().fcmp(FloatCC::Unordered, b, b);
        let first = self.builder.ins().bor(beyond, alone);
        self.builder.ins().select(first, a, b)
    }

    fn compute(&mut self, operation: Operation, a: Value, b: Value) -> Value {
        let operation = self.builder.ins().iconst(I64, operation as i64);
        let args = [operation, a, b];
        let call = self.ask(offset_of!(Runtime, compute), &args, Some(F64));
        self.builder.inst_results(call)[0]
    }

    // Vectors.

    fn new_place(&mut self) -> Place {
        self.places += 1;
        Place::Own(self.places - 1)
    }

    fn address(&mut self, place: Place) -> Value {
        match place {
            Place::Outer(address) => address,
            Place::Own(number) => {
                let offset = i64::from(number) * size_of::<Buffer>() as i64;
                self.builder.ins().iadd_imm_s(self.first_place, offset)
            }
        }
    }

    /// Where to make a vector that is for GOAL. If it is there for good, none
    /// has to be copied after.
    fn place_for(&mut self, goal: Goal) -> Place {
        match (goal, self.answer) {
            (Goal::Put(Held::Vector(place), _), _) => place,
            (Goal::Return, Held::Vector(place)) => place,
            _ => self.new_place(),
        }
    }

    /// Whether the vector in PLACE will be read there again, once it has been
    /// used for GOAL: because a variable has it, or the caller.
    fn is_held(&self, place: Place, goal: Goal) -> bool {
        let left = match goal {
            Goal::Effect | Goal::Value => self.scope.len(),
            Goal::Put(_, left) => left,
            Goal::Return => 0,
        };
        let mut left = self.scope[..left].iter();
        matches!(place, Place::Outer(_)) || left.any(|local| local.held == Held::Vector(place))
    }

    /// PLACE, or a new one with a copy of what is there, if that is held.
    fn detached(&mut self, place: Place) -> Place {
        if !self.is_held(place, Goal::Value) {
            return place;
        }
        let new = self.new_place();
        self.put(new, place, Goal::Value);
        new
    }

    /// Put in PLACE the vector that is in FROM and is for GOAL.
    fn put(&mut self, place: Place, from: Place, goal: Goal) {
        if place == from {
            return;
        }
        let held = self.is_held(from, goal);
        let (place, from) = (self.address(place), self.address(from));
        if held {
            self.ask(offset_of!(Runtime, copy), &[place, from], None);
            return;
        }
        // An exchange, or the memory that is in PLACE would be lost.
        for offset in (0..size_of::<Buffer>()).step_by(size_of::<u64>()) {
            let new = self.load(I64, from, offset);
            let old = self.load(I64, place, offset);
            self.store(new, place, offset);
            self.store(old, from, offset);
        }
    }

    /// INDEX as a whole number, which is one of the vector in PLACE.
    fn index_in(&mut self, place: Place, index: Value) -> Value {
        let place = self.address(place);
        let length = self.load(I64, place, offset_of!(Buffer, len));
        let whole = self.builder.ins().fcvt_to_sint_sat(I64, index);
        let back = self.builder.ins().fcvt_from_sint(F64, whole);
        let other = self.builder.ins().fcmp(FloatCC::NotEqual, back, index);
        // Below zero, it is a very large one without its sign.
        let beyond = IntCC::UnsignedGreaterThanOrEqual;
        let beyond = self.builder.ins().icmp(beyond, whole, length);
        let vector_and_index = [
            (offset_of!(Runtime, fail_vector), place),
            (offset_of!(Runtime, fail_index), index),
        ];
        self.fail_if(&[other, beyond], FAIL_INDEX, &vector_and_index);
        whole
    }

    /// The address of the element at INDEX, which is in the vector.
    fn element(&mut self, place: Place, index: Value) -> Value {
        let place = self.address(place);
        let items = self.load(I64, place, offset_of!(Buffer, items));
        let offset = self.builder.ins().ishl_imm_u(index, 3);
        self.builder.ins().iadd(items, offset)
    }

    // Failures and fuel.

    /// Go on, unless one of BAD is true: then the kernel ends with FAILURE,
    /// and in the runtime are NOTES, values and where they go.
    fn fail_if(&mut self, bad: &[Value], failure: u32, notes: &[(usize, Value)]) {
        let fail = self.new_block();
        self.builder.set_cold_block(fail);
        for bad in bad {
            let next = self.new_block();
            self.branch(*bad, fail, next);
            self.at(next);
        }
        let next = self.new_block();
        self.jump(next);

        self.at(fail);
        for (offset, note) in notes {
            self.store(*note, self.runtime, *offset);
        }
        let failure = self.builder.ins().iconst(I32, i64::from(failure));
        self.store(failure, self.runtime, offset_of!(Runtime, failure));
        self.jump(self.failed);
        self.at(next);
    }

    /// Count a round of a loop, or a call. Now and then the host is asked if
    /// it can go on, and paid.
    fn count_round(&mut self) {
        let rounds = self.load(I32, self.runtime, offset_of!(Runtime, rounds));
        let rounds = self.builder.ins().iadd_imm_s(rounds, 1);
        self.store(rounds, self.runtime, offset_of!(Runtime, rounds));
        let many = IntCC::UnsignedGreaterThanOrEqual;
        let many = self
            .builder
            .ins()
            .icmp_imm_u(many, rounds, i64::from(ROUNDS));
        let (pay, next) = (self.new_block(), self.new_block());
        self.builder.set_cold_block(pay);
        self.branch(many, pay, next);
        self.at(pay);
        self.ask(offset_of!(Runtime, pay), &[], None);
        self.jump(next);
        self.at(next);
    }

    // Calls.

    /// Call the function of the runtime at OFFSET with ARGS. It answers with
    /// an ANSWER.
    fn ask(&mut self, offset: usize, args: &[Value], answer: Option<ir::Type>) -> Inst {
        let mut values = vec![self.runtime];
        values.extend(args);
        let mut interface = ir::Signature::new(self.convention);
        for value in &values {
            let kind = self.builder.func.dfg.value_type(*value);
            interface.params.push(AbiParam::new(kind));
        }
        interface.returns.extend(answer.map(AbiParam::new));
        let function = self.load(I64, self.runtime, offset);
        self.call_address(function, interface, &values)
    }

    /// Call what is at ADDRESS, and go on if that did not fail.
    fn call_address(&mut self, address: Value, interface: ir::Signature, args: &[Value]) -> Inst {
        let interface = self.builder.import_signature(interface);
        let call = self.builder.ins().call_indirect(interface, address, args);
        let failure = self.load(I32, self.runtime, offset_of!(Runtime, failure));
        let next = self.new_block();
        self.branch(failure, self.failed, next);
        self.at(next);
        call
    }

    // Instructions.

    fn load(&mut self, kind: ir::Type, address: Value, offset: usize) -> Value {
        let flags = MemFlagsData::trusted();
        self.builder.ins().load(kind, flags, address, offset as i32)
    }

    fn store(&mut self, value: Value, address: Value, offset: usize) {
        let flags = MemFlagsData::trusted();
        self.builder
            .ins()
            .store(flags, value, address, offset as i32);
    }

    fn number(&mut self, n: f64) -> Value {
        self.builder.ins().f64const(n)
    }

    fn boolean(&mut self, truth: bool) -> Value {
        self.builder.ins().iconst(I8, i64::from(truth))
    }

    fn new_variable(&mut self, value: Value) -> Variable {
        let kind = self.builder.func.dfg.value_type(value);
        let variable = self.builder.declare_var(kind);
        self.builder.def_var(variable, value);
        variable
    }

    fn new_block(&mut self) -> Block {
        self.builder.create_block()
    }

    fn at(&mut self, block: Block) {
        self.builder.switch_to_block(block);
    }

    fn jump(&mut self, block: Block) {
        self.builder.ins().jump(block, &[]);
    }

    fn branch(&mut self, truth: Value, yes: Block, no: Block) {
        self.builder.ins().brif(truth, yes, &[], no, &[]);
    }
}
