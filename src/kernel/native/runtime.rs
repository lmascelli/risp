//! What the machine code of the kernels runs on: the memory of a call, the
//! functions it calls back, the code itself and the way into it.
//!
//! This is the only file of the kernels with unsafe code. The machine code
//! knows the layout of [`Runtime`] and of [`Buffer`], which `lower.rs` takes
//! from here with `offset_of!`, and nothing else of Rust. It is sound because:
//!
//! - all of it was written by `lower.rs`, for this processor, and that checks
//!   the type of every value and the index of every element;
//! - a [`Buffer`] does not move while the code can point to it: that is until
//!   the kernel it belongs to returns, or the whole call ends;
//! - no panic goes through the code, which cannot be unwound: the functions it
//!   calls stop it there, and the call ends with an error.
use crate::base::{
    Rounding, arithmetic_error, charge, filled, modulo, out_of_range, power, round_number,
};
use crate::eval::{EvalDepthGuard, stack_limit};
use crate::kernel::{Signature, Type};
use crate::{EvalError, LispContext, LispExp};
use cranelift_codegen::isa::OwnedTargetIsa;
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{Module, ModuleError, default_libcall_names};
use std::mem::{ManuallyDrop, take, transmute};
use std::panic::{AssertUnwindSafe, catch_unwind};

/// After how many rounds of loops, and calls, the code pays for them.
pub(super) const ROUNDS: u32 = 1024;

/// How many of them a unit of fuel buys, how many elements it copies and how
/// many bytes of text it reads: about what takes the time that a unit of
/// evaluation does.
const ROUNDS_PER_UNIT: usize = 16;
const COPIES_PER_UNIT: usize = 64;
const BYTES_PER_UNIT: usize = 16;

/// The values of [`Runtime::failure`]: why the code stopped, or 0.
pub(super) const FAIL_HOST: u32 = 1;
pub(super) const FAIL_DIVISION: u32 = 2;
pub(super) const FAIL_ROOT: u32 = 3;
pub(super) const FAIL_INDEX: u32 = 4;
pub(super) const FAIL_STACK: u32 = 5;

/// A vector of numbers as the code sees it: a `Vec`, in its three parts.
#[repr(C)]
pub(super) struct Buffer {
    pub(super) items: *mut f64,
    pub(super) len: usize,
    capacity: usize,
}

impl From<Vec<f64>> for Buffer {
    fn from(items: Vec<f64>) -> Self {
        let mut items = ManuallyDrop::new(items);
        Self {
            items: items.as_mut_ptr(),
            len: items.len(),
            capacity: items.capacity(),
        }
    }
}

impl Default for Buffer {
    fn default() -> Self {
        Vec::new().into()
    }
}

impl Buffer {
    /// The vector, which leaves an empty one in its place.
    fn take(&mut self) -> Vec<f64> {
        let taken = ManuallyDrop::new(take(self));
        // SAFETY: they are the parts of a `Vec`, and this was its only owner.
        // The code writes over the numbers, and exchanges whole buffers.
        unsafe { Vec::from_raw_parts(taken.items, taken.len, taken.capacity) }
    }

    fn numbers(&self) -> &[f64] {
        // SAFETY: as above: LEN numbers are at ITEMS.
        unsafe { std::slice::from_raw_parts(self.items, self.len) }
    }

    fn to_lisp<T: LispContext>(&self) -> LispExp<T> {
        LispExp::vec(
            self.numbers()
                .iter()
                .copied()
                .map(LispExp::number)
                .collect(),
        )
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        drop(self.take());
    }
}

/// What the code has [`Runtime::compute`] do, because no instruction does it,
/// or none that rounds and fails as the primitive.
#[repr(u64)]
#[derive(Clone, Copy)]
pub(super) enum Operation {
    Modulo,
    Power,
    Floor,
    Ceiling,
    Truncate,
    Round,
    FloorOfQuotient,
    CeilingOfQuotient,
    TruncateOfQuotient,
    RoundOfQuotient,
}

