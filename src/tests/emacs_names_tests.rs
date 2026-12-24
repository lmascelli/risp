//! The functions written for Emacs that risp answers as Emacs does: the
//! arguments Emacs takes, the values it gives, and the conditions it
//! signals, with the examples of its manual.
#[cfg(test)]
mod tests {
    use crate::{
        Env, EvalError, FuelMeter, LispContext, LispExp, Parser, eval, lisp_display, setup_base_env,
    };
    use std::sync::Arc;

    fn run<T: LispContext>(source: &str, ctx: &T) -> Result<LispExp<T>, EvalError<T>> {
        let env = Env::new_root();
        setup_base_env(env.clone());
        let form = Parser::new(&format!("(progn {source})")).next().unwrap();
        eval(&form, env, ctx)
    }

    fn shown(source: &str) -> String {
        match run(source, &()) {
            Ok(value) => lisp_display(&value),
            Err(error) => panic!("{source}: {error:?}"),
        }
    }

    /// Check each source against what it evaluates to, as text.
    fn check(cases: &[(&str, &str)]) {
        for (source, expected) in cases {
            assert_eq!(shown(source), *expected, "{source}");
        }
    }

    /// The condition `source` signals, as a handler sees it: (SYMBOL . DATA),
    /// or (no-error VALUE).
    fn condition(source: &str) -> String {
        shown(&format!(
            "(condition-case e (list 'no-error {source}) (error e))"
        ))
    }

    /// Whether `source` signals a condition named `symbol`.
    fn signals(source: &str, symbol: &str) -> bool {
        condition(source).starts_with(&format!("({symbol}"))
    }

    #[derive(Clone, Debug)]
    struct Metered(Arc<FuelMeter>);
    impl PartialEq for Metered {
        fn eq(&self, other: &Self) -> bool {
            Arc::ptr_eq(&self.0, &other.0)
        }
    }
    impl LispContext for Metered {
        fn consume_fuel(&self, amount: u32) -> Result<(), EvalError<Self>> {
            self.0.consume(amount).map_err(|_| EvalError::OutOfFuel)
        }
    }

    /// Whether `source` runs out of `fuel` units.
    fn runs_out(source: &str, fuel: u32) -> bool {
        let meter = Arc::new(FuelMeter::new(fuel));
        let _budget = meter.begin();
        matches!(
            run(source, &Metered(meter.clone())),
            Err(EvalError::OutOfFuel)
        )
    }

    // ------------------------------------------------- keys and predicates

    #[test]
    fn plist_get_and_plist_put_take_a_predicate() {
        check(&[
            ("(plist-get '(\"a\" 1 \"b\" 2) \"b\" 'equal)", "2"),
            ("(plist-get '(\"a\" 1) \"a\")", "nil"),
            ("(plist-get '(\"a\" 1) \"a\" nil)", "nil"),
            // The key of the list first, then the one asked for.
            (
                "(plist-get '(1 a 5 b) 3 (lambda (found wanted) (> found wanted)))",
                "b",
            ),
            ("(plist-put '(\"a\" 1) \"a\" 2 'equal)", "(\"a\" 2)"),
            ("(plist-put '(\"a\" 1) \"a\" 2)", "(\"a\" 1 \"a\" 2)"),
        ]);
    }

    #[test]
    fn alist_get_takes_remove_and_testfn() {
        check(&[
            (
                "(alist-get \"b\" '((\"a\" . 1) (\"b\" . 2)) nil nil 'equal)",
                "2",
            ),
            ("(alist-get \"z\" '((\"a\" . 1)) 'none nil 'equal)", "none"),
            ("(alist-get 'b '((a . 1) (b . 2)) nil t)", "2"),
            (
                "(alist-get 3 '((1 . a) (5 . b)) nil nil (lambda (car key) (> car key)))",
                "b",
            ),
        ]);
    }

    #[test]
    fn fboundp_answers_t_for_the_special_forms_too() {
        check(&[
            ("(fboundp 'if)", "t"),
            ("(fboundp 'setq)", "t"),
            ("(fboundp 'car)", "t"),
            ("(fboundp 'push)", "t"),
            ("(fboundp 'no-such-function)", "nil"),
            ("(fboundp nil)", "nil"),
            ("(special-form-p 'if)", "t"),
            ("(special-form-p 'prog2)", "t"),
            ("(special-form-p 'car)", "nil"),
            ("(special-form-p 'push)", "nil"),
            ("(special-form-p \"if\")", "nil"),
            ("(macrop 'push)", "t"),
            ("(macrop 'when-let)", "t"),
            ("(macrop 'if)", "nil"),
            ("(macrop 'car)", "nil"),
            ("(macrop 5)", "nil"),
            (
                "(defmacro my-twice (x) (list 'progn x x)) (macrop 'my-twice)",
                "t",
            ),
        ]);
    }

    #[test]
    fn every_special_form_is_one_for_special_form_p() {
        for name in crate::eval::SPECIAL_FORMS {
            assert_eq!(shown(&format!("(special-form-p '{name})")), "t", "{name}");
        }
    }

    // ------------------------------------------- lists, vectors and strings

    #[test]
    fn remove_and_delete_take_strings_by_their_character_codes() {
        check(&[
            ("(remove 97 \"banana\")", "bnn"),
            ("(delete 97 \"banana\")", "bnn"),
            ("(remove 1 \"banana\")", "banana"),
            ("(delete \"b\" '(\"a\" \"b\" \"c\"))", "(\"a\" \"c\")"),
            ("(delete 1 [1 2 1])", "[2]"),
            ("(setq l '(1 2 1)) (delete 1 l) l", "(1 2 1)"),
            ("(delete 1 nil)", "nil"),
        ]);
    }

    #[test]
    fn delq_and_remq_compare_with_eq_and_take_lists() {
        check(&[
            ("(delq 'b '(a b c b))", "(a c)"),
            ("(remq 'b '(a b c b))", "(a c)"),
            ("(remq 1 '(1 2 1))", "(2)"),
            // Two strings with the same text are not eq.
            ("(remq \"a\" '(\"a\"))", "(\"a\")"),
            ("(delq 'a nil)", "nil"),
        ]);
        assert!(signals("(delq 1 [1 2])", "wrong-type-argument"));
        assert!(signals("(remq 1 \"abc\")", "wrong-type-argument"));
        assert!(signals("(delq 1 '(1 . 2))", "wrong-type-argument"));
    }

