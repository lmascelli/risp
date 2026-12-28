//! Inspect bindings and signatures in the variable, function, and macro namespaces.
use super::*;

const ALL_FUNCTIONS_DOC: &str = "(all-functions): Return the names of every function visible \
     from the current environment, as a sorted list of strings -- primitives and Lisp \
     definitions alike, since nothing calling them can tell the difference.\n\n\
     A name bound in an inner scope appears once, not twice: this is the set of names that \
     would resolve, not the set of bindings that exist.\n\n\
     Macros are *not* included; see `all-macros'. Keeping them apart is what lets a caller \
     treat a macro as syntax and a function as a call.\n\n\
     Example:\n\
     (all-functions) => (\"1+\" \"abs\" \"append\" ...)";

name_list!(primitive_all_functions, function_names);

const ALL_MACROS_DOC: &str = "(all-macros): Return the names of every macro visible from the \
     current environment, as a sorted list of strings.\n\n\
     Special forms are not macros and are not listed: `if' and `let' are built into the \
     evaluator and have no binding to enumerate.\n\n\
     Example:\n\
     (all-macros) => (\"defcommand\")";

name_list!(primitive_all_macros, macro_names);

const ALL_VARIABLES_DOC: &str = "(all-variables): Return the names of every variable visible \
     from the current environment, as a sorted list of strings.\n\n\
     Called inside a `let', its bindings are in the list too -- they are variables, and they \
     would resolve. What comes back describes the environment it was asked in.\n\n\
     Example:\n\
     (all-variables) => (\"case-fold-search\" \"frame-width\" ...)";

name_list!(primitive_all_variables, variable_names);

const BOUNDP_DOC: &str = "(boundp SYMBOL): Return t if SYMBOL has a value in the current \
     environment, nil otherwise.\n\n\
     The other half of `functionp', which asks the same thing of the function namespace. A \
     symbol can be bound in one and not the other, or in neither and still be documented -- \
     see `variable-doc'.\n\n\
     Worth asking before `symbol-value', which refuses a name that is bound to nothing rather \
     than inventing nil for it.\n\n\
     Example:\n\
     (boundp 'case-fold-search) => t\n\
     (boundp 'no-such-variable) => nil";

fn primitive_boundp<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    let LispExp::Symbol(name) = &args[0] else {
        return Err(EvalError::WrongArgumentType {
            expected: "Symbol".into(),
            got: args[0].clone(),
        });
    };
    Ok(LispExp::boolean(env.get_variable(name).is_some()))
}

const SYMBOL_VALUE_DOC: &str = "(symbol-value SYMBOL): Return what SYMBOL is bound to, without \
     evaluating anything else.\n\n\
     What a caller holding a *name* needs. Evaluating the symbol works when it was written down \
     in the source; it does not when the name arrived as data -- from `all-variables', from a \
     prompt, from a list being walked -- and this is the way to ask in that case.\n\n\
     Signals rather than answering nil when SYMBOL is bound to nothing, because nil is a value a \
     variable can legitimately have and the two must not read the same. Ask `boundp' first.\n\n\
     Example:\n\
     (symbol-value 'case-fold-search) => t\n\
     (mapcar 'symbol-value '(frame-width frame-height)) => (80 24)";

fn primitive_symbol_value<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    let LispExp::Symbol(name) = &args[0] else {
        return Err(EvalError::WrongArgumentType {
            expected: "Symbol".into(),
            got: args[0].clone(),
        });
    };
    env.get_variable(name)
        .ok_or_else(|| EvalError::UnboundVariable(name.to_string()))
}

const FBOUNDP_DOC: &str = "(fboundp SYMBOL): Return t if SYMBOL names something that can be \
     called: a function or a macro in the current environment, or one of the special forms, \
     such as `if' and `let', as in Emacs; nil otherwise.\n\n\
     `functionp' leaves out the macros and the special forms, and also takes a function \
     itself.\n\n\
     Example:\n\
     (fboundp 'car)              => t\n\
     (fboundp 'if)               => t\n\
     (fboundp 'no-such-function) => nil";

fn primitive_fboundp<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    let name = expect_symbol(&args[0])?;
    Ok(LispExp::boolean(
        env.function(name).is_some() || env.macro_binding(name).is_some() || is_special_form(name),
    ))
}

/// Whether NAME is one of the special forms the evaluator handles itself.
fn is_special_form(name: &str) -> bool {
    crate::eval::SPECIAL_FORMS.contains(&name)
}

const SPECIAL_FORM_P_DOC: &str = "(special-form-p OBJECT): Return t if OBJECT is a symbol naming \
     one of the special forms, such as `if' or `setq', and nil for anything else.\n\n\
     Example:\n\
     (special-form-p 'if)  => t\n\
     (special-form-p 'car) => nil";

fn primitive_special_form_p<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    Ok(LispExp::boolean(
        matches!(&args[0], LispExp::Symbol(name) if is_special_form(name)),
    ))
}

const MACROP_DOC: &str = "(macrop OBJECT): Return t if OBJECT is a symbol naming a macro in the \
     current environment, and nil for anything else.\n\n\
     Example:\n\
     (macrop 'push) => t\n\
     (macrop 'car)  => nil";

fn primitive_macrop<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    Ok(LispExp::boolean(
        matches!(&args[0], LispExp::Symbol(name) if env.macro_binding(name).is_some()),
    ))
}

const SYMBOL_FUNCTION_DOC: &str = "(symbol-function SYMBOL): Return the function SYMBOL names, \
     or nil if it names none.\n\n\
     A name `defalias' made returns the name it stands for. A macro is not a function, and \
     gives nil: see `macroexpand'.\n\n\
     Example:\n\
     (setq old (symbol-function 'greet))\n\
     (defun greet (who) (concat (funcall old who) \"!\"))";