impl Operation {
    fn compute<T: LispContext>(self, a: f64, b: f64) -> Result<f64, EvalError<T>> {
        match self {
            Self::Modulo => modulo(a, b),
            Self::Power => power(a, b),
            Self::Floor => round_number(a, None, Rounding::Floor),
            Self::Ceiling => round_number(a, None, Rounding::Ceiling),
            Self::Truncate => round_number(a, None, Rounding::Truncate),
            Self::Round => round_number(a, None, Rounding::Round),
            Self::FloorOfQuotient => round_number(a, Some(b), Rounding::Floor),
            Self::CeilingOfQuotient => round_number(a, Some(b), Rounding::Ceiling),
            Self::TruncateOfQuotient => round_number(a, Some(b), Rounding::Truncate),
            Self::RoundOfQuotient => round_number(a, Some(b), Rounding::Round),
        }
    }
}

/// What the code sees of a call.
///
/// A function that fails sets `failure`, as a kernel does, and answers with
/// nothing of use: whoever called it looks there.
#[repr(C)]
pub(super) struct Runtime {
    /// Rounds and calls that are not paid.
    pub(super) rounds: u32,
    pub(super) failure: u32,
    /// The lowest stack pointer with which a kernel may begin.
    pub(super) stack_limit: usize,
    /// The address of each kernel of the unit.
    pub(super) table: *const *const u8,
    /// With `FAIL_INDEX`, the vector and the index that is not in it.
    pub(super) fail_vector: *const Buffer,
    pub(super) fail_index: f64,
    /// Pay for the rounds.
    pub(super) pay: unsafe extern "C" fn(*mut Self),
    /// The places for so many vectors, for a kernel that begins.
    pub(super) enter: unsafe extern "C" fn(*mut Self, u64) -> *mut Buffer,
    /// The kernel that got its places last has ended.
    pub(super) leave: unsafe extern "C" fn(*mut Self),
    /// `make-vector`, into a place.
    pub(super) fill: unsafe extern "C" fn(*mut Self, *mut Buffer, f64, f64),
    /// Into a place, the vector that is in another.
    pub(super) copy: unsafe extern "C" fn(*mut Self, *mut Buffer, *const Buffer),
    /// `string-to-vector`, into a place.
    pub(super) codes: unsafe extern "C" fn(*mut Self, *mut Buffer, *const String),
    /// `length` of a string.
    pub(super) chars: unsafe extern "C" fn(*mut Self, *const String) -> f64,
    pub(super) compute: unsafe extern "C" fn(*mut Self, Operation, f64, f64) -> f64,
}

/// A call from Lisp that is running.
#[repr(C)]
struct Call<'a, T: LispContext> {
    /// First: the address of the one is the address of the other.
    runtime: Runtime,
    ctx: &'a T,
    /// What `FAIL_HOST` stands for.
    error: Option<EvalError<T>>,
    /// The places of the kernels, the outermost first: `depth` are running,
    /// and the others keep their memory for the next. Not boxes: to move a
    /// `Box` is to end the pointers into it, and the code holds one.
    frames: Vec<Vec<Buffer>>,
    depth: usize,
}

impl<T: LispContext> Call<'_, T> {
    fn charge(&self, units: usize) -> Result<(), EvalError<T>> {
        if units == 0 {
            return Ok(());
        }
        charge(self.ctx, units)
    }

    fn pay_rounds(&mut self) -> Result<(), EvalError<T>> {
        let rounds = take(&mut self.runtime.rounds) as usize;
        self.charge(rounds / ROUNDS_PER_UNIT)
    }

    /// Put NUMBERS, which are COUNT, in PLACE.
    ///
    /// Those that find no memory there cost a unit each, as in `make-vector`:
    /// without that, a recursion that copies would have it almost for free.
    fn put(
        &self,
        place: &mut Buffer,
        count: usize,
        numbers: impl Iterator<Item = f64>,
    ) -> Result<(), EvalError<T>> {
        let new = count.saturating_sub(place.capacity);
        self.charge(new + count / COPIES_PER_UNIT)?;
        let mut items = place.take();
        items.clear();
        items.reserve_exact(count);
        items.extend(numbers);
        *place = items.into();
        Ok(())
    }

    fn count_chars(&self, text: &str) -> Result<usize, EvalError<T>> {
        self.charge(text.len() / BYTES_PER_UNIT)?;
        Ok(text.chars().count())
    }
}

