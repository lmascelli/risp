//! Expansions kept by call sites, when the host asks for it.
#[cfg(test)]
mod tests {
    use crate::expansions::kept_here;
    use crate::{Env, LispContext, Parser, eval, lisp_display, setup_base_env};
    use std::sync::Arc;

    #[derive(Clone, Debug, PartialEq)]
    struct Cached;

    impl LispContext for Cached {
        fn cache_macro_expansions(&self) -> bool {
            true
        }
    }

    /// Each form in `source`, in one fresh environment; the last value, printed.
    fn run<T: LispContext>(ctx: &T, source: &str) -> String {
        let env = Env::<T>::new_root();
        setup_base_env(env.clone());
        run_in(&env, ctx, source)
    }

    fn run_in<T: LispContext>(env: &Arc<Env<T>>, ctx: &T, source: &str) -> String {
        let mut parser = Parser::new(source);
        let mut last = String::new();
        while let Ok(form) = parser.next::<T>() {
            last = match eval(&form, env.clone(), ctx) {
                Ok(value) => lisp_display(&value),
                Err(error) => format!("error: {error:?}"),
            };
        }
        last
    }

    const COUNTED: &str = "(setq expanded 0)
         (defmacro counted (x) (setq expanded (+ expanded 1)) `(+ ,x 1))
         (defun f (n) (counted n))";

    #[test]
    fn a_call_site_expands_once_when_the_host_caches() {
        let program = format!("{COUNTED} (list (f 1) (f 2) (f 3) expanded)");
        assert_eq!(run(&Cached, &program), "(2 3 4 1)");
    }

    #[test]
    fn without_the_cache_every_evaluation_expands() {
        let program = format!("{COUNTED} (list (f 1) (f 2) (f 3) expanded)");
        assert_eq!(run(&(), &program), "(2 3 4 3)");
    }

    #[test]
    fn a_redefined_macro_is_expanded_again() {
        let program = "(defmacro m () 1)
             (defun g () (m))
             (setq before (g))
             (defmacro m () 2)
             (list before (g))";
        assert_eq!(run(&Cached, program), "(1 2)");
    }

    #[test]
    fn a_form_built_at_run_time_is_a_new_call_site() {
        let program = format!("{COUNTED} (dotimes (i 3) (eval (list 'counted i))) expanded");
        assert_eq!(run(&Cached, &program), "3");
    }

    #[test]
    fn macro_calls_inside_a_kept_expansion_are_kept_too() {
        let program = "(setq inner-count 0)
             (defmacro inner (x) (setq inner-count (+ inner-count 1)) x)
             (defmacro outer (x) `(inner ,x))
             (defun h () (outer 5))
             (list (h) (h) (h) inner-count)";
        assert_eq!(run(&Cached, program), "(5 5 5 1)");
    }

    #[test]
    fn an_expansion_that_fails_is_not_kept() {
        let program = "(setq tries 0)
             (defmacro fragile ()
               (setq tries (+ tries 1))
               (if (< tries 2) (car 1) 7))
             (defun k () (fragile))
             (k)
             (list (k) (k) tries)";
        assert_eq!(run(&Cached, program), "(7 7 2)");
    }

    #[test]
    fn a_host_that_does_not_cache_keeps_nothing() {
        let program = format!("{COUNTED} (list (f 1) (f 2))");
        assert_eq!(run(&(), &program), "(2 3)");
        assert_eq!(kept_here(), 0);
    }

    #[test]
    fn the_expansions_of_dropped_forms_are_swept_out() {
        let program = format!("{COUNTED} (dotimes (i 1000) (eval (list 'counted i))) expanded");
        assert_eq!(run(&Cached, &program), "1000");
        // One entry per call site, each dropped after its eval: the table
        // sweeps them whenever it reaches its threshold.
        assert!(kept_here() <= 64, "{} entries kept", kept_here());
    }

    #[test]
    fn each_thread_expands_a_call_site_once() {
        let env = Env::<Cached>::new_root();
        setup_base_env(env.clone());
        run_in(&env, &Cached, COUNTED);
        assert_eq!(
            run_in(&env, &Cached, "(list (f 1) (f 2) expanded)"),
            "(2 3 1)"
        );
        std::thread::scope(|scope| {
            scope.spawn(|| {
                assert_eq!(
                    run_in(&env, &Cached, "(list (f 3) (f 4) expanded)"),
                    "(4 5 2)"
                );
            });
        });
        assert_eq!(run_in(&env, &Cached, "(list (f 5) expanded)"), "(6 2)");
    }
}
