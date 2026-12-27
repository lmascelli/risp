//! What `defkernel` accepts and what its functions return, in every build:
//! these tests say nothing of how a kernel runs, so that they hold where it
//! is interpreted and where it is compiled.
#[cfg(test)]
mod tests {
    use crate::{Env, EvalError, LispExp, Parser, eval, lisp_display, setup_base_env};
    use std::sync::Arc;

    /// The values of the forms of `source`, the last of which is returned.
    fn run_in(env: &Arc<Env<()>>, source: &str) -> Result<LispExp<()>, EvalError<()>> {
        let form = Parser::new(&format!("(progn {source})")).next().unwrap();
        eval(&form, env.clone(), &())
    }

    fn base() -> Arc<Env<()>> {
        let env = Env::new_root();
        setup_base_env(env.clone());
        env
    }

    fn run(source: &str) -> Result<LispExp<()>, EvalError<()>> {
        run_in(&base(), source)
    }

    fn shown(source: &str) -> String {
        match run(source) {
            Ok(value) => lisp_display(&value),
            Err(error) => panic!("{source}: {error:?}"),
        }
    }

    /// Check each call, after `definitions`, against its value as text, or
    /// against the condition it signals.
    fn check(definitions: &str, calls: &[(&str, &str)]) {
        let env = base();
        run_in(&env, definitions).expect("the kernels are defined");
        for (call, expected) in calls {
            let handled = format!("(condition-case e {call} (error e))");
            let value = run_in(&env, &handled).unwrap_or_else(|why| panic!("{call}: {why:?}"));
            assert_eq!(lisp_display(&value), *expected, "{call}");
        }
    }

    const HYPOTENUSE: &str = "((a number) (b number)) number
         \"(hypotenuse A B): Return the longest side.\"
         (sqrt (+ (* a a) (* b b)))";