/// What every function of [`Runtime`] does: WORK, for the call of the code
/// that called it. When it fails, the call is stopped.
///
/// # Safety
///
/// RUNTIME must be the pointer that the code was given, by a call with the
/// same `T` that is still running.
unsafe fn help<T: LispContext, R: Default>(
    runtime: *mut Runtime,
    work: impl FnOnce(&mut Call<'_, T>) -> Result<R, EvalError<T>>,
) -> R {
    // SAFETY: it was made from a pointer to the whole call, which nobody else
    // uses before the code returns.
    let call = unsafe { &mut *runtime.cast::<Call<'_, T>>() };
    // A panic that unwound into the code would abort the process.
    let error = match catch_unwind(AssertUnwindSafe(|| work(call))) {
        Ok(Ok(answer)) => return answer,
        Ok(Err(error)) => error,
        Err(_) => EvalError::RuntimeMessage("risp panicked while a kernel was calling it".into()),
    };
    call.error = Some(error);
    call.runtime.failure = FAIL_HOST;
    R::default()
}

// The code calls each of these with the pointer it was given. A place is one
// that `enter` answered with, or one that the caller of the kernel named; and
// a string is an argument of the call. They all last until the code returns.

unsafe extern "C" fn pay<T: LispContext>(runtime: *mut Runtime) {
    // SAFETY: this is the code calling.
    unsafe { help::<T, _>(runtime, |call| call.pay_rounds()) }
}

unsafe extern "C" fn enter<T: LispContext>(runtime: *mut Runtime, count: u64) -> *mut Buffer {
    let work = |call: &mut Call<'_, T>| {
        if call.depth == call.frames.len() {
            call.frames.push(Vec::new());
        }
        let places = &mut call.frames[call.depth];
        let count = places.len().max(count as usize);
        places.resize_with(count, Buffer::default);
        call.depth += 1;
        Ok(places.as_mut_ptr())
    };
    // SAFETY: this is the code calling.
    unsafe { help(runtime, work) }
}

unsafe extern "C" fn leave<T: LispContext>(runtime: *mut Runtime) {
    let work = |call: &mut Call<'_, T>| {
        call.depth -= 1;
        Ok(())
    };
    // SAFETY: this is the code calling.
    unsafe { help(runtime, work) }
}

unsafe extern "C" fn fill<T: LispContext>(
    runtime: *mut Runtime,
    place: *mut Buffer,
    count: f64,
    init: f64,
) {
    let work = |call: &mut Call<'_, T>| {
        // SAFETY: the place is one of the call.
        let place = unsafe { &mut *place };
        *place = filled(count, init, place.take(), call.ctx)?.into();
        Ok(())
    };
    // SAFETY: this is the code calling.
    unsafe { help(runtime, work) }
}

unsafe extern "C" fn copy<T: LispContext>(
    runtime: *mut Runtime,
    place: *mut Buffer,
    from: *const Buffer,
) {
    // `(setq v (f v))` names as the place for the result what F has to read.
    if std::ptr::eq(place, from) {
        return;
    }
    let work = |call: &mut Call<'_, T>| {
        // SAFETY: both are places of the call, and not the same.
        let (place, numbers) = unsafe { (&mut *place, (*from).numbers()) };
        call.put(place, numbers.len(), numbers.iter().copied())
    };
    // SAFETY: this is the code calling.
    unsafe { help(runtime, work) }
}

unsafe extern "C" fn codes<T: LispContext>(
    runtime: *mut Runtime,
    place: *mut Buffer,
    text: *const String,
) {
    let work = |call: &mut Call<'_, T>| {
        // SAFETY: a place and a string of the call.
        let (place, text) = unsafe { (&mut *place, &*text) };
        let count = call.count_chars(text)?;
        call.put(place, count, text.chars().map(|c| f64::from(u32::from(c))))
    };
    // SAFETY: this is the code calling.
    unsafe { help(runtime, work) }
}

