//! The macros written in Lisp, and what expanding and defining them relies on.
#[cfg(test)]
mod tests {
    use crate::{Env, EvalError, LispExp, Parser, eval, lisp_display, setup_base_env};
    use std::sync::Arc;

    fn base() -> Arc<Env<()>> {
        let env = Env::new_root();
        setup_base_env(env.clone());
        env
    }

    fn eval_in(source: &str, env: &Arc<Env<()>>) -> Result<LispExp<()>, EvalError<()>> {
        let form = Parser::new(&format!("(progn {source})")).next().unwrap();
        eval(&form, env.clone(), &())
    }

    /// What `source` evaluates to in a new environment, as text.
    fn shown(source: &str) -> String {
        match eval_in(source, &base()) {
            Ok(value) => lisp_display(&value),
            Err(error) => panic!("{source}: {error:?}"),
        }
    }

    #[test]
    fn push_and_pop_change_the_variable_and_not_the_list() {
        assert_eq!(
            shown("(setq l '(2 3)) (setq old l) (list (push 1 l) l old)"),
            "((1 2 3) (1 2 3) (2 3))"
        );
        assert_eq!(shown("(setq l '(1 2)) (list (pop l) l)"), "(1 (2))");
        assert_eq!(shown("(setq l nil) (list (pop l) l)"), "(nil nil)");
    }

    #[test]
    fn push_and_pop_reach_the_nearest_binding() {
        assert_eq!(
            shown("(setq l '(9)) (list (let ((l nil)) (push 1 l) l) l)"),
            "((1) (9))"
        );
    }

    #[test]
    fn incf_and_decf_return_the_new_number() {
        assert_eq!(
            shown("(setq n 1) (list (incf n) (incf n 5) (decf n) (decf n 2) n)"),
            "(2 7 6 4 4)"
        );
        // DELTA is evaluated, once.
        assert_eq!(
            shown("(setq n 1) (setq calls 0) (incf n (progn (incf calls) 10)) (list n calls)"),
            "(11 1)"
        );
    }

    #[test]
    fn a_place_that_is_not_a_variable_is_refused() {
        // When the macro is expanded, before anything is evaluated.
        let error = eval_in("(setq l '((1))) (push 0 (car l))", &base());
        let Err(EvalError::Signal { symbol, data }) = error else {
            panic!("{error:?}");
        };
        assert_eq!(lisp_display(&symbol), "wrong-type-argument");
        assert_eq!(lisp_display(&data), "(symbolp (car l))");
    }

    #[test]
    fn if_let_binds_in_order_and_stops_at_the_first_nil() {
        assert_eq!(
            shown("(if-let ((a 1) (b (+ a 1))) (list a b) 'no)"),
            "(1 2)"
        );
        assert_eq!(
            shown("(setq seen nil) (if-let ((a nil) (b (push 1 seen))) 'yes (list a b seen))"),
            "(nil nil nil)"
        );
        assert_eq!(shown("(if-let ((a nil)) 1 2 3)"), "3");
        assert_eq!(shown("(if-let ((a nil)) 1)"), "nil");
        assert_eq!(shown("(if-let () 'yes 'no)"), "yes");
    }

    #[test]
    fn when_let_evaluates_its_body_or_nothing() {
        assert_eq!(shown("(when-let ((a 1) (b 2)) (setq c a) (+ c b))"), "3");
        assert_eq!(
            shown("(setq ran nil) (when-let ((a nil)) (setq ran t)) ran"),
            "nil"
        );
    }

    #[test]
    fn a_malformed_let_binding_is_named_in_the_error() {
        for source in [
            "(if-let (a 1) 1 2)",
            "(when-let ((a)) 1)",
            "(if-let ((a 1 2)) 1)",
        ] {
            let Err(EvalError::Signal { symbol, data }) = eval_in(source, &base()) else {
                panic!("{source} should signal");
            };
            assert_eq!(symbol, LispExp::symbol("error".into()));
            assert!(
                lisp_display(&data).contains("Not a (SYMBOL VALUE) binding"),
                "{source}: {data:?}"
            );
        }
    }

    #[test]
    fn ignore_errors_gives_nil_for_an_error_and_lets_a_throw_through() {
        assert_eq!(shown("(ignore-errors 1 2)"), "2");
        assert_eq!(shown("(ignore-errors (car 5))"), "nil");
        assert_eq!(shown("(ignore-errors (error \"no\"))"), "nil");
        assert_eq!(shown("(catch 'k (ignore-errors (throw 'k 7)))"), "7");
    }

    #[test]
    fn the_macros_do_not_depend_on_what_the_program_redefines() {
        assert_eq!(
            shown(
                "(defun reverse (l) 'mine) (defun list (&rest l) 'mine) (defun cons (a b) 'mine)
                 (if-let ((a 1) (b 2)) (+ a b))"
            ),
            "3"
        );
    }

    /// The macros would keep their environment alive for good if they closed
    /// over it.
    #[test]
    fn an_environment_that_is_dropped_is_released() {
        let env = base();
        let watched = Arc::downgrade(&env);
        eval_in("(setq l nil) (push 1 l) (if-let ((a l)) a)", &env).unwrap();
        drop(env);
        assert!(watched.upgrade().is_none(), "the base macros keep it alive");
    }

    #[test]
    fn macroexpand_goes_on_until_the_result_is_no_macro_call() {
        assert_eq!(shown("(macroexpand '(push x l))"), "(setq l (cons x l))");
        // when-let gives an if-let, which is expanded too; the push inside
        // is not at the front of the form, and stays.
        assert_eq!(
            shown("(macroexpand '(when-let ((a 1)) (push a l)))"),
            "(let* ((a (and t 1))) (if a (progn (push a l))))"
        );
    }

    #[test]
    fn macroexpand_leaves_anything_else_alone_and_evaluates_nothing() {
        assert_eq!(shown("(macroexpand '(car x))"), "(car x)");
        assert_eq!(
            shown("(macroexpand '((lambda (x) x) 1))"),
            "((lambda (x) x) 1)"
        );
        assert_eq!(shown("(macroexpand 'x)"), "x");
        assert_eq!(shown("(macroexpand 5)"), "5");
        assert_eq!(
            shown("(setq n 0) (defmacro m (x) x) (macroexpand '(m (incf n))) n"),
            "0"
        );
    }

    #[test]
    fn a_macro_expands_the_same_when_expansions_are_shown_and_when_they_run() {
        assert_eq!(
            shown("(setq l nil) (eval (macroexpand '(push 1 l))) (push 2 l) l"),
            "(2 1)"
        );
    }

    #[test]
    fn unknown_parameter_markers_are_refused() {
        for (source, marker) in [
            ("(lambda (&key a) a)", "&key"),
            ("(defun f (a &body b) a)", "&body"),
            ("(defmacro m (&whole w) w)", "&whole"),
        ] {
            assert_eq!(
                eval_in(source, &base()),
                Err(EvalError::DefunInvalidParameterName(marker.into())),
                "{source}"
            );
        }
        assert_eq!(
            shown("(defun f (a &optional b &rest c) (list a b c)) (f 1 2 3)"),
            "(1 2 (3))"
        );
    }
}