    #[test]
    fn nreverse_and_nconc_return_new_values() {
        check(&[
            ("(nreverse '(1 2 3))", "(3 2 1)"),
            ("(nreverse [1 2 3])", "[3 2 1]"),
            ("(nreverse \"abc\")", "cba"),
            ("(nreverse nil)", "nil"),
            ("(setq l '(1 2)) (nreverse l) l", "(1 2)"),
            ("(nconc '(1 2) '(3))", "(1 2 3)"),
            ("(nconc '(1 2) nil '(3) 4)", "(1 2 3 . 4)"),
            ("(nconc nil nil)", "nil"),
            ("(nconc)", "nil"),
            ("(nconc nil '(1))", "(1)"),
            ("(nconc '(1) 'x)", "(1 . x)"),
            ("(setq l '(1)) (nconc l '(2)) l", "(1)"),
        ]);
        assert!(signals("(nconc 5 '(1))", "wrong-type-argument"));
    }

    #[test]
    fn mapconcat_joins_what_the_function_returns() {
        check(&[
            ("(mapconcat 'symbol-name '(a b c) \", \")", "a, b, c"),
            ("(mapconcat 'symbol-name '(a b c))", "abc"),
            ("(mapconcat 'symbol-name '(a b c) nil)", "abc"),
            ("(mapconcat 'symbol-name (vector 'a 'b) \"-\")", "a-b"),
            ("(mapconcat 'number-to-string \"ab\" \" \")", "97 98"),
            ("(mapconcat (lambda (x) nil) '(1 2) \"+\")", "+"),
            ("(mapconcat 'identity nil \", \")", ""),
        ]);
        assert!(signals(
            "(mapconcat 'identity '(1) \"\")",
            "wrong-type-argument"
        ));
        assert!(signals(
            "(mapconcat 'identity '(\"a\") 5)",
            "wrong-type-argument"
        ));
    }

    #[test]
    fn the_walks_are_paid_for() {
        let long = "(number-sequence 1 10000)";
        for source in [
            format!("(remove 0 {long})"),
            format!("(delq 0 {long})"),
            format!("(nreverse {long})"),
            format!("(nconc {long} '(0))"),
            format!("(mapconcat 'number-to-string {long} \",\")"),
            format!("(remove 0 \"{}\")", "a".repeat(20_000)),
            format!("(nreverse \"{}\")", "a".repeat(20_000)),
            "(plist-get (number-sequence 1 10000) 0)".to_string(),
            "(alist-get 0 (mapcar 'list (number-sequence 1 10000)))".to_string(),
        ] {
            assert!(runs_out(&source, 15_000), "{source}");
        }
    }

    /// The place macros take a variable, and refuse anything else when
    /// they are expanded, as rsedit's did.
    #[test]
    fn the_place_macros_want_a_variable() {
        check(&[
            ("(let ((l '(2))) (push 1 l) l)", "(1 2)"),
            ("(let ((l '(1 2))) (list (pop l) l))", "(1 (2))"),
            ("(let ((n 1)) (incf n 10))", "11"),
            ("(let ((n 5)) (decf n))", "4"),
        ]);
        for source in [
            "(let ((l '(1))) (push 0 (car l)))",
            "(pop (cdr x))",
            "(incf (car l))",
            "(decf 5)",
        ] {
            assert!(
                condition(source).starts_with("(wrong-type-argument symbolp"),
                "{source}"
            );
        }
    }

    // ---------------------------------------------------------- R2: lists

    #[test]
    fn cadr_and_its_kin_and_the_safe_accessors() {
        check(&[
            ("(cadr '(a b c))", "b"),
            ("(cadr '(a))", "nil"),
            ("(cddr '(a b c))", "(c)"),
            ("(caar '((a b) c))", "a"),
            ("(cdar '((a b) c))", "(b)"),
            ("(cadr nil)", "nil"),
            ("(car-safe '(a b))", "a"),
            ("(car-safe 5)", "nil"),
            ("(car-safe nil)", "nil"),
            ("(cdr-safe '(a b))", "(b)"),
            ("(cdr-safe \"ab\")", "nil"),
        ]);
        assert!(signals("(cadr 5)", "wrong-type-argument"));
        assert!(signals("(cdar '(5))", "wrong-type-argument"));
    }

    #[test]
    fn butlast_leaves_the_last_n_out() {
        check(&[
            ("(butlast '(1 2 3))", "(1 2)"),
            ("(butlast '(1 2 3 4) 2)", "(1 2)"),
            ("(butlast '(1 2) 5)", "nil"),
            ("(butlast '(1 2 3) nil)", "(1 2)"),
            ("(setq l '(1 2 3)) (eq l (butlast l 0))", "t"),
            ("(setq l '(1 2 3)) (eq l (butlast l -1))", "t"),
            ("(butlast nil)", "nil"),
            ("(nbutlast '(1 2 3))", "(1 2)"),
            ("(setq l '(1 2 3)) (nbutlast l) l", "(1 2 3)"),
        ]);
        assert!(signals("(butlast 5)", "wrong-type-argument"));
        assert!(signals("(butlast '(1) 1.5)", "wrong-type-argument"));
    }

    #[test]
    fn copies_are_new_and_equal() {
        check(&[
            (
                "(setq l '(1 (2))) (list (equal l (copy-sequence l)) (eq l (copy-sequence l)))",
                "(t nil)",
            ),
            // The elements are shared.
            (
                "(setq l '(1 (2))) (eq (cadr l) (cadr (copy-sequence l)))",
                "t",
            ),
            (
                "(setq s \"ab\") (list (equal s (copy-sequence s)) (eq s (copy-sequence s)))",
                "(t nil)",
            ),
            (
                "(setq v (vector 1 2)) (list (equal v (copy-sequence v)) (eq v (copy-sequence v)))",
                "(t nil)",
            ),
            ("(copy-sequence nil)", "nil"),
            (
                "(setq l '(1 (2))) (eq (cadr l) (cadr (copy-tree l)))",
                "nil",
            ),
            ("(copy-tree '(1 (2 . 3) nil))", "(1 (2 . 3) nil)"),
            (
                "(setq v (vector (list 1))) (eq v (car (copy-tree (list v))))",
                "t",
            ),
            (
                "(setq v (vector (list 1))) (eq v (car (copy-tree (list v) t)))",
                "nil",
            ),
            ("(copy-tree (list (vector (list 1) 2)) t)", "([(1) 2])"),
            ("(copy-tree 'a)", "a"),
        ]);
        assert!(signals("(copy-sequence 5)", "wrong-type-argument"));
        assert!(signals("(copy-sequence '(1 2 . 3))", "wrong-type-argument"));
    }