unsafe extern "C" fn chars<T: LispContext>(runtime: *mut Runtime, text: *const String) -> f64 {
    let work = |call: &mut Call<'_, T>| {
        // SAFETY: the string is one of the call.
        let text = unsafe { &*text };
        Ok(call.count_chars(text)? as f64)
    };
    // SAFETY: this is the code calling.
    unsafe { help(runtime, work) }
}

unsafe extern "C" fn compute<T: LispContext>(
    runtime: *mut Runtime,
    operation: Operation,
    a: f64,
    b: f64,
) -> f64 {
    // SAFETY: this is the code calling.
    unsafe { help::<T, _>(runtime, |_| operation.compute(a, b)) }
}

/// The arguments of a call, for the way in: a word each.
struct Arguments {
    /// The word of a vector is the address of one of `vectors`, and that of a
    /// string is the address of the one that Lisp gave.
    words: Vec<u64>,
    vectors: Vec<Buffer>,
}

impl Arguments {
    /// ARGS, or `None` if they are not of KINDS.
    fn new<T: LispContext>(args: &[LispExp<T>], kinds: &[Type]) -> Option<Self> {
        if args.len() != kinds.len() {
            return None;
        }
        let vectors = kinds.iter().filter(|kind| **kind == Type::Vector);
        // Room for all of them now: none can move after.
        let mut vectors = Vec::with_capacity(vectors.count());
        let mut words = Vec::with_capacity(args.len());
        for (kind, arg) in kinds.iter().zip(args) {
            words.push(match (kind, arg) {
                (Type::Number, LispExp::Number(number)) => number.to_bits(),
                (Type::Boolean, LispExp::Symbol(name)) if name.as_str() == "t" => 1,
                (Type::Boolean, value) if value.is_nil() => 0,
                (Type::Vector, LispExp::Vector(items)) => {
                    let mut numbers = Vec::with_capacity(items.len());
                    for item in items.iter() {
                        let LispExp::Number(number) = item else {
                            return None;
                        };
                        numbers.push(*number);
                    }
                    vectors.push(Buffer::from(numbers));
                    address(&vectors[vectors.len() - 1])
                }
                (Type::String, LispExp::String(text)) => address::<String>(text),
                _ => return None,
            });
        }
        Some(Self { words, vectors })
    }
}

fn address<A>(of: &A) -> u64 {
    std::ptr::from_ref(of).expose_provenance() as u64
}

/// How a call to the machine code ends.
pub(super) enum Outcome<T: LispContext> {
    Done(Result<LispExp<T>, EvalError<T>>),
    /// It did not begin: the arguments are not those that the kernel declares,
    /// or there is no stack left.
    NotRun,
    /// The stack ended inside. What was done is lost, and had no effects.
    NoStack,
}

/// The way in that `lower.rs` writes: it takes the arguments, a word each, and
/// where to put the result, which is a word too, or a vector.
type Enter = unsafe extern "C" fn(*mut Runtime, *const u64, *mut u64);

/// The machine code of a unit, where it can run.
pub(super) struct Code {
    module: ManuallyDrop<JITModule>,
    /// The address of each kernel, the one that Lisp calls first, and then
    /// that of the way in.
    table: Vec<*const u8>,
    /// Of the kernel that Lisp calls.
    signature: Signature,
}

// SAFETY: once loaded it is only read, and run. The last owner frees it.
unsafe impl Send for Code {}
unsafe impl Sync for Code {}

impl Drop for Code {
    fn drop(&mut self) {
        // SAFETY: the module is not used again, and nobody is running the
        // code: who does holds it.
        unsafe { ManuallyDrop::take(&mut self.module).free_memory() }
    }
}

impl Code {
    /// Load PARTS, which `lower.rs` made for ISA: the kernels of a unit, the
    /// first with SIGNATURE, and the way in.
    ///
    /// The error is what went wrong, as when the system does not let a process
    /// make memory executable.
    pub(super) fn load(
        isa: &OwnedTargetIsa,
        parts: &[Vec<u8>],
        signature: Signature,
    ) -> Result<Self, String> {
        let builder = JITBuilder::with_isa(isa.clone(), default_libcall_names());
        // Made first: a module that is only dropped keeps its memory for ever.
        let mut code = Self {
            module: ManuallyDrop::new(JITModule::new(builder)),
            table: Vec::with_capacity(parts.len()),
            signature,
        };
        code.define(parts).map_err(|error| error.to_string())?;
        Ok(code)
    }