    #[test]
    fn a_kernel_is_a_function_as_defun_would_define_it() {
        let env = base();
        let name = run_in(&env, &format!("(defkernel hypotenuse {HYPOTENUSE})")).unwrap();
        assert_eq!(name, LispExp::symbol("hypotenuse".into()));
        run_in(
            &env,
            "(defun plain (a b) \"(hypotenuse A B): Return the longest side.\"
               (sqrt (+ (* a a) (* b b))))",
        )
        .unwrap();
        for question in [
            "(NAME 3 4)",
            "(mapcar (lambda (a) (NAME a 4)) '(3 0))",
            "(funcall 'NAME 3 4)",
            "(apply 'NAME '(3 4))",
            "(funcall (symbol-function 'NAME) 3 4)",
            "((lambda (f) (funcall f 3 4)) (symbol-function 'NAME))",
            "(function-doc 'NAME)",
            "(function-arglist 'NAME)",
            "(functionp 'NAME)",
            "(functionp (symbol-function 'NAME))",
            "(fboundp 'NAME)",
            "(macrop 'NAME)",
            "(special-form-p 'NAME)",
            "(format \"%s\" (symbol-function 'NAME))",
            "(readablep (symbol-function 'NAME))",
            "(equal (symbol-function 'NAME) (symbol-function 'NAME))",
        ] {
            let answer = |name: &str| run_in(&env, &question.replace("NAME", name)).unwrap();
            assert_eq!(
                lisp_display(&answer("hypotenuse")),
                lisp_display(&answer("plain")),
                "{question}"
            );
        }
        let doc = run_in(&env, "(function-doc 'hypotenuse)").unwrap();
        assert!(lisp_display(&doc).starts_with("(hypotenuse A B): "));
        assert_eq!(
            lisp_display(&run_in(&env, "(hypotenuse 3 4)").unwrap()),
            "5"
        );
    }

    #[test]
    fn a_string_alone_is_the_body_and_not_the_documentation() {
        assert_eq!(
            shown("(defkernel greet () string \"hello\") (greet)"),
            "hello"
        );
        assert_eq!(
            shown("(defkernel greet () string \"hello\") (list (function-doc 'greet))"),
            shown("(defun greet () \"hello\") (list (function-doc 'greet))"),
        );
    }

    #[test]
    fn a_signature_that_is_none_is_an_error_of_the_definition() {
        let wrong = |expected: &str, got: LispExp<()>| EvalError::WrongArgumentType {
            expected: expected.into(),
            got,
        };
        let symbol = |name: &str| LispExp::symbol(name.into());
        const PAIR: &str = "(SYMBOL TYPE)";
        const TYPE: &str = "number, boolean, vector or string";
        for (source, error) in [
            ("(defkernel)", EvalError::DefunNotCorrectExpression),
            ("(defkernel f)", EvalError::DefunNotCorrectExpression),
            (
                "(defkernel f ((x number)))",
                EvalError::DefunNotCorrectExpression,
            ),
            // A body is needed: here is where a type was forgotten.
            (
                "(defkernel f ((x number)) (+ x 1))",
                EvalError::DefunNotCorrectExpression,
            ),
            (
                "(defkernel \"f\" ((x number)) number x)",
                EvalError::DefunNameMustBeASymbol,
            ),
            (
                "(defkernel f x number x)",
                EvalError::DefunParamsAreNotAList,
            ),
            ("(defkernel f (x) number x)", wrong(PAIR, symbol("x"))),
            (
                "(defkernel f ((x)) number x)",
                wrong(PAIR, LispExp::proper_list(vec![symbol("x")])),
            ),
            (
                "(defkernel f ((x number number)) number x)",
                wrong(
                    PAIR,
                    LispExp::proper_list(vec![symbol("x"), symbol("number"), symbol("number")]),
                ),
            ),
            (
                "(defkernel f ((1 number)) number 1)",
                wrong(
                    PAIR,
                    LispExp::proper_list(vec![LispExp::number(1.0), symbol("number")]),
                ),
            ),
            (
                "(defkernel f ((x float)) number x)",
                wrong(TYPE, symbol("float")),
            ),
            (
                "(defkernel f ((x number)) (x) x)",
                wrong(TYPE, LispExp::proper_list(vec![symbol("x")])),
            ),
            (
                "(defkernel f ((x number)) \"documentation\" x)",
                wrong(TYPE, LispExp::string("documentation".into())),
            ),
            // There are no optional parameters, and a marker is not a name.
            (
                "(defkernel f ((x number) &optional (y number)) number x)",
                wrong(PAIR, symbol("&optional")),
            ),
            (
                "(defkernel f ((&rest vector)) number 1)",
                EvalError::DefunInvalidParameterName("&rest".into()),
            ),
            (
                "(defkernel f ((t number)) number 1)",
                EvalError::DefunInvalidParameterName("t".into()),
            ),
        ] {
            let env = base();
            assert_eq!(run_in(&env, source), Err(error), "{source}");
            assert_eq!(
                run_in(&env, "(fboundp 'f)"),
                Ok(LispExp::nil()),
                "{source} defines nothing"
            );
        }
    }

    #[test]
    fn the_body_is_looked_at_only_when_it_runs() {
        check(
            "(defkernel later ((x number)) number (defined-below x))
             (defkernel wrong ((x number)) number (if))
             (defkernel defined-below ((x number)) number (* 2 x))",
            &[
                ("(later 4)", "8"),
                ("(wrong 1)", "(error \"IfNoConditionProvided\")"),
                (
                    "(progn (defkernel other () number (nowhere)) (other))",
                    "(undefined-function nowhere)",
                ),
            ],
        );
    }

    #[test]
    fn a_call_that_breaks_the_signature_is_the_one_of_a_function() {
        check(
            "(defkernel same ((x number)) number x)
             (defkernel add ((x number) (y number)) number (+ x y))
             (defkernel second ((v vector)) number (aref v 1))
             (defkernel size ((v vector)) number (length v))
             (defkernel yes ((x boolean)) number (if x 1 0))",
            &[
                ("(same \"text\")", "text"),
                ("(same '(1 . 2))", "(1 . 2)"),
                ("(add 1 \"b\")", "(wrong-type-argument \"Number\" \"b\")"),
                ("(add 1)", "(wrong-number-of-arguments 2 1)"),
                ("(add 1 2 3)", "(wrong-number-of-arguments 2 3)"),
                ("(second [1 \"b\"])", "b"),
                ("(size '(1 2 3))", "3"),
                ("(size \"four\")", "4"),
                ("(yes 0)", "1"),
                ("(yes nil)", "0"),
                ("(yes t)", "1"),
            ],
        );
    }

    #[test]
    fn a_kernel_that_calls_itself_last_goes_on_as_long_as_it_likes() {
        check(
            "(defkernel total ((n number) (sum number)) number
               (if (<= n 0) sum (total (- n 1) (+ sum n))))
             (defkernel is-even ((n number)) boolean (if (= n 0) t (is-odd (- n 1))))
             (defkernel is-odd ((n number)) boolean (if (= n 0) nil (is-even (- n 1))))",
            &[
                ("(total 200000 0)", "20000100000"),
                ("(is-even 100001)", "nil"),
                ("(is-odd 100001)", "t"),
            ],
        );
    }

    #[test]
    fn a_kernel_can_be_local_as_a_function_can() {
        check(
            "(defkernel outer ((x number)) number (* 10 x))
             (defun inside (y)
               (defkernel outer ((x number)) number (+ x 1))
               (defkernel twice ((x number)) number (outer (outer x)))
               (twice y))",
            &[
                ("(inside 1)", "3"),
                ("(outer 1)", "10"),
                ("(fboundp 'twice)", "nil"),
            ],
        );
    }

    #[test]
    fn a_macro_can_define_a_kernel() {
        check(
            "(defmacro defpower (name count)
               `(defkernel ,name ((x number)) number (expt x ,count)))
             (defmacro defnumber (name value)
               `(defkernel ,name () number ,value))
             (defpower cube 3)
             (defnumber answer 42)",
            &[("(cube 2)", "8"), ("(answer)", "42")],
        );
    }

    // Below, the meaning of what a kernel can be written with. Where it is
    // easy to get wrong, the interpreter decides, and it is written here.

    #[test]
    fn arithmetic() {
        check(
            "(defkernel sum ((a number)) number (+ a))
             (defkernel sum-of-two ((a number) (b number)) number (+ a b))
             (defkernel nothing () number (+ (+) (* 10 (*))))
             (defkernel less ((a number) (b number) (c number)) number (- a b c))
             (defkernel negated ((a number)) number (- a))
             (defkernel over ((a number) (b number) (c number)) number (/ a b c))
             (defkernel inverse ((a number)) number (/ a))
             (defkernel remainder ((a number) (b number)) number (+ (mod a b) (* 100 (% a b))))
             (defkernel steps ((a number)) number (+ (* 10 (1+ a)) (1- a)))
             (defkernel size ((a number)) number (abs a))
             (defkernel root ((a number)) number (sqrt a))
             (defkernel power ((a number) (b number)) number (expt a b))",
            &[
                ("(format \"%f\" -0.0)", "-0"),
                ("(format \"%f\" (sum -0.0))", "0"),
                ("(format \"%f\" (sum-of-two -0.0 -0.0))", "0"),
                ("(sum 0.1)", "0.1"),
                ("(nothing)", "10"),
                ("(less 10 3 2)", "5"),
                ("(format \"%f\" (negated 0))", "-0"),
                ("(over 20 2 5)", "2"),
                (
                    "(over 1 0 1)",
                    "(runtime-error \"Arithmetic error: division by zero\")",
                ),
                (
                    "(over 1 1 -0.0)",
                    "(runtime-error \"Arithmetic error: division by zero\")",
                ),
                ("(inverse 4)", "0.25"),
                (
                    "(inverse 0)",
                    "(runtime-error \"Arithmetic error: division by zero\")",
                ),
                ("(remainder 7 3)", "101"),
                ("(remainder -7 3)", "202"),
                ("(remainder 7 -3)", "-202"),
                ("(remainder 5.5 2)", "151.5"),
                (
                    "(remainder 1 0)",
                    "(runtime-error \"Arithmetic error: division by zero\")",
                ),
                ("(steps 4)", "53"),
                ("(size -2.5)", "2.5"),
                ("(root 9)", "3"),
                ("(format \"%f\" (root -0.0))", "-0"),
                (
                    "(root -1)",
                    "(runtime-error \"Arithmetic error: square root of a negative number\")",
                ),
                ("(power 2 10)", "1024"),
                ("(power 9 0.5)", "3"),
                (
                    "(power 0 -1)",
                    "(runtime-error \"Arithmetic error: division by zero\")",
                ),
                (
                    "(power -8 0.5)",
                    "(runtime-error \"Arithmetic error: fractional power of a negative number\")",
                ),
                (
                    "(power 10 400)",
                    "(runtime-error \"Arithmetic error: the power is too large\")",
                ),
            ],
        );
    }

    #[test]
    fn the_smallest_and_the_largest_pass_by_what_is_not_a_number() {
        check(
            "(setq infinity (* 1e300 1e300))
             (setq nan (- infinity infinity))
             (defkernel smallest ((a number) (b number) (c number)) number (min a b c))
             (defkernel largest ((a number) (b number) (c number)) number (max a b c))
             (defkernel alone ((a number)) number (+ (min a) (max a)))",
            &[
                ("(smallest 3 1 2)", "1"),
                ("(largest 1 3 2)", "3"),
                ("(smallest nan 1 2)", "1"),
                ("(largest 1 nan 2)", "2"),
                ("(smallest 1 2 nan)", "1"),
                ("(largest nan nan 5)", "5"),
                ("(largest nan nan nan)", "NaN"),
                ("(largest (- infinity) 0 nan)", "0"),
                ("(alone 4)", "8"),
            ],
        );
    }

    #[test]
    fn rounding() {
        check(
            "(defkernel down ((a number)) number (floor a))
             (defkernel up ((a number)) number (ceiling a))
             (defkernel near ((a number)) number (round a))
             (defkernel cut ((a number)) number (truncate a))
             (defkernel down-by ((a number) (b number)) number (floor a b))
             (defkernel up-by ((a number) (b number)) number (ceiling a b))
             (defkernel near-by ((a number) (b number)) number (round a b))
             (defkernel cut-by ((a number) (b number)) number (truncate a b))",
            &[
                ("(list (down 1.5) (down -1.5) (down 2))", "(1 -2 2)"),
                ("(list (up 1.5) (up -1.5) (up 2))", "(2 -1 2)"),
                ("(list (cut 1.5) (cut -1.5) (cut 2))", "(1 -1 2)"),
                // Halfway, away from zero.
                (
                    "(list (near 2.5) (near -2.5) (near 3.5) (near 0.5))",
                    "(3 -3 4 1)",
                ),
                ("(near 4503599627370497.5)", "4503599627370498"),
                ("(format \"%f\" (up -0.5))", "0"),
                ("(format \"%f\" (near -0.4))", "0"),
                ("(format \"%f\" (cut -0.5))", "0"),
                ("(format \"%f\" (down -0.0))", "0"),
                // The exact quotient, where the computed one is 10 and 3.
                ("(list (down-by 1 0.1) (down-by 0.3 0.1))", "(9 2)"),
                (
                    "(list (down-by -7 2) (up-by 7 2) (cut-by -7 2))",
                    "(-4 4 -3)",
                ),
                (
                    "(list (near-by 5 2) (near-by -5 2) (near-by 7 3))",
                    "(3 -3 2)",
                ),
                (
                    "(down-by 1 0)",
                    "(runtime-error \"Arithmetic error: division by zero\")",
                ),
            ],
        );
    }

    #[test]
    fn comparisons_and_logic() {
        check(
            "(setq nan (- (* 1e300 1e300) (* 1e300 1e300)))
             (defkernel rising ((a number) (b number) (c number)) boolean (< a b c))
             (defkernel falling ((a number) (b number) (c number)) boolean (>= a b c))
             (defkernel alone ((a number)) boolean (= a))
             (defkernel same ((a number) (b number)) boolean (= a b))
             (defkernel both ((a boolean) (b boolean)) boolean (and a b))
             (defkernel either ((a boolean) (b boolean)) boolean (or a b))
             (defkernel empty () boolean (and (and) (not (or))))
             (defkernel none ((a number)) boolean (or (null a) (not t) (not (null t))))
             (defkernel guarded ((a number) (b number)) boolean (and (> b 0) (> (/ a b) 1)))
             (defkernel zero-is-true ((a number)) number (if a 1 2))",
            &[
                (
                    "(list (rising 1 2 3) (rising 1 3 2) (rising 1 1 2))",
                    "(t nil nil)",
                ),
                ("(list (falling 3 2 2) (falling 3 2 4))", "(t nil)"),
                ("(list (alone 3) (alone nan))", "(t t)"),
                ("(list (same 0 -0.0) (same nan nan))", "(t nil)"),
                ("(list (both t t) (both t nil) (both nil t))", "(t nil nil)"),
                ("(list (either nil t) (either nil nil))", "(t nil)"),
                ("(empty)", "t"),
                ("(none 1)", "t"),
                // What follows the answer is not evaluated.
                ("(list (guarded 1 0) (guarded 3 2))", "(nil t)"),
                ("(zero-is-true 0)", "1"),
            ],
        );
    }

    #[test]
    fn choosing_and_repeating() {
        check(
            "(defkernel side ((x number)) number
               (cond ((< x 0) -1) ((> x 0) (+ 0 1)) (t 0)))
             (defkernel tested ((x number)) boolean (cond ((> x 1)) ((> x 0) nil)))
             (defkernel else-forms ((x number)) number
               (if (> x 0) x (setq x (- x)) (* 2 x)))
             (defkernel guards ((x number)) number
               (let ((y 0))
                 (when (> x 0) (setq y 1) (setq y (+ y 1)))
                 (unless (> x 0) (setq y 10))
                 y))
             (defkernel halvings ((x number)) number
               (let ((count 0))
                 (while (> x 1) (setq x (/ x 2) count (1+ count)))
                 count))
             (defkernel scopes ((x number)) number
               (let ((a x) (b (let ((x 100)) x)))
                 (let* ((a (+ a 1)) (b (* a 10)))
                   (setq x (+ x a b)))
                 (+ x a b)))",
            &[
                ("(list (side -5) (side 5) (side 0))", "(-1 1 0)"),
                ("(list (tested 2) (tested 1) (tested 0))", "(t nil nil)"),
                ("(list (else-forms 3) (else-forms -3))", "(3 6)"),
                ("(list (guards 1) (guards 0))", "(2 10)"),
                ("(halvings 1000)", "10"),
                ("(scopes 1)", "124"),
            ],
        );
    }

    #[test]
    fn counting() {
        check(
            "(setq nan (- (* 1e300 1e300) (* 1e300 1e300)))
             (defkernel turns ((n number)) number (let ((s 0)) (dotimes (i n s) (setq s (+ s 1)))))
             (defkernel last-index ((n number)) number (dotimes (i n i)))
             (defkernel changed ((n number)) number
               (let ((s 0)) (dotimes (i n s) (setq s (+ s 1 i) i 100))))
             (defkernel nested ((n number)) number
               (let ((s 0))
                 (dotimes (i n) (dotimes (i (+ i 1)) (setq s (+ s i))) (setq s (+ s (* 100 i))))
                 s))",
            &[
                (
                    "(list (turns 3) (turns 2.9) (turns 0) (turns -1) (turns nan))",
                    "(3 2 0 0 0)",
                ),
                // The variable keeps the last index, or 0 if there was none.
                ("(list (last-index 3) (last-index 0))", "(2 0)"),
                // The body can change it, not how many times it runs.
                ("(changed 4)", "10"),
                ("(nested 3)", "304"),
            ],
        );
    }

    #[test]
    fn vectors() {
        check(
            "(setq nan (- (* 1e300 1e300) (* 1e300 1e300)))
             (defkernel make ((n number) (x number)) vector (make-vector n x))
             (defkernel at ((v vector) (i number)) number (aref v i))
             (defkernel put ((v vector) (i number) (x number)) vector (vector-set v i x))
             (defkernel size ((v vector)) number (length v))
             (defkernel kept ((v vector)) number
               (let ((w (vector-set v 0 100))) (+ (aref v 0) (aref w 0))))
             (defkernel squares ((n number)) vector
               (let ((v (make-vector n 0)))
                 (dotimes (i n v) (setq v (vector-set v i (* i i))))))
             (defkernel cubes ((n number)) vector
               (let ((v (make-vector n 0))) (dotimes (i n v) (aset v i (* i i i)))))
             (defkernel new-value ((v vector) (i number)) number
               (+ (aset v i (aset v 0 (+ i 5))) (* 100 (aref v 0)) (* 1000 (aref v i))))
             (defkernel shared ((v vector)) number
               (let ((w v)) (setq w (vector-set w 0 5)) (+ (* 10 (aref v 0)) (aref w 0))))
             (defkernel first-as-it-was ((v vector)) number
               (weigh v (progn (setq v (vector-set v 0 7)) (aref v 0))))
             (defkernel weigh ((v vector) (x number)) number (+ (* 10 (aref v 0)) x))",
            &[
                ("(make 3 1.5)", "[1.5 1.5 1.5]"),
                (
                    "(list (make 2.9 1) (make 0 1) (make -3 1) (make nan 1))",
                    "([1 1] [] [] [])",
                ),
                ("(list (at [1 2 3] 0) (at [1 2 3] 2))", "(1 3)"),
                ("(at [1 2] 2)", "(args-out-of-range [1 2] 2)"),
                ("(at [1 2] -1)", "(args-out-of-range [1 2] -1)"),
                ("(at [1 2] 0.5)", "(args-out-of-range [1 2] 0.5)"),
                ("(at [1 2] nan)", "(args-out-of-range [1 2] NaN)"),
                ("(at [] 0)", "(args-out-of-range [] 0)"),
                ("(put [1 2] 1 9)", "[1 9]"),
                ("(put [1 2] 2 9)", "(args-out-of-range [1 2] 2)"),
                ("(let ((v [1 2])) (list (put v 0 9) v))", "([9 2] [1 2])"),
                ("(size [4 5 6])", "3"),
                ("(kept [1 2])", "101"),
                ("(squares 5)", "[0 1 4 9 16]"),
                ("(cubes 4)", "[0 1 8 27]"),
                ("(let ((v [1 2])) (list (new-value v 1) v))", "(6606 [1 2])"),
                ("(new-value [1 2] 2)", "(args-out-of-range [7 2] 2)"),
                ("(shared [1 2])", "15"),
                ("(first-as-it-was [1 2])", "17"),
            ],
        );
    }

    #[test]
    fn strings() {
        check(
            "(defkernel size ((s string)) number (length s))
             (defkernel codes ((s string)) vector (string-to-vector s))
             (defkernel count-code ((s string) (code number)) number
               (let ((v (string-to-vector s)) (count 0))
                 (dotimes (i (length v) count)
                   (when (= (aref v i) code) (setq count (+ count 1))))))",
            &[
                (
                    "(mapcar 'size '(\"\" \"casa\" \"perché\" \"日本語\" \"a🎉\"))",
                    "(0 4 6 3 2)",
                ),
                ("(codes \"né\")", "[110 233]"),
                ("(codes \"\")", "[]"),
                ("(codes \"🎉\")", "[127881]"),
                ("(count-code \"banana\" 97)", "3"),
            ],
        );
    }

    #[test]
    fn kernels_and_macros_inside_a_kernel() {
        check(
            "(defmacro twice (form) `(+ ,form ,form))
             (defmacro add-to (place value) `(setq ,place (+ ,place ,value)))
             (defkernel fibonacci ((n number)) number
               (if (< n 2) n (+ (fibonacci (- n 1)) (fibonacci (- n 2)))))
             (defkernel hailstone ((n number)) number
               (let ((steps 0))
                 (while (/= n 1)
                   (add-to steps 1)
                   (setq n (if (= (mod n 2) 0) (/ n 2) (+ (* 3 n) 1))))
                 steps))
             (defkernel /= ((a number) (b number)) boolean (not (= a b)))
             (defkernel doubled ((v vector)) vector
               (dotimes (i (length v) v) (setq v (vector-set v i (twice (aref v i))))))
             (defkernel total ((v vector)) number
               (let ((s 0)) (dotimes (i (length v) s) (incf s (aref v i)))))
             (defkernel total-doubled ((v vector)) number (total (doubled v)))",
            &[
                ("(fibonacci 15)", "610"),
                ("(hailstone 27)", "111"),
                ("(doubled [1 2 3])", "[2 4 6]"),
                ("(total-doubled [1 2 3])", "12"),
            ],
        );
    }

    /// The edit distance, which takes strings apart, makes vectors and keeps
    /// changing them: a kernel as one would be written.
    #[test]
    fn a_whole_algorithm() {
        check(
            "(defkernel edit-distance ((a string) (b string)) number
               (let* ((x (string-to-vector a)) (y (string-to-vector b))
                      (n (length y))
                      (previous (make-vector (+ n 1) 0)) (current (make-vector (+ n 1) 0)))
                 (dotimes (j (+ n 1)) (setq previous (vector-set previous j j)))
                 (dotimes (i (length x))
                   (setq current (vector-set current 0 (+ i 1)))
                   (dotimes (j n)
                     (setq current
                           (vector-set current (+ j 1)
                                       (min (+ (aref current j) 1)
                                            (+ (aref previous (+ j 1)) 1)
                                            (+ (aref previous j)
                                               (if (= (aref x i) (aref y j)) 0 1))))))
                   (setq previous current))
                 (aref previous n)))",
            &[
                ("(edit-distance \"casa\" \"cassa\")", "1"),
                ("(edit-distance \"perché\" \"perche\")", "1"),
                ("(edit-distance \"kitten\" \"sitting\")", "3"),
                ("(edit-distance \"\" \"abc\")", "3"),
                ("(edit-distance \"abc\" \"\")", "3"),
                ("(edit-distance \"日本語\" \"日本\")", "1"),
            ],
        );
    }

    #[test]
    fn kernel_status_wants_the_name_of_a_function() {
        assert_eq!(shown("(list (kernel-status 'no-such-function))"), "(nil)");
        for source in ["(kernel-status)", "(kernel-status 'car 'cdr)"] {
            assert!(
                matches!(run(source), Err(EvalError::WrongNumberOfArguments { .. })),
                "{source}"
            );
        }
        assert!(matches!(
            run("(kernel-status \"car\")"),
            Err(EvalError::WrongArgumentType { .. })
        ));
    }

    #[cfg(not(feature = "native-kernels"))]
    #[test]
    fn a_build_without_a_compiler_says_so_of_every_function() {
        assert_eq!(
            shown(
                "(defkernel one () number 1)
                 (defalias 'uno 'one)
                 (mapcar 'kernel-status '(one uno car nowhere))"
            ),
            "((unavailable) (unavailable) (unavailable) nil)"
        );
    }
}