    #[test]
    fn flatten_tree_and_mapcan() {
        check(&[
            (
                "(flatten-tree '(1 (2 . 3) nil (4 5 (6)) 7))",
                "(1 2 3 4 5 6 7)",
            ),
            ("(flatten-tree '((nil)))", "nil"),
            ("(flatten-tree 'a)", "(a)"),
            ("(flatten-tree nil)", "nil"),
            (
                "(mapcan (lambda (x) (and (numberp x) (list x))) '(a 1 b nil 3 c 4))",
                "(1 3 4)",
            ),
            ("(mapcan 'list (vector 1 2))", "(1 2)"),
            ("(mapcan (lambda (x) (list x x)) \"ab\")", "(97 97 98 98)"),
            (
                "(mapcan (lambda (x) (if (= x 2) 'end (list x))) '(1 2))",
                "(1 . end)",
            ),
            ("(mapcan 'list nil)", "nil"),
        ]);
        assert!(signals(
            "(mapcan (lambda (x) 5) '(1 2))",
            "wrong-type-argument"
        ));
    }

    #[test]
    fn a_deep_tree_is_copied_and_flattened_without_the_native_stack() {
        let deep = "(setq x nil) (dotimes (i 50000) (setq x (list x 1)))";
        check(&[
            (&format!("{deep} (length (flatten-tree x))"), "50000"),
            (&format!("{deep} (equal x (copy-tree x))"), "t"),
        ]);
    }

    #[test]
    fn searches_by_cdr_and_by_text() {
        let trees = "'((pine . cones) (oak . acorns) (maple . seeds))";
        check(&[
            (&format!("(rassq 'acorns {trees})"), "(oak . acorns)"),
            (&format!("(rassq 'spores {trees})"), "nil"),
            ("(rassq \"a\" '((1 . \"a\")))", "nil"),
            ("(rassoc \"a\" '(x (1 . \"a\")))", "(1 . \"a\")"),
            ("(assoc-default \"b\" '((\"a\" . 1) (\"b\" . 2)))", "2"),
            ("(assoc-default 'b '(a b c) nil 'yes)", "yes"),
            ("(assoc-default 'b '(a b c))", "nil"),
            ("(assoc-default 'z '(a b))", "nil"),
            // The element first, then KEY.
            (
                "(assoc-default 3 '((1 . a) (5 . b)) (lambda (elt key) (> elt key)))",
                "b",
            ),
            ("(assoc-string \"foo\" '((\"Foo\" . 1)) t)", "(\"Foo\" . 1)"),
            ("(assoc-string \"foo\" '((\"Foo\" . 1)))", "nil"),
            ("(assoc-string 'b '(a b c))", "b"),
            ("(assoc-string \"b\" '(1 (b . 2)))", "(b . 2)"),
            (
                "(member-ignore-case \"B\" '(\"a\" b \"b\" \"c\"))",
                "(\"b\" \"c\")",
            ),
            ("(member-ignore-case \"z\" '(\"a\"))", "nil"),
            ("(member-ignore-case \"Ä\" '(\"ä\"))", "(\"ä\")"),
        ]);
        assert!(signals("(assoc-string 5 '(\"a\"))", "wrong-type-argument"));
        assert!(signals(
            "(member-ignore-case 'b '(\"b\"))",
            "wrong-type-argument"
        ));
        assert!(signals("(rassq 1 5)", "wrong-type-argument"));
    }

    #[test]
    fn the_shape_of_a_list() {
        check(&[
            ("(proper-list-p '(a b c))", "3"),
            ("(proper-list-p nil)", "0"),
            ("(proper-list-p '(a b . c))", "nil"),
            ("(proper-list-p 5)", "nil"),
            ("(safe-length '(a b . c))", "2"),
            ("(safe-length nil)", "0"),
            ("(safe-length 5)", "0"),
            ("(ensure-list '(a b))", "(a b)"),
            ("(ensure-list nil)", "nil"),
            ("(ensure-list \"x\")", "(\"x\")"),
        ]);
    }

    #[test]
    fn the_list_walks_are_paid_for() {
        let long = "(number-sequence 1 10000)";
        for source in [
            format!("(butlast {long})"),
            format!("(copy-sequence {long})"),
            format!("(copy-tree {long})"),
            format!("(flatten-tree {long})"),
            format!("(mapcan 'list {long})"),
            // Written out, so that only the search is paid for.
            format!("(rassq 0 '({}))", "1 ".repeat(20_000)),
            format!("(rassq 0 '({}))", "(1 . 1) ".repeat(20_000)),
            format!("(member-ignore-case \"x\" '({}))", "1 ".repeat(20_000)),
            format!("(member-ignore-case \"x\" '({}))", "\"a\" ".repeat(20_000)),
            format!("(proper-list-p {long})"),
            format!("(safe-length {long})"),
        ] {
            assert!(runs_out(&source, 15_000), "{source}");
        }
    }

    // ----------------------------------------------- R3: seq- and cl- functions

    const ODD: &str = "(lambda (x) (= (% x 2) 1))";

    #[test]
    fn seq_remove_every_count_and_uniq() {
        check(&[
            (&format!("(seq-remove {ODD} (vector 1 2 3 4 5))"), "(2 4)"),
            ("(seq-remove 'numberp \"ab\")", "nil"),
            ("(seq-every-p 'numberp (vector 2 4 6))", "t"),
            ("(seq-every-p 'numberp '(2 a))", "nil"),
            ("(seq-every-p 'numberp nil)", "t"),
            ("(seq-count (lambda (n) (> n 0)) (vector -1 2 0 3 -2))", "2"),
            ("(seq-count 'numberp \"ab\")", "2"),
            ("(seq-uniq '(1 2 2 1 3))", "(1 2 3)"),
            ("(seq-uniq '(\"a\" \"b\" \"a\"))", "(\"a\" \"b\")"),
            ("(seq-uniq \"abca\")", "(97 98 99)"),
            (
                "(seq-uniq '(1 2 3 4) (lambda (kept next) (= (% kept 2) (% next 2))))",
                "(1 2)",
            ),
            // An element already kept first, as seq.el calls TESTFN.
            (
                "(seq-uniq '(1 2 3) (lambda (kept next) (< kept next)))",
                "(1)",
            ),
        ]);
        // A predicate that stops being called once the answer is known.
        check(&[(
            "(setq calls 0) (seq-every-p (lambda (x) (setq calls (1+ calls)) nil) '(1 2 3)) calls",
            "1",
        )]);
    }