    fn define(&mut self, parts: &[Vec<u8>]) -> Result<(), Box<ModuleError>> {
        // The module does not look at it: the bytes are already code.
        let signature = self.module.make_signature();
        let mut ids = Vec::with_capacity(parts.len());
        for part in parts {
            let id = self.module.declare_anonymous_function(&signature)?;
            self.module.define_function_bytes(id, 16, part, &[])?;
            ids.push(id);
        }
        self.module.finalize_definitions()?;
        for id in ids {
            self.table.push(self.module.get_finalized_function(id));
        }
        Ok(())
    }

    /// Call the first kernel with ARGS.
    pub(super) fn call<T: LispContext>(&self, args: &[LispExp<T>], ctx: &T) -> Outcome<T> {
        let Some(args) = Arguments::new(args, &self.signature.params) else {
            return Outcome::NotRun;
        };
        // As for any other step of evaluation; and the stack that the code can
        // use is counted from the outermost one.
        let Ok(_depth) = EvalDepthGuard::enter(ctx) else {
            return Outcome::NotRun;
        };
        match self.run(&args, ctx) {
            Ok(Some(result)) => Outcome::Done(Ok(result)),
            Ok(None) => Outcome::NoStack,
            Err(error) => Outcome::Done(Err(error)),
        }
    }

    /// Run with ARGS, which are those of the signature. `None`: no more stack.
    fn run<T: LispContext>(
        &self,
        args: &Arguments,
        ctx: &T,
    ) -> Result<Option<LispExp<T>>, EvalError<T>> {
        let mut call = Call {
            runtime: Runtime {
                rounds: 0,
                failure: 0,
                stack_limit: stack_limit(),
                table: self.table.as_ptr(),
                fail_vector: std::ptr::null(),
                fail_index: 0.0,
                pay: pay::<T>,
                enter: enter::<T>,
                leave: leave::<T>,
                fill: fill::<T>,
                copy: copy::<T>,
                codes: codes::<T>,
                chars: chars::<T>,
                compute: compute::<T>,
            },
            ctx,
            error: None,
            frames: Vec::new(),
            depth: 0,
        };
        let copied: usize = args.vectors.iter().map(|vector| vector.len).sum();
        call.charge(copied / COPIES_PER_UNIT)?;

        let mut word = 0_u64;
        let mut vector = Buffer::default();
        let result = match self.signature.result {
            Type::Vector => (&raw mut vector).cast(),
            _ => &raw mut word,
        };
        // SAFETY: the last address is that of the way in, for the signature
        // that ARGS were made for. ARGS and VECTOR outlive the code, and CALL
        // is not used before it returns.
        unsafe {
            let enter = transmute::<*const u8, Enter>(self.table[self.table.len() - 1]);
            enter((&raw mut call).cast(), args.words.as_ptr(), result);
        }

        if let Some(error) = call.error.take() {
            return Err(error);
        }
        if call.runtime.failure == FAIL_STACK {
            return Ok(None);
        }
        call.pay_rounds()?;
        match call.runtime.failure {
            FAIL_DIVISION => return Err(arithmetic_error("division by zero")),
            FAIL_ROOT => return Err(arithmetic_error("square root of a negative number")),
            FAIL_INDEX => {
                // SAFETY: the code left the address of an argument or of a
                // place, and neither was touched since.
                let vector = unsafe { &*call.runtime.fail_vector };
                let index = LispExp::number(call.runtime.fail_index);
                return Err(out_of_range(vec![vector.to_lisp(), index]));
            }
            _ => {}
        }
        Ok(Some(match self.signature.result {
            Type::Number => LispExp::number(f64::from_bits(word)),
            Type::Boolean => LispExp::boolean(word != 0),
            Type::Vector => {
                // As much as `make-vector` for one as long.
                call.charge(vector.len)?;
                vector.to_lisp()
            }
            Type::String => unreachable!("`lower.rs` refuses the kernels that return a string"),
        }))
    }
}
