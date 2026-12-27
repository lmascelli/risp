//! `aset`, and characters by number.
#[cfg(test)]
mod tests {
    use crate::{Env, EvalError, LispContext, Parser, eval, lisp_display, setup_base_env};
    use std::cell::Cell;

    /// A host that counts fuel.
    #[derive(Clone, Debug, PartialEq)]
    struct Metered;

    thread_local! {
        static SPENT: Cell<u32> = const { Cell::new(0) };
    }

    impl LispContext for Metered {
        fn consume_fuel(&self, amount: u32) -> Result<(), EvalError<Self>> {
            SPENT.set(SPENT.get() + amount);
            Ok(())
        }
    }

    /// The last value of `source`, printed, and the fuel that it took.
    fn run(source: &str) -> (String, u32) {
        let env = Env::new_root();
        setup_base_env(env.clone());
        let mut parser = Parser::new(source);
        let mut last = (String::new(), 0);
        while let Ok(form) = parser.next::<Metered>() {
            SPENT.set(0);
            let value = match eval(&form, env.clone(), &Metered) {
                Ok(value) => lisp_display(&value),
                Err(error) => {
                    let data = crate::error_data(&error);
                    format!(
                        "{} {}",
                        lisp_display(&crate::error_symbol(&error)),
                        lisp_display(&data)
                    )
                }
            };
            last = (value, SPENT.get());
        }
        last
    }

    /// `source` gives `expected`, as a form and in a function that is called
    /// until it is prepared.
    fn check(source: &str, expected: &str) {
        assert_eq!(run(source).0, expected, "{source}");
        let calls = "(f) ".repeat(6);
        let source = format!("(defun f () {source}) {calls}");
        assert_eq!(run(&source).0, expected, "{source}");
    }

    #[test]
    fn aset_changes_the_vector_of_a_variable() {
        check("(let ((v [1 2 3])) (list (aset v 1 'x) v))", "(x [1 x 3])");
        check(
            "(let ((v (make-vector 4 0))) (dotimes (i 4 v) (aset v i (* i i))))",
            "[0 1 4 9]",
        );
        check("(progn (setq g [1 2]) (aset g 0 g) g)", "[[1 2] 2]");
        check("(let ((v [1 2])) (aset v (aset v 0 1) 5) v)", "[1 5]");
    }

