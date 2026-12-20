#[cfg(test)]
mod test {
    use crate::{Env, EvalError, LispContext, LispExp, Parser, eval, setup_base_env};
    use std::time::{Duration, Instant};

    const DEEP: &str = "(defun deep (n) (if (= n 0) 0 (+ 1 (deep (- n 1)))))";

    /// A host that evaluates on a large stack and says so.
    #[derive(Clone, Debug, PartialEq)]
    struct LargeStack;

    impl LispContext for LargeStack {
        fn eval_stack_budget(&self) -> usize {
            48 << 20
        }
    }

    fn eval_script(source: &str) -> Result<LispExp<()>, EvalError<()>> {
        eval_script_with(source, &())
    }

    fn eval_script_with<T: LispContext>(source: &str, ctx: &T) -> Result<LispExp<T>, EvalError<T>> {
        let env = Env::new_root();
        setup_base_env(env.clone());

        let wrapped = format!("(progn {source})");
        let form = Parser::new(&wrapped)
            .next::<T>()
            .expect("invalid test script");

        eval(&form, env, ctx)
    }

    #[test]
    fn non_tail_recursion_returns_a_depth_error() {
        assert_eq!(
            eval_script(
                "(defun deep (n)
                 (if (= n 0)
                     0
                     (+ 1 (deep (- n 1)))))
             (deep 10000)"
            ),
            Err(EvalError::EvalDepthExceeded),
        );
    }

    #[test]
    fn tail_recursion_does_not_accumulate_depth() {
        assert_eq!(
            eval_script(
                "(defun countdown (n)
                 (if (= n 0)
                     42
                     (countdown (- n 1))))
             (countdown 10000)"
            ),
            Ok(LispExp::number(42.0)),
        );
    }

    #[test]
    fn if_else_last_form_remains_a_tail_call() {
        assert_eq!(
            eval_script(
                "(setq visited 0)
                 (defun countdown (n)
                   (if (= n 0)
                       42
                       (setq visited (+ visited 1))
                       (countdown (- n 1))))
                 (if (= (countdown 10000) 42) visited -1)"
            ),
            Ok(LispExp::number(10000.0)),
        );
    }

    #[test]
    fn depth_error_can_be_handled_repeatedly() {
        assert_eq!(
            eval_script(
                "(defun deep (n)
                 (if (= n 0)
                     0
                     (+ 1 (deep (- n 1)))))

             (dotimes (i 100)
                 (condition-case nil
                     (deep 10000)
                   (eval-depth-exceeded nil)))

             42"
            ),
            Ok(LispExp::number(42.0)),
        );
    }

    #[test]
    fn depth_error_does_not_break_the_next_evaluation() {
        assert_eq!(
            eval_script(
                "(defun deep (n)
                 (if (= n 0)
                     0
                     (+ 1 (deep (- n 1)))))
             (deep 10000)"
            ),
            Err(EvalError::EvalDepthExceeded),
        );

        assert_eq!(eval_script("(+ 20 22)"), Ok(LispExp::number(42.0)),);
    }

    #[test]
    fn non_tail_recursion_is_bounded_by_stack_not_by_steps() {
        // A step takes about 2 KB of stack in release and 40 KB in debug: the
        // budget allows about 280 and 35 levels of this function, where a
        // fixed count of 32 steps allowed 29 in either build.
        let levels = if cfg!(debug_assertions) { 30 } else { 200 };
        assert_eq!(
            eval_script(&format!(
                "(defun deep (n)
                 (if (= n 0)
                     0
                     (+ 1 (deep (- n 1)))))
             (deep {levels})"
            )),
            Ok(LispExp::number(f64::from(levels))),
        );
    }

    #[test]
    fn every_kind_of_nesting_stops_cleanly_on_the_smallest_stack() {
        // The smallest stack each build fits: the 1 MiB main thread of
        // Windows in release, the 2 MiB of a new Rust thread in debug.
        let stack = if cfg!(debug_assertions) {
            2 << 20
        } else {
            1 << 20
        };
        // Each recursive step reaches the next call through another path.
        let steps = [
            "(+ 1 (deep (- n 1)))",
            "(let ((x (deep (- n 1)))) (+ x 1))",
            "(+ 1 (funcall (lambda (m) (deep m)) (- n 1)))",
            "(+ 1 (apply 'deep (list (- n 1))))",
            "(+ 1 (car (mapcar (lambda (m) (deep m)) (list (- n 1)))))",
            "(+ 1 (condition-case nil (deep (- n 1)) (wrong-type-argument 0)))",
            "(+ 1 (unwind-protect (deep (- n 1)) nil))",
            "(+ 1 (catch 'k (deep (- n 1))))",
            "(+ 1 (eval (list 'deep (- n 1))))",
            "(+ 1 (eval-string (format \"(deep %s)\" (- n 1))))",
            "(+ 1 (resume (fiber (deep (- n 1)))))",
            "(car `(,(+ 1 (deep (- n 1)))))",
            "(+ 1 (car (sort (list (deep (- n 1))) (lambda (a b) (< a b)))))",
            "(let ((r 0))
               (map-do (lambda (k v) (setq r (+ 1 (deep (- n 1)))))
                       (make-map \"k\" 1))
               r)",
            "(let ((r 0) (i 0))
               (while (< i 1) (setq r (+ 1 (deep (- n 1)))) (setq i (+ i 1)))
               r)",
        ];
        std::thread::Builder::new()
            .stack_size(stack)
            .spawn(move || {
                for step in steps {
                    assert_eq!(
                        eval_script(&format!(
                            "(defun deep (n) (if (= n 0) 0 {step}))
                             (deep 1000000)"
                        )),
                        Err(EvalError::EvalDepthExceeded),
                        "{step}",
                    );
                }
            })
            .expect("could not create test thread")
            .join()
            .expect("test thread panicked");
    }

    #[test]
    fn depth_limit_protects_a_two_megabyte_thread() {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(|| {
                assert_eq!(
                    eval_script(
                        "(defun deep (n)
                         (if (= n 0)
                             0
                             (+ 1 (deep (- n 1)))))
                     (deep 10000)"
                    ),
                    Err(EvalError::EvalDepthExceeded),
                );
            })
            .expect("could not create test thread")
            .join()
            .expect("test thread panicked");
    }

    #[test]
    fn a_host_budget_lets_a_large_stack_go_a_thousand_levels_deep() {
        // A thousand levels take about 2 MB of stack in release, 40 MB in debug.
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(|| {
                assert_eq!(
                    eval_script_with(&format!("{DEEP} (deep 1000)"), &LargeStack),
                    Ok(LispExp::number(1000.0)),
                );
                assert_eq!(
                    eval_script_with(&format!("{DEEP} (deep 1000000)"), &LargeStack),
                    Err(EvalError::EvalDepthExceeded),
                );
            })
            .expect("could not create test thread")
            .join()
            .expect("test thread panicked");
    }

    #[test]
    fn spawn_gives_its_thread_the_stack_of_the_host_budget() {
        // About 8 MB of stack in release and 40 MB in debug: both overflow
        // the 2 MiB that Rust gives a new thread by default. The calling
        // thread evaluates only shallow forms.
        let levels = if cfg!(debug_assertions) { 1000 } else { 5000 };
        let env = Env::new_root();
        setup_base_env(env.clone());
        let run = |source: &str| {
            let form = Parser::new(source)
                .next::<LargeStack>()
                .expect("invalid test script");
            eval(&form, env.clone(), &LargeStack)
        };
        run(&format!(
            "(progn {DEEP}
               (setq result (make-atom nil))
               (spawn (lambda ()
                        (reset result (condition-case nil
                                          (deep {levels})
                                        (error 'failed))))))"
        ))
        .expect("spawn failed");

        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let value = run("(deref result)").expect("deref failed");
            if value != LispExp::nil() {
                assert_eq!(value, LispExp::number(f64::from(levels)));
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the spawned evaluation did not finish"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