fn primitive_symbol_function<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    let name = expect_symbol(&args[0])?;
    Ok(env.function(name).unwrap_or_else(LispExp::nil))
}

const FUNCTION_ARGLIST_DOC: &str = "(function-arglist SYMBOL): Return how the function bound to \
     SYMBOL is called, as a list of strings -- its required parameters, then \"&optional\" and \
     the optional ones, then \"&rest\" and the rest parameter -- exactly as they were written \
     in its parameter list.\n\n\
     A primitive is a Rust function and has no parameter list: its parameters are read from \
     the call its documentation begins with, `(NAME ARGS):', and are nil if it begins \
     otherwise.\n\n\
     Returns nil, and logs, for a name that is no function at all.\n\n\
     Example:\n\
     (defun greet (who &optional loudly) nil)\n\
     (function-arglist 'greet) => (\"who\" \"&optional\" \"loudly\")\n\
     (function-arglist 'nth)   => (\"N\" \"LIST\")";

/// The call a function's documentation begins with, `name ARGS` out of
/// `(name ARGS): ...`; empty when it does not begin with one.
pub(crate) fn documented_call(doc: &str) -> &str {
    let line = doc.lines().next().unwrap_or_default();
    line.strip_prefix('(')
        .and_then(|call| call.split_once("):"))
        .map_or("", |(call, _)| call)
}

/// The arguments in the call a primitive's documentation begins with.
fn documented_arguments(doc: &str) -> impl Iterator<Item = &str> {
    documented_call(doc).split_whitespace().skip(1)
}

fn primitive_function_arglist<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    if args.len() != 1 {
        let err = Err(EvalError::WrongNumberOfArguments {
            expected: 1,
            got: args.len(),
        });
        ctx.log_diagnostic(&format!("{err:?}"));
        return err;
    }
    let LispExp::Symbol(name) = &args[0] else {
        let err = Err(EvalError::WrongArgumentType {
            expected: "Symbol".into(),
            got: args[0].clone(),
        });
        ctx.log_diagnostic(&format!("{err:?}"));
        return err;
    };
    let documented = |doc: &str| {
        let arguments = documented_arguments(doc);
        LispExp::proper_list(
            arguments
                .map(|name| LispExp::string(name.to_string()))
                .collect(),
        )
    };
    let lambda = match resolve_function(name, &env) {
        Ok(LispExp::Lambda(lambda)) => lambda,
        Ok(LispExp::Primitive(primitive)) => return Ok(documented(&primitive.doc)),
        Ok(LispExp::Native(native)) => return Ok(documented(&native.doc)),
        Ok(_) => return Ok(nil!()),
        Err(_) => {
            ctx.log_diagnostic(&format!("{} names no function", name.as_str()));
            return Ok(nil!());
        }
    };
    let name = |param: &Arc<String>| LispExp::string(param.to_string());
    let mut parts: Vec<LispExp<T>> = lambda.params.iter().map(name).collect();
    if !lambda.optionals.is_empty() {
        parts.push(LispExp::string("&optional".to_string()));
        parts.extend(lambda.optionals.iter().map(name));
    }
    if let Some(rest) = &lambda.rest {
        parts.push(LispExp::string("&rest".to_string()));
        parts.push(name(rest));
    }
    Ok(LispExp::proper_list(parts))
}

const SET_DOC: &str = "(set SYMBOL VALUE): Give the variable SYMBOL the value VALUE and \
     return VALUE: what `setq' does, with the name evaluated. The nearest binding of SYMBOL \
     that the caller sees changes, as `symbol-value' reads it, or else a global one is made. \
     nil, t and keywords are constants and signal setting-constant.\n\n\
     Example:\n\
     (set (intern \"counter\") 1) => 1\n\
     (let ((x 1)) (set 'x 2) x)   => 2";

fn primitive_set<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let LispExp::Symbol(name) = &args[0] else {
        return Err(EvalError::WrongArgumentType {
            expected: "Symbol".into(),
            got: args[0].clone(),
        });
    };
    if crate::utils::is_reserved_binding_name(name) {
        return Err(EvalError::Signal {
            symbol: LispExp::symbol("setting-constant".into()),
            data: LispExp::proper_list(vec![args[0].clone()]),
        });
    }
    let value = args[1].clone();
    if let Err(unbound) = env.assign(name, value.clone()) {
        env.bind_root_variable(name.clone(), unbound);
    }
    Ok(value)
}

/// Register this module's primitives and Lisp docstrings.
pub(super) fn install<T: LispContext>(into: &Registry<T>) {
    into.function(
        "function-arglist",
        primitive_function_arglist,
        FUNCTION_ARGLIST_DOC,
    );
    into.function("boundp", primitive_boundp, BOUNDP_DOC);
    into.function("fboundp", primitive_fboundp, FBOUNDP_DOC);
    into.function(
        "special-form-p",
        primitive_special_form_p,
        SPECIAL_FORM_P_DOC,
    );
    into.function("macrop", primitive_macrop, MACROP_DOC);
    into.function(
        "symbol-function",
        primitive_symbol_function,
        SYMBOL_FUNCTION_DOC,
    );
    into.function("symbol-value", primitive_symbol_value, SYMBOL_VALUE_DOC);
    into.function("set", primitive_set, SET_DOC);
    into.function("all-functions", primitive_all_functions, ALL_FUNCTIONS_DOC);
    into.function("all-macros", primitive_all_macros, ALL_MACROS_DOC);
    into.function("all-variables", primitive_all_variables, ALL_VARIABLES_DOC);
}