    #[test]
    fn seq_position_and_seq_contains_p() {
        check(&[
            ("(seq-position '(a b c) 'b)", "1"),
            ("(seq-position '(a b c) 'd)", "nil"),
            ("(seq-position \"abc\" 99)", "2"),
            ("(seq-position '(\"a\" \"b\") \"b\")", "1"),
            (
                "(seq-position '(1 5 9) 4 (lambda (elt item) (> elt item)))",
                "1",
            ),
            ("(seq-contains-p '(symbol1 symbol2) 'symbol1)", "t"),
            ("(seq-contains-p '(1 2) 3)", "nil"),
            (
                "(seq-contains-p '(1 5) 4 (lambda (elt item) (and (> elt item) 'yes)))",
                "yes",
            ),
        ]);
    }

    #[test]
    fn seq_take_drop_and_subseq_keep_the_kind() {
        check(&[
            ("(seq-take '(1 2 3 4) 3)", "(1 2 3)"),
            ("(seq-take (vector 1 2 3 4) 2)", "[1 2]"),
            ("(seq-take \"abc\" 2)", "ab"),
            ("(seq-take \"abc\" 0)", ""),
            ("(seq-take '(1 2) -1)", "nil"),
            ("(seq-take '(1 2) 9)", "(1 2)"),
            ("(seq-drop (vector 1 2 3 4 5 6) 3)", "[4 5 6]"),
            ("(seq-drop \"hello world\" -4)", "hello world"),
            ("(seq-drop '(1 2) 9)", "nil"),
            ("(setq l '(1 2)) (eq l (seq-drop l 0))", "t"),
            ("(seq-subseq '(1 2 3 4 5) 1)", "(2 3 4 5)"),
            ("(seq-subseq (vector 1 2 3 4 5) 1 3)", "[2 3]"),
            ("(seq-subseq (vector 1 2 3 4 5) -3 -1)", "[3 4]"),
            ("(seq-subseq \"hello\" -3)", "llo"),
            ("(seq-subseq '(1 2) 2)", "nil"),
            ("(seq-subseq '(1 2) 0 nil)", "(1 2)"),
        ]);
        for source in [
            "(seq-subseq '(1 2) 3)",
            "(seq-subseq '(1 2) 0 3)",
            "(seq-subseq '(1 2) -3)",
            "(seq-subseq '(1 2 3) 2 1)",
        ] {
            assert!(signals(source, "args-out-of-range"), "{source}");
        }
    }

    #[test]
    fn seq_sort_max_min_elt_and_length() {
        check(&[
            ("(seq-sort '> (vector 2 1 4))", "[4 2 1]"),
            ("(seq-sort '< '(3 1 2))", "(1 2 3)"),
            ("(seq-sort '< \"cba\")", "abc"),
            ("(setq l '(3 1)) (seq-sort '< l) l", "(3 1)"),
            (
                "(seq-sort (lambda (a b) (< (car a) (car b))) '((2 a) (1 b) (2 c)))",
                "((1 b) (2 a) (2 c))",
            ),
            ("(seq-max (vector 1 3 2))", "3"),
            ("(seq-min '(2 1 3))", "1"),
            ("(seq-max \"abc\")", "99"),
            ("(seq-max '(-1 -5))", "-1"),
            ("(seq-min '(-1 -5))", "-5"),
            ("(seq-elt (vector 1 2 3 4) 2)", "3"),
            ("(seq-elt '(a b c) 1)", "b"),
            ("(seq-elt \"abc\" 0)", "97"),
            ("(seq-elt '(1) 5)", "nil"),
            ("(seq-elt nil 0)", "nil"),
            ("(seq-length (vector 1 2 3 4))", "4"),
            ("(seq-length \"àbc\")", "3"),
            ("(seq-length '(1 2))", "2"),
        ]);
        assert!(signals("(seq-max nil)", "wrong-number-of-arguments"));
        assert!(signals("(seq-max '(1 a))", "wrong-type-argument"));
        assert!(signals("(seq-elt (vector 1) 5)", "args-out-of-range"));
        assert!(signals("(seq-elt \"a\" 1)", "args-out-of-range"));
        assert!(signals("(seq-elt '(1) -1)", "args-out-of-range"));
        assert!(signals("(seq-length 5)", "wrong-type-argument"));
    }

    #[test]
    fn cl_remove_if_with_each_keyword() {
        check(&[
            (&format!("(cl-remove-if {ODD} '(1 2 3 4))"), "(2 4)"),
            (&format!("(cl-remove-if-not {ODD} '(1 2 3 4))"), "(1 3)"),
            (
                &format!("(cl-remove-if {ODD} '(1 2 3 4) :count 1)"),
                "(2 3 4)",
            ),
            (
                &format!("(cl-remove-if {ODD} '(1 2 3 4) :count 1 :from-end t)"),
                "(1 2 4)",
            ),
            (
                &format!("(cl-remove-if {ODD} '(1 2 3 4) :count 0)"),
                "(1 2 3 4)",
            ),
            (
                &format!("(cl-remove-if {ODD} '(1 2 3 4) :start 1)"),
                "(1 2 4)",
            ),
            (
                &format!("(cl-remove-if {ODD} '(1 2 3 4) :end 2)"),
                "(2 3 4)",
            ),
            (
                &format!("(cl-remove-if {ODD} '(1 2 3 4) :start 1 :end 2)"),
                "(1 2 3 4)",
            ),
            (
                &format!("(cl-remove-if {ODD} '((1 a) (2 b)) :key 'car)"),
                "((2 b))",
            ),
            (&format!("(cl-remove-if {ODD} (vector 1 2 3))"), "[2]"),
            (&format!("(cl-remove-if {ODD} \"abc\")"), "b"),
            (
                &format!("(cl-remove-if-not {ODD} (vector 1 2 3) :count 1)"),
                "[1 3]",
            ),
            // A keyword given twice counts the first time.
            (
                &format!("(cl-remove-if {ODD} '(1 2 3) :count 1 :count 2)"),
                "(2 3)",
            ),
            ("(setq l '(1 2)) (cl-remove-if 'numberp l) l", "(1 2)"),
        ]);
        assert_eq!(
            condition("(cl-remove-if 'identity '(1) :test 'eq)"),
            "(error \"Bad keyword argument :test\")"
        );
        assert!(signals("(cl-remove-if 'identity '(1) 5 6)", "error"));
        // As cl-seq.el takes them: past the end is the end, and START
        // past END removes nothing; a negative index is refused.
        check(&[
            ("(cl-remove-if 'identity '(1 2) :start 3)", "(1 2)"),
            (
                "(cl-remove-if 'identity (vector 1 2) :start 2 :end 1)",
                "[1 2]",
            ),
            ("(cl-remove-if 'identity '(1 2 3) :end 5)", "nil"),
            ("(cl-remove-if 'identity '(1 2 3) :start 1 :end nil)", "(1)"),
        ]);
        assert_eq!(
            condition("(cl-remove-if 'identity (vector 1 2 3) :start -1)"),
            "(args-out-of-range [1 2 3] -1)"
        );
        assert!(signals(
            "(cl-remove-if 'identity '(1 2) :start 1.5)",
            "wrong-type-argument"
        ));
        assert!(signals(
            "(cl-remove-if 'identity)",
            "wrong-number-of-arguments"
        ));
    }

