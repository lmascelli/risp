use crate::{Env, EvalError, LispContext, LispExp, Parser, eval, setup_base_env};
use std::sync::Arc;

/// Create a standard environment and verify arithmetic and fiber suspension.
///
/// The diagnostic script binds nothing in the returned environment: its values
/// are local to a `let*`, and its test fiber is run to completion. Evaluation
/// failures propagate. A verification failure returns
/// [`EvalError::RuntimeMessage`] naming the check that failed and the value it
/// produced. Diagnostics are sent through [`LispContext::log_diagnostic`].
pub fn bootstrap_vm<T: LispContext>(ctx: &T) -> Result<Arc<Env<T>>, EvalError<T>> {
    let env = Env::new_root();

    setup_base_env(env.clone());

    // Local bindings only: setq of a new name would bind it in the root.
    // The first `resume' has to stop at the `yield' and hand its value back,
    // the second has to finish the fiber with the 200.
    let verification_script = r#"
        (let* ((math (- (+ 5 5) 2))
               (verify (fiber (yield 100) 200))
               (first (resume verify))
               (second (resume verify)))
          (list math first second (fiber-done-p verify)))
    "#;

    let ast = Parser::new(verification_script).next().map_err(|error| {
        EvalError::RuntimeMessage(format!(
            "VM Handshake: the verification script does not read: {error:?}"
        ))
    })?;

    ctx.log_diagnostic("VM Handshake: Initiating verification script...");

    let report = eval(&ast, env.clone(), ctx)?;
    let (values, _) = report.split_list();
    let checks = [
        ("arithmetic", LispExp::number(8.0)),
        ("first resume of the test fiber", LispExp::number(100.0)),
        ("second resume of the test fiber", LispExp::number(200.0)),
        ("completion of the test fiber", LispExp::t()),
    ];
    for (index, (check, expected)) in checks.iter().enumerate() {
        let got = values.get(index).cloned().unwrap_or_else(LispExp::nil);
        if &got != expected {
            let message =
                format!("VM Handshake CRITICAL: {check} gave {got:?}, expected {expected:?}");
            ctx.log_diagnostic(&message);
            return Err(EvalError::RuntimeMessage(message));
        }
    }

    ctx.log_diagnostic("VM Handshake: State verification successful. Core is stable.");
    Ok(env)
}
