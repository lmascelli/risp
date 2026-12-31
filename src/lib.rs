//! An embeddable Lisp interpreter with lexical closures, native primitives,
//! cooperative fibers, and optional execution metering.
//!
//! Implement [`LispContext`] for host services, create an [`Env`], install the
//! standard functions with [`setup_base_env`], then read forms with [`Parser`]
//! and evaluate them with [`eval`]. Variables, functions, and macros have
//! separate namespaces. Syntax forms and runtime data lists are distinct;
//! use [`LispExp::proper_list`] when returning lists from native functions.
//!
//! # Example
//!
//! ```
//! use risp::{Env, LispContext, LispExp, Parser, eval, setup_base_env};
//!
//! #[derive(Clone, Debug, PartialEq)]
//! struct Host;
//! impl LispContext for Host {}
//!
//! let env = Env::new_root();
//! setup_base_env(env.clone());
//! let form = Parser::new("(+ 20 22)").next::<Host>().unwrap();
//! assert_eq!(eval(&form, env, &Host).unwrap(), LispExp::number(42.0));
//! ```
//!
//! Register native functions with [`native::Registry`], or with
//! [`Env::set_function`] and [`LispExp::primitive`]; both [`native::Registry`]
//! and [`LispPrimitive`] include a complete example. Functions written in C come
//! from shared libraries, which a host loads, or lets Lisp load, through
//! [`module`]. Use [`call_callable`] to invoke callbacks from Rust with already
//! evaluated arguments. [`bootstrap_vm`] also runs a diagnostic script, whose
//! bindings stay local to it; the example above initializes an environment
//! without that script.
//!
//! The default context does not meter execution. To bound charged work, connect
//! [`FuelMeter::consume`] to [`LispContext::consume_fuel`], keep a
//! [`FuelMeter::begin`] guard alive during evaluation, and arm spawned threads
//! in [`LispContext::begin_thread_evaluation`]. Native functions must charge
//! their own potentially expensive work. Fuel does not impose a wall-clock timeout.
//!
//! Non-tail nesting is bounded by native stack rather than fuel: a step that
//! would start beyond [`LispContext::eval_stack_budget`] fails with
//! [`EvalError::EvalDepthExceeded`].
//!
//! # Features
//!
//! - `native-kernels`: compile to machine code the functions of `defkernel`,
//!   which declare the types of their parameters and only compute. Results and
//!   errors are the same as without it, when they are interpreted. A host can
//!   keep the code between runs, with [`LispContext::save_kernel`].
//! - `mimalloc`: make mimalloc the allocator of the whole program, in place of
//!   the system's own. A program has only one: leave this off in one that
//!   declares its own. The build needs a C compiler.
//!
//! Without these two Risp has no dependencies.
mod context;
mod environment;
mod error;
mod eval;
mod expansions;
mod fuel;
mod hash_table;
mod json;
mod kernel;
mod lispexp;
pub mod module;
mod parser;
mod prepared;
mod printer;
mod source_map;
mod store;
mod types;
mod utils;

pub use context::LispContext;
pub use environment::{Env, VARIABLE_DOCUMENTATION};
pub use error::EvalError;
pub use eval::{eval, resume_frames};
use eval::{expand_macro, parse_definition};
pub use fuel::measure;
pub use fuel::{DEFAULT_FUEL, FuelMeter, FuelScope, set_remaining};
use hash_table::SharedHashTable;
pub use json::{JsonError, parse_json, write_json};
pub use lispexp::LispExp;
pub use parser::{Parser, ParserError, form_to_data};
pub use printer::{Unreadable, write_readable};
pub use source_map::{Location, SourceMap};
use types::{
    ConsCell, ConsIter, FiberState, LispMap, LispVec, SharedAtom, SharedFiber, SharedThreadHandle,
};
pub use types::{FiberStatus, Frame, Lambda, LispNative, LispPrimitive, Native, Primitive};
pub use utils::{arity_between, exact_arity, some_arguments};
use utils::{
    bind_lambda_args, condition_matches, data_to_form, error_data, error_symbol, is_container,
    parse_lambda_params, push_binding, take_container,
};

mod base;
mod handshake;
pub use base::{call_callable, lisp_display, setup_base_env};
pub use handshake::bootstrap_vm;

/// What the base primitives are written with, for a host's own: the
/// registry, and the checks and fuel charges of their arguments. The arity
/// checks are [`exact_arity`], [`arity_between`] and [`some_arguments`].
pub mod native {
    pub use crate::base::{
        Registry, charge, expect_integer, expect_list, expect_list_or_vector, expect_number,
        expect_string,
    };
}

/// With the feature `mimalloc`, where the memory of the whole program comes
/// from. The tests that count allocations have an allocator of their own.
#[cfg(all(feature = "mimalloc", not(all(test, feature = "perf-alloc"))))]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[cfg(test)]
use parser::Token;
#[cfg(test)]
mod tests;

/// Plain-text index of the base functions and evaluator special forms.
///
/// Embedders may write this page to their own documentation directory.
/// The text belongs to this version of Risp; no interpreter is initialized
/// and no filesystem writes occur when this constant is used.
pub const BASE_FUNCTION_INDEX: &str = include_str!("../man/risp-base-index.txt");
