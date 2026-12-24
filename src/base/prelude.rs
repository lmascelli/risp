//! The macros of the base environment, written in Lisp in `prelude.lisp`.
use super::*;
use crate::ParserError;

const PRELUDE: &str = include_str!("prelude.lisp");

/// The functions the macros call while they expand.
const USED: [&str; 11] = [
    "=", "car", "cdr", "cons", "consp", "error", "length", "list", "reverse", "signal", "symbolp",
];

/// Bind the prelude's macros in `env`.
///
/// Nothing is evaluated, so no context is needed: each definition is read
/// and bound as `defmacro` would bind it.
///
/// The macros close over a scope of their own, holding only the functions
/// they call. Closing over `env`, which holds them, would make a cycle and
/// keep every environment alive for good; and a program that redefines
/// `reverse` for itself does not change what `if-let` means.
pub(super) fn install<T: LispContext>(env: &Arc<Env<T>>) {
    let scope = Env::new_root();
    for name in USED {
        if let Some(function) = env.get_function(name) {
            scope.set_function(name.into(), function);
        }
    }
    let mut parser = Parser::new(PRELUDE);
    loop {
        let form = match parser.next::<T>() {
            Ok(LispExp::Form(form)) => form,
            Err(ParserError::VoidExp) => return,
            other => unreachable!("the prelude holds only definitions: {other:?}"),
        };
        match form.first() {
            Some(LispExp::Symbol(head)) if head.as_str() == "defmacro" && form.len() > 3 => {
                let (name, definition) = parse_definition(&form[1..], &scope)
                    .expect("the prelude's definitions are well formed");
                env.bind_macro(name.clone(), LispExp::lambda(definition));
            }
            _ => unreachable!("the prelude defines macros and nothing else: {form:?}"),
        }
    }
}