    #[test]
    fn cl_find_if_and_cl_position() {
        check(&[
            ("(cl-find-if 'stringp '(1 \"a\" \"b\"))", "a"),
            ("(cl-find-if 'stringp '(1 \"a\" \"b\") :from-end t)", "b"),
            ("(cl-find-if 'stringp '(1 \"a\" \"b\") :start 2)", "b"),
            ("(cl-find-if 'stringp '(1 \"a\" \"b\") :end 1)", "nil"),
            // The element, not what :key made of it.
            ("(cl-find-if 'numberp '((a) (1)) :key 'car)", "(1)"),
            ("(cl-position 'b '(a b c b))", "1"),
            ("(cl-position 'b '(a b c b) :from-end t)", "3"),
            ("(cl-position 'b '(a b c b) :start 2)", "3"),
            ("(cl-position 'b '(a b c b) :end 1)", "nil"),
            ("(cl-position 'b '(a b) :start 3)", "nil"),
            ("(cl-position 'b '(a b) :end 5 :from-end t)", "1"),
            ("(cl-find-if 'identity '(1 2 3) :end 5 :from-end t)", "3"),
            ("(cl-find-if 'identity '(1 2) :start 2 :end 1)", "nil"),
            ("(cl-position \"b\" '(\"a\" \"b\"))", "nil"),
            ("(cl-position \"b\" '(\"a\" \"b\") :test 'equal)", "1"),
            ("(cl-position 'a '(a a b) :test-not 'eq)", "2"),
            ("(cl-position 2 '((1 x) (2 y)) :key 'car)", "1"),
            ("(cl-position 98 \"abc\")", "1"),
            // ITEM first, then the element.
            (
                "(cl-position 3 '(1 5 9) :test (lambda (item elt) (< item elt)))",
                "1",
            ),
        ]);
        assert_eq!(
            condition("(cl-position 1 '(1) :test 'eq :test-not 'eq)"),
            "(error \"Both :test and :test-not specified\")"
        );
        assert!(signals("(cl-find-if 'identity '(1) :count 1)", "error"));
    }

    #[test]
    fn cl_reduce_from_either_end() {
        check(&[
            ("(cl-reduce '+ '(1 2 3))", "6"),
            ("(cl-reduce 'list '(1 2 3 4))", "(((1 2) 3) 4)"),
            ("(cl-reduce 'list '(1 2 3 4) :from-end t)", "(1 (2 (3 4)))"),
            ("(cl-reduce 'list '(1 2) :initial-value 0)", "((0 1) 2)"),
            (
                "(cl-reduce 'list '(1 2) :initial-value 0 :from-end t)",
                "(1 (2 0))",
            ),
            ("(cl-reduce '+ nil)", "0"),
            ("(cl-reduce '+ nil :initial-value 10)", "10"),
            ("(cl-reduce 'list '(1))", "1"),
            ("(cl-reduce '+ '((1) (2)) :key 'car)", "3"),
            // The initial value does not go through :key.
            (
                "(cl-reduce 'list '((1)) :key 'car :initial-value '(0))",
                "((0) 1)",
            ),
            ("(cl-reduce '+ '(1 2 3 4) :start 1 :end 3)", "5"),
            ("(cl-reduce '+ (vector 1 2))", "3"),
            ("(cl-reduce 'max \"abc\")", "99"),
            ("(cl-reduce 'list '(1 2) :initial-value nil)", "((nil 1) 2)"),
        ]);
        assert!(signals("(cl-reduce '+ '(1) :test 'eq)", "error"));
        // Through seq-subseq: a negative index counts from the end, and one
        // outside the sequence is an error.
        check(&[
            ("(cl-reduce '+ '(1 2 3) :start -1)", "3"),
            ("(cl-reduce '+ '(1 2 3) :end -1)", "3"),
            ("(cl-reduce '+ '(1 2 3) :start 3)", "0"),
        ]);
        assert_eq!(
            condition("(cl-reduce '+ '(1 2 3) :start -5)"),
            "(error \"Start index out of bounds: -5\")"
        );
        assert_eq!(
            condition("(cl-reduce '+ '(1 2 3) :start 4)"),
            "(error \"Start index out of bounds: 4\")"
        );
        assert_eq!(
            condition("(cl-reduce '+ '(1 2) :end 5)"),
            "(error \"End index out of bounds: 5\")"
        );
        assert_eq!(
            condition("(cl-reduce '+ '(1 2 3) :start 2 :end 1)"),
            "(error \"End index out of bounds: 1\")"
        );
    }