    #[test]
    fn nothing_but_the_variable_changes() {
        // Not what else has the vector.
        check(
            "(let* ((v [1 2]) (w v) (l (list v))) (aset v 0 9) (list v w l))",
            "([9 2] [1 2] ([1 2]))",
        );
        // Not the literal: the function gives the same each time.
        check("(let ((v '[1 2])) (aset v 0 (1+ (aref v 0))) v)", "[2 2]");
        // Not the vector of the caller, unless it takes the value.
        check(
            "(let ((v [1 2]) (put (lambda (w) (aset w 0 9) w))) (list (funcall put v) v))",
            "([9 2] [1 2])",
        );
        // But whoever shares the variable sees it.
        check(
            "(let* ((v [1 2]) (put (lambda (x) (aset v 0 x))) (get (lambda () v)))
               (funcall put 9) (list v (funcall get)))",
            "([9 2] [9 2])",
        );
    }

    #[test]
    fn a_vector_in_a_vector_is_a_place_too() {
        check(
            "(let ((m (vector (vector 1 2) (vector 3 4)))) (aset (aref m 1) 0 'x) m)",
            "[[1 2] [x 4]]",
        );
        check(
            "(let* ((row [0 0]) (m (make-vector 2 row))) (aset (aref m 0) 1 5) (list m row))",
            "([[0 5] [0 0]] [0 0])",
        );
        check(
            "(let ((m [[[1]]]) (i 0)) (aset (aref (aref m i) (* i 2)) i 7) m)",
            "[[[7]]]",
        );
    }

    #[test]
    fn indices_and_values_are_evaluated_once_from_left_to_right() {
        check(
            "(let* ((seen nil) (note (lambda (x) (setq seen (cons x seen)) x)) (m [[1 2] [3 4]]))
               (aset (aref m (funcall note 1)) (funcall note 0) (funcall note 'v))
               (list m (nreverse seen)))",
            "([[1 2] [v 4]] (1 0 v))",
        );
    }

    #[test]
    fn a_macro_can_make_a_place() {
        check(
            "(progn (defmacro put (m i j x) `(aset (aref ,m ,i) ,j ,x))
               (let ((m [[1 2] [3 4]])) (put m 0 1 (+ 1 1 1)) m))",
            "[[1 3] [3 4]]",
        );
    }

    #[test]
    fn what_cannot_be_set_is_an_error() {
        check(
            "(let ((v [1 2])) (aset v 2 0))",
            "args-out-of-range ([1 2] 2)",
        );
        check(
            "(let ((v [1 2])) (aset v -1 0))",
            "args-out-of-range ([1 2] -1)",
        );
        check(
            "(let ((v [1 2])) (aset v 0.5 0))",
            "args-out-of-range ([1 2] 0.5)",
        );
        check(
            "(let ((m [[1] 5])) (aset (aref m 1) 0 0))",
            "wrong-type-argument (\"Vector\" 5)",
        );
        check(
            "(let ((v '(1 2))) (aset v 0 0))",
            "wrong-type-argument (\"Vector\" (1 2))",
        );
        check(
            "(let ((v [1])) (condition-case nil (aset v 1 0) (error v)))",
            "[1]",
        );
        check("(aset nowhere 0 1)", "unbound-variable (nowhere)");
        let message =
            "runtime-error (\"aset: the vector has to be a variable, or (aref VARIABLE INDEX)\")";
        check("(aset (vector 1 2) 0 1)", message);
        check("(aset [1 2] 0 1)", message);
        check("(aset nil 0 1)", message);
        check("(aset (car l) 0 1)", message);
        check("(aset v 0)", "wrong-number-of-arguments (3 2)");
    }

    #[test]
    fn filling_a_vector_copies_it_once_at_most() {
        let cost = |n: usize| {
            let source = format!(
                "(defun f (v n) (dotimes (i n) (aset v i i)) v)
                 (setq v (make-vector {n} 0))
                 (f [1 2] 2) (f [1 2] 2) (f [1 2] 2) (f [1 2] 2) (length (f v {n}))"
            );
            run(&source).1
        };
        // The variable of the caller has the vector too, so it is copied once.
        assert!(cost(4000) < 2 * cost(2000) + 50);
    }

    /// Some texts longer than what is walked at every access, and one that is
    /// not.
    fn texts() -> [String; 4] {
        [
            "abcdefghij".repeat(30),
            "perché no: città, 日本語 🎉 fine. ".repeat(12),
            format!("{}é{}", "a".repeat(200), "b".repeat(200)),
            "né 🎉".into(),
        ]
    }

    #[test]
    fn characters_are_found_from_everywhere() {
        for text in texts() {
            let chars: Vec<char> = text.chars().collect();
            let n = chars.len();
            // Forwards, backwards, and in no order.
            let order = (0..n)
                .chain((0..n).rev())
                .chain((0..n).map(|i| i * 7919 % n));
            let env = Env::new_root();
            setup_base_env(env.clone());
            let value = |source: &str| {
                let form = Parser::new(source).next().unwrap();
                eval(&form, env.clone(), &Metered).unwrap()
            };
            value(&format!("(setq s \"{text}\")"));
            assert_eq!(lisp_display(&value("(length s)")), n.to_string());
            for i in order {
                let code = u32::from(chars[i]).to_string();
                assert_eq!(lisp_display(&value(&format!("(aref s {i})"))), code);
                assert_eq!(lisp_display(&value(&format!("(seq-elt s {i})"))), code);
                let one = value(&format!("(elt s {i})"));
                assert_eq!(lisp_display(&one), chars[i].to_string());
                let end = (i + 5).min(n);
                let part: String = chars[i..end].iter().collect();
                let cut = value(&format!("(substring s {i} {end})"));
                assert_eq!(lisp_display(&cut), part);
                let part: String = chars[n - i..].iter().collect();
                let cut = value(&format!("(substring s {})", n - i));
                assert_eq!(lisp_display(&cut), part);
            }
        }
    }

    #[test]
    fn many_strings_are_not_confused() {
        let texts: Vec<String> = (0..9)
            .map(|i| format!("{}é{i}", "x".repeat(100 + i)))
            .collect();
        let strings: Vec<String> = texts.iter().map(|text| format!("\"{text}\"")).collect();
        let source = format!(
            "(setq l (list {})) (setq r nil)
             (dotimes (turn 3) (dolist (s l) (setq r (cons (aref s (1- (length s))) r))))
             (nreverse r)",
            strings.join(" ")
        );
        let codes: Vec<String> = (0..27).map(|i| (48 + i % 9).to_string()).collect();
        assert_eq!(run(&source).0, format!("({})", codes.join(" ")));
    }

    #[test]
    fn a_character_outside_the_string_is_an_error() {
        check("(aref \"abc\" 3)", "args-out-of-range (\"abc\" 3)");
        check("(aref \"abc\" -1)", "args-out-of-range (\"abc\" -1)");
        check("(aref \"abc\" 0.5)", "args-out-of-range (\"abc\" 0.5)");
        check("(aref \"\" 0)", "args-out-of-range (\"\" 0)");
        check(
            "(let ((s (make-string 100 \"x\"))) (condition-case e (aref s 100) (error (cadr (cdr e)))))",
            "100",
        );
        check("(elt (make-string 100 \"x\") 100)", "nil");
        check("(aref 5 0)", "wrong-type-argument (\"Vector\" 5)");
    }

    #[test]
    fn a_loop_over_a_string_pays_for_each_character_once() {
        for text in ["abcdefgh", "é日本 xyz"] {
            let cost = |n: usize| {
                let text = text.repeat(n);
                let n = text.chars().count();
                run(&format!(
                    "(setq s \"{text}\") (setq count 0)
                     (dotimes (i {n}) (when (= (aref s i) 120) (setq count (1+ count))))"
                ))
                .1
            };
            assert!(cost(400) < 2 * cost(200) + 200, "{text}");
        }
    }
}