    #[test]
    fn cl_some_and_cl_every_walk_sequences_in_step() {
        check(&[
            ("(cl-some 'numberp '(a 1))", "t"),
            (
                "(cl-some (lambda (x) (and (numberp x) (* 2 x))) '(a 3 4))",
                "6",
            ),
            ("(cl-some 'numberp nil)", "nil"),
            (
                "(cl-some (lambda (a b) (and (> a b) a)) '(1 5 2) '(2 3 4))",
                "5",
            ),
            ("(cl-some (lambda (a b) (> a b)) '(1 5) '(2))", "nil"),
            ("(cl-every 'numberp '(1 2))", "t"),
            ("(cl-every 'numberp '(1 a))", "nil"),
            ("(cl-every 'numberp nil)", "t"),
            ("(cl-every '< '(1 2) '(3 4))", "t"),
            ("(cl-every '< '(1 9) (vector 3 4))", "nil"),
            ("(cl-every '< '(1 9) '(3))", "t"),
            ("(cl-some '= \"ab\" '(97))", "t"),
        ]);
        assert!(signals("(cl-some 'identity)", "wrong-number-of-arguments"));
    }

    #[test]
    fn the_seq_and_cl_walks_are_paid_for() {
        let ones = format!("'({})", "1 ".repeat(20_000));
        for source in [
            format!("(seq-count 'stringp {ones})"),
            format!("(seq-uniq {ones})"),
            format!("(seq-position {ones} 2)"),
            format!("(seq-contains-p {ones} 2)"),
            format!("(seq-take {ones} 20000)"),
            format!("(seq-drop {ones} 1)"),
            format!("(seq-subseq {ones} 1)"),
            format!("(seq-max {ones})"),
            format!("(seq-length {ones})"),
            format!("(seq-elt {ones} 19999)"),
            format!("(seq-elt \"{}\" 19999)", "a".repeat(20_000)),
            format!("(seq-length \"{}\")", "a".repeat(20_000)),
            format!("(cl-position 2 {ones})"),
            format!("(cl-remove-if 'stringp {ones})"),
            format!("(cl-find-if 'stringp {ones})"),
            format!("(cl-every 'numberp {ones})"),
            format!("(cl-reduce 'max {ones})"),
        ] {
            assert!(runs_out(&source, 15_000), "{}", &source[..40]);
        }
    }

    // -------------------------------------------------------- R4: strings

    #[test]
    fn empty_blank_and_lines() {
        check(&[
            ("(string-empty-p \"\")", "t"),
            ("(string-empty-p \" \")", "nil"),
            ("(string-blank-p \" \\t\\n\\r\")", "0"),
            ("(string-blank-p \"\")", "0"),
            ("(string-blank-p \" a\")", "nil"),
            ("(string-lines \"a\\nb\\n\")", "(\"a\" \"b\")"),
            ("(string-lines \"a\\nb\")", "(\"a\" \"b\")"),
            ("(string-lines \"a\\n\\nb\")", "(\"a\" \"\" \"b\")"),
            ("(string-lines \"a\\n\\nb\" t)", "(\"a\" \"b\")"),
            ("(string-lines \"a\\nb\" nil t)", "(\"a\\n\" \"b\")"),
            ("(string-lines \"a\\n\\n\" t t)", "(\"a\\n\")"),
            ("(string-lines \"\\n\\na\" t t)", "(\"a\")"),
            (
                "(string-lines \"a\\n\\nb\\n\" nil t)",
                "(\"a\\n\" \"\\n\" \"b\\n\")",
            ),
            ("(string-lines \"\")", "(\"\")"),
            ("(string-lines \"\" t)", "nil"),
            ("(string-lines \"\\n\")", "(\"\")"),
            ("(string-lines \"\\n\" t)", "nil"),
            ("(string-lines \"\\nà\")", "(\"\" \"à\")"),
        ]);
        check(&[
            ("(string-empty-p nil)", "nil"),
            ("(string-empty-p 'a)", "nil"),
        ]);
        assert!(signals("(string-empty-p 5)", "wrong-type-argument"));
        assert!(signals("(string-blank-p nil)", "wrong-type-argument"));
    }

    #[test]
    fn prefixes_reversal_and_codes() {
        check(&[
            ("(string-remove-prefix \"foo-\" \"foo-bar\")", "bar"),
            ("(string-remove-prefix \"x\" \"foo\")", "foo"),
            (
                "(setq s \"foo\") (eq s (string-remove-prefix \"x\" s))",
                "t",
            ),
            ("(string-remove-suffix \".el\" \"init.el\")", "init"),
            ("(string-remove-suffix \".el\" \"init\")", "init"),
            ("(string-reverse \"àbc\")", "cbà"),
            ("(string-to-list \"ab\")", "(97 98)"),
            ("(string-to-list \"\")", "nil"),
            ("(string-to-vector \"aé\")", "[97 233]"),
            ("(string-equal \"foo\" \"foo\")", "t"),
            ("(string-equal \"foo\" \"Foo\")", "nil"),
            ("(string-greaterp \"b\" \"a\")", "t"),
            ("(string-greaterp \"a\" \"b\")", "nil"),
            ("(string-greaterp \"a\" \"a\")", "nil"),
            ("(substring-no-properties \"hello\" 1 3)", "el"),
            ("(substring-no-properties \"hello\")", "hello"),
        ]);
    }

    /// Names in the order GNU sort -V gives them (coreutils 9.4, C
    /// locale), which compares with the same gnulib function Emacs calls.
    const VERSION_ORDER: [&str; 33] = [
        "",
        ".",
        "..",
        ".hidden",
        "~1",
        "001",
        "1",
        "1.~",
        "01a",
        "1a",
        "1.0~rc1",
        "1.0",
        "1.0a",
        "1.0.1",
        "Z",
        "a~",
        "a",
        "a010",
        "a10",
        "abc",
        "abc.tar",
        "abc.x9",
        "abc.x10",
        "b",
        "foo1.9",
        "foo1.10",
        "foo2.png",
        "foo12.png",
        "v1.2-3",
        "v1.2-10",
        "x.tar.gz",
        "x-1.tar.gz",
        "x-1.2.tar.gz",
    ];

    #[test]
    fn string_version_lessp_sorts_as_sort_v_does() {
        // Equal as versions; sort -V breaks the tie by the bytes.
        let same = [("001", "1"), ("01a", "1a"), ("a010", "a10")];
        for (i, a) in VERSION_ORDER.iter().enumerate() {
            for b in &VERSION_ORDER[i + 1..] {
                let less = shown(&format!("(string-version-lessp {a:?} {b:?})"));
                let more = shown(&format!("(string-version-lessp {b:?} {a:?})"));
                let expected = if same.contains(&(a, b)) { "nil" } else { "t" };
                assert_eq!(less, expected, "{a:?} before {b:?}");
                assert_eq!(more, "nil", "{b:?} not before {a:?}");
            }
        }
        check(&[
            ("(string-version-lessp \"foo2.png\" \"foo12.png\")", "t"),
            ("(string-version-lessp 'foo2 'foo12)", "t"),
        ]);
    }

    #[test]
    fn compare_strings_tells_where_they_differ() {
        check(&[
            ("(compare-strings \"abc\" nil nil \"abc\" nil nil)", "t"),
            ("(compare-strings \"abc\" nil nil \"abd\" nil nil)", "-3"),
            ("(compare-strings \"abd\" nil nil \"abc\" nil nil)", "3"),
            ("(compare-strings \"ab\" nil nil \"abc\" nil nil)", "-3"),
            ("(compare-strings \"abc\" nil nil \"ab\" nil nil)", "3"),
            ("(compare-strings \"xbc\" nil nil \"abc\" nil nil)", "1"),
            ("(compare-strings \"ABC\" 0 2 \"abx\" 0 2 t)", "t"),
            ("(compare-strings \"ABC\" 0 2 \"abx\" 0 2)", "-1"),
            ("(compare-strings \"abc\" 1 nil \"bc\" nil nil)", "t"),
            // An END past the string is its length.
            ("(compare-strings \"abc\" 0 99 \"abc\" 0 nil)", "t"),
            ("(compare-strings \"\" nil nil \"\" nil nil)", "t"),
        ]);
        // A negative index counts from the end, as Emacs takes it.
        check(&[
            ("(compare-strings \"abc\" -1 nil \"a\" nil nil)", "1"),
            ("(compare-strings \"abc\" -2 nil \"bc\" nil nil)", "t"),
            ("(compare-strings \"abc\" 0 -1 \"ab\" nil nil)", "t"),
        ]);
        for (source, data) in [
            (
                "(compare-strings \"abc\" 5 nil \"a\" nil nil)",
                "(args-out-of-range \"abc\" 5 nil)",
            ),
            (
                "(compare-strings \"abc\" 5 99 \"a\" nil nil)",
                "(args-out-of-range \"abc\" 5 3)",
            ),
            (
                "(compare-strings \"abc\" -5 nil \"a\" nil nil)",
                "(args-out-of-range \"abc\" -5 nil)",
            ),
            (
                "(compare-strings \"abc\" 2 1 \"a\" nil nil)",
                "(args-out-of-range \"abc\" 2 1)",
            ),
            (
                "(compare-strings \"a\" nil nil \"abc\" 4 nil)",
                "(args-out-of-range \"abc\" 4 nil)",
            ),
        ] {
            assert_eq!(condition(source), data, "{source}");
        }
        assert!(signals(
            "(compare-strings \"abc\" 1.5 nil \"a\" nil nil)",
            "wrong-type-argument"
        ));
    }

    #[test]
    fn string_distance_counts_the_edits() {
        check(&[
            ("(string-distance \"kitten\" \"sitting\")", "3"),
            ("(string-distance \"\" \"abc\")", "3"),
            ("(string-distance \"abc\" \"\")", "3"),
            ("(string-distance \"abc\" \"abc\")", "0"),
            ("(string-distance \"flaw\" \"lawn\")", "2"),
            ("(string-distance \"à\" \"a\")", "1"),
            ("(string-distance \"à\" \"a\" t)", "2"),
        ]);
    }

    #[test]
    fn capitalize_and_upcase_initials() {
        check(&[
            ("(capitalize \"the cat in the hat\")", "The Cat In The Hat"),
            (
                "(capitalize \"THE 77TH-HATTED CAT\")",
                "The 77th-Hatted Cat",
            ),
            ("(capitalize \"élan VITAL\")", "Élan Vital"),
            ("(capitalize 97)", "65"),
            ("(upcase-initials \"the CAT in hAt\")", "The CAT In HAt"),
            ("(upcase-initials \"\")", ""),
            ("(upcase-initials 98)", "66"),
        ]);
        assert!(signals("(capitalize 'a)", "wrong-type-argument"));
    }

    #[test]
    fn the_string_walks_are_paid_for() {
        let text = "a ".repeat(10_000);
        for source in [
            format!("(string-blank-p \"{text}\")"),
            format!("(string-lines \"{text}\")"),
            format!("(string-reverse \"{text}\")"),
            format!("(string-to-list \"{text}\")"),
            format!("(string-to-vector \"{text}\")"),
            format!("(string-remove-prefix \"a\" \"{text}\")"),
            format!("(string-version-lessp \"{text}\" \"{text}\")"),
            format!("(compare-strings \"{text}\" nil nil \"{text}\" nil nil)"),
            format!("(capitalize \"{text}\")"),
            format!(
                "(string-distance \"{}\" \"{}\")",
                "a".repeat(600),
                "b".repeat(600)
            ),
        ] {
            assert!(runs_out(&source, 15_000), "{}", &source[..30]);
        }
    }

    // ----------------------------------- R5: errors, numbers and symbols

    #[test]
    fn rounding_a_quotient_uses_the_exact_one() {
        // The values Emacs 29 gives.
        check(&[
            ("(floor 7 2)", "3"),
            ("(floor -7 2)", "-4"),
            ("(floor 7 -2)", "-4"),
            ("(ceiling 7 2)", "4"),
            ("(ceiling -7 2)", "-3"),
            ("(ceiling 7 -2)", "-3"),
            ("(truncate -7 2)", "-3"),
            ("(truncate 7 -2)", "-3"),
            ("(truncate -7 -2)", "3"),
            ("(floor 6 3)", "2"),
            ("(ceiling 6 3)", "2"),
            ("(truncate -6 3)", "-2"),
            ("(round 7 -3)", "-2"),
            ("(round -7 3)", "-2"),
            ("(round 1 4)", "0"),
            ("(round 3 4)", "1"),
            ("(floor 7 2.0)", "3"),
            ("(floor 1.5 0.5)", "3"),
            ("(floor 0.3 0.1)", "2"),
            ("(floor 7 nil)", "7"),
            // (/ 1 0.1) is 10, but 0.1 is a little more than a tenth.
            ("(floor 1 0.1)", "9"),
            ("(ceiling 1 0.1)", "10"),
            ("(truncate 1 0.1)", "9"),
            ("(round 1 0.1)", "10"),
            ("(floor -1 0.1)", "-10"),
            ("(ceiling -1 0.1)", "-9"),
            ("(truncate -1 0.1)", "-9"),
            ("(round -1 0.1)", "-10"),
            ("(floor -1 3)", "-1"),
            ("(ceiling -1 3)", "0"),
            // A finite number over an infinite one is 0, as Emacs says.
            ("(ceiling -1 (* 1e308 10))", "0"),
            ("(floor -1 (* 1e308 10))", "0"),
        ]);
        // Halfway, away from zero, as with one argument; Emacs takes the
        // even one.
        check(&[
            ("(list (round 5 2) (round 2.5))", "(3 3)"),
            ("(list (round -5 2) (round -2.5))", "(-3 -3)"),
            ("(list (round 1 2) (round -1 2))", "(1 -1)"),
            ("(round 7 2)", "4"),
        ]);
        assert_eq!(condition("(floor 1 0)"), condition("(mod 1 0)"));
        assert!(signals("(round 1 0.0)", "runtime-error"));
        assert!(signals("(floor 7 2 3)", "wrong-number-of-arguments"));
        assert!(signals("(floor 7 'a)", "wrong-type-argument"));
    }

    #[test]
    fn natnump_wants_a_whole_number_not_below_zero() {
        check(&[
            ("(natnump 0)", "t"),
            ("(natnump 5)", "t"),
            ("(natnump -1)", "nil"),
            ("(natnump 1.5)", "nil"),
            ("(natnump 'a)", "nil"),
            ("(natnump \"1\")", "nil"),
        ]);
    }

    /// One test for every use of `random`: its sequence is the process`s.
    #[test]
    fn random_stays_below_its_limit_and_follows_a_seed() {
        check(&[
            ("(random 1)", "0"),
            (
                "(let ((ok t)) (dotimes (i 300) \
                 (let ((n (random 7))) (unless (and (natnump n) (< n 7)) (setq ok nil)))) ok)",
                "t",
            ),
            (
                "(let ((seen nil)) (dotimes (i 200) (setq seen (cons (random 2) seen))) \
                 (list (if (memq 0 seen) t nil) (if (memq 1 seen) t nil)))",
                "(t t)",
            ),
            (
                "(let ((n (random 9007199254740992))) (and (natnump n) (< n 9007199254740992)))",
                "t",
            ),
            (
                "(let ((ok t)) (dolist (n (list (random) (random t) (random 1.5) (random nil))) \
                 (unless (and (= n (floor n)) (<= (abs n) 9007199254740992)) (setq ok nil))) ok)",
                "t",
            ),
            (
                "(equal (progn (random \"abc\") (list (random 100) (random 1000))) \
                        (progn (random \"abc\") (list (random 100) (random 1000))))",
                "t",
            ),
            (
                "(equal (progn (random \"abc\") (list (random 1000) (random 1000))) \
                        (progn (random \"abd\") (list (random 1000) (random 1000))))",
                "nil",
            ),
        ]);
        assert_eq!(condition("(random 0)"), "(args-out-of-range 0)");
        assert_eq!(condition("(random -1)"), "(args-out-of-range -1)");
        assert!(signals("(random 1 2)", "wrong-number-of-arguments"));
    }

    #[test]
    fn user_error_ignore_and_always() {
        check(&[
            (
                "(condition-case e (user-error \"No %s\" 'key) (user-error e))",
                "(user-error \"No key\")",
            ),
            (
                "(condition-case e (user-error \"x\") (error (car e)))",
                "user-error",
            ),
            (
                "(condition-case e (user-error \"x\") (wrong-type-argument 1) (t 2))",
                "2",
            ),
            ("(ignore)", "nil"),
            ("(ignore 1 2)", "nil"),
            ("(always)", "t"),
            ("(always nil)", "t"),
            ("(funcall 'always 1 2)", "t"),
        ]);
    }

    #[test]
    fn set_assigns_the_variable_its_argument_names() {
        check(&[
            ("(set 'zz-set-a 3) zz-set-a", "3"),
            ("(set (intern \"zz-set-b\") 4)", "4"),
            (
                "(set (intern \"zz-set-c\") 4) (symbol-value 'zz-set-c)",
                "4",
            ),
            ("(let ((x 1)) (set 'x 2) x)", "2"),
            ("(setq x 0) (let ((x 1)) (set 'x 2)) x", "0"),
            ("(let ((y 1)) (set 'zz-set-d 5)) zz-set-d", "5"),
        ]);
        assert_eq!(condition("(set nil 1)"), "(setting-constant nil)");
        assert_eq!(condition("(set t 1)"), "(setting-constant t)");
        assert_eq!(condition("(set :k 1)"), "(setting-constant :k)");
        assert!(signals("(set 5 1)", "wrong-type-argument"));
        assert!(signals("(set 'a)", "wrong-number-of-arguments"));
    }

    #[test]
    fn intern_soft_and_gensym() {
        check(&[
            ("(intern-soft \"car\")", "car"),
            ("(intern-soft \"zz-never-seen-by-the-reader\")", "nil"),
            ("(intern-soft 'foo)", "foo"),
            (
                "(intern \"zz-seen-now\") (intern-soft \"zz-seen-now\")",
                "zz-seen-now",
            ),
            ("(symbolp (gensym))", "t"),
            ("(eq (gensym) (gensym))", "nil"),
            ("(substring (symbol-name (gensym \"zzq\")) 0 3)", "zzq"),
            ("(substring (symbol-name (gensym 'zzr)) 0 3)", "zzr"),
            ("(substring (symbol-name (gensym nil)) 0 1)", "g"),
            // The next name is in use, so gensym skips it.
            (
                "(let* ((a (gensym \"zzs\")) \
                        (n (string-to-number (substring (symbol-name a) 3))) \
                        (taken (intern (format \"zzs%d\" (1+ n))))) \
                   (eq (gensym \"zzs\") taken))",
                "nil",
            ),
        ]);
        assert!(signals("(intern-soft 5)", "wrong-type-argument"));
        assert!(signals("(gensym 5)", "wrong-type-argument"));
        assert!(runs_out(
            &format!("(intern-soft \"{}\")", "a".repeat(20_000)),
            15_000
        ));
    }
}
