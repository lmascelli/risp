//! Property lists, sequences, literal search and replacement, field layouts
//! of `format`, rounding, bits, and functions as values.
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

    /// The condition `source` signals, as a handler sees it: (SYMBOL . DATA).
    fn condition(source: &str) -> String {
        shown(&format!(
            "(condition-case e (list 'no-error {source}) (error e))"
        ))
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

    fn with_budget(source: &str, fuel: u32) -> Result<LispExp<Metered>, EvalError<Metered>> {
        let meter = Arc::new(FuelMeter::new(fuel));
        let _budget = meter.begin();
        run(source, &Metered(meter.clone()))
    }

    // ---------------------------------------------------------------- lists

    #[test]
    fn a_property_list_is_read_by_key() {
        check(&[
            ("(plist-get '(:a 1 :b 2) :b)", "2"),
            ("(plist-get '(:a 1 :b 2) :c)", "nil"),
            // A value equal to the key is not a key.
            ("(plist-get '(:a :b :b 2) :b)", "2"),
            ("(plist-get '(:a 1 :a 2) :a)", "1"),
            ("(plist-get nil :a)", "nil"),
            ("(plist-get '(:a) :a)", "nil"),
        ]);
        // As in Emacs, what is not a property list is read as far as it is
        // one, without an error.
        check(&[
            ("(plist-get 5 :a)", "nil"),
            ("(plist-get '(:a 1 . 2) :b)", "nil"),
            ("(plist-get '(:a 1 . 2) :a)", "1"),
        ]);
    }

    #[test]
    fn plist_put_returns_the_changed_list_and_leaves_its_argument() {
        check(&[
            ("(plist-put '(:a 1 :b 2 :c 3) :b 9)", "(:a 1 :b 9 :c 3)"),
            ("(plist-put '(:a 1) :b 2)", "(:a 1 :b 2)"),
            ("(plist-put nil :a 1)", "(:a 1)"),
            ("(setq p '(:a 1)) (plist-put p :a 2) p", "(:a 1)"),
        ]);
        assert!(condition("(plist-put '(:a) :b 1)").starts_with("(wrong-type-argument"));
    }

    #[test]
    fn alist_get_returns_the_cdr_or_the_default() {
        check(&[
            ("(alist-get 'b '((a . 1) (b . 2)))", "2"),
            ("(alist-get 'z '((a . 1)))", "nil"),
            ("(alist-get 'z '((a . 1)) 'none)", "none"),
            // An entry holding nil is an entry: the default is for no entry.
            ("(alist-get 'a '((a)) 'none)", "nil"),
            ("(alist-get \"a\" '((\"a\" . 1)))", "nil"),
        ]);
    }

    #[test]
    fn remove_and_delete_dups_keep_the_kind_and_the_order() {
        check(&[
            ("(remove 2 '(1 2 3 2))", "(1 3)"),
            ("(remove \"a\" '(\"a\" \"b\"))", "(\"b\")"),
            ("(remove 1 [1 2])", "[2]"),
            ("(remove 1 nil)", "nil"),
            ("(delete-dups '(b a b (1) c a (1)))", "(b a (1) c)"),
            ("(delete-dups [1 1 2])", "[1 2]"),
            ("(delete-dups nil)", "nil"),
            ("(setq l '(1 1)) (delete-dups l) l", "(1 1)"),
        ]);
    }

    #[test]
    fn a_dotted_list_is_refused_rather_than_cut_short() {
        for source in [
            "(remove 1 '(1 2 . 3))",
            "(delete-dups '(1 . 2))",
            "(seq-filter 'numberp '(1 . 2))",
            "(seq-reduce '+ '(1 . 2) 0)",
            "(take 2 '(1 . 2))",
        ] {
            assert!(
                condition(source).starts_with("(wrong-type-argument"),
                "{source}"
            );
        }
    }

    #[test]
    fn take_stops_at_the_count_or_at_the_end() {
        check(&[
            ("(take 2 '(a b c))", "(a b)"),
            ("(take 9 '(a b c))", "(a b c)"),
            ("(take 0 '(a b c))", "nil"),
            ("(take -1 '(a b c))", "nil"),
            ("(take 2 nil)", "nil"),
            ("(take 1 '(1 . 2))", "(1)"),
        ]);
        assert_eq!(
            condition("(take 1.5 '(a))"),
            "(wrong-type-argument integerp 1.5)"
        );
    }

    #[test]
    fn number_sequence_includes_the_end_it_reaches() {
        check(&[
            ("(number-sequence 1 4)", "(1 2 3 4)"),
            ("(number-sequence 1 4 2)", "(1 3)"),
            ("(number-sequence 9 2 -3)", "(9 6 3)"),
            ("(number-sequence 5 1)", "nil"),
            ("(number-sequence 3)", "(3)"),
            ("(number-sequence 3 nil 2)", "(3)"),
            ("(number-sequence 3 3 0)", "(3)"),
            // Not 0.1 added ten times, which would stop short of 1.
            ("(car (last (number-sequence 0 1 0.1)))", "1"),
        ]);
        assert_eq!(
            condition("(number-sequence 1 2 0)"),
            "(args-out-of-range 1 2 0)"
        );
        let endless = condition("(number-sequence 1 (* 1e308 10))");
        assert!(endless.starts_with("(wrong-type-argument"), "{endless}");
    }

    #[test]
    fn the_searches_take_lists_and_vectors_and_stop_when_they_find() {
        check(&[
            ("(seq-filter 'numberp '(1 a 2))", "(1 2)"),
            ("(seq-filter 'numberp [1 \"a\" 2])", "(1 2)"),
            ("(seq-find 'numberp [\"a\" 2 3])", "2"),
            ("(seq-find 'numberp '(a) 'none)", "none"),
            ("(seq-find 'null '(1 nil) 'none)", "nil"),
            (
                "(seq-some (lambda (n) (and (> n 1) (* n 10))) '(1 2 3))",
                "20",
            ),
            ("(seq-some 'numberp nil)", "nil"),
            (
                "(setq seen nil) (seq-find (lambda (n) (push n seen) (= n 2)) '(1 2 3)) seen",
                "(2 1)",
            ),
            (
                "(setq seen nil) (seq-some (lambda (n) (push n seen) (= n 2)) '(1 2 3)) seen",
                "(2 1)",
            ),
        ]);
    }

    #[test]
    fn seq_reduce_goes_from_left_to_right() {
        check(&[
            ("(seq-reduce '- '(1 2 3) 10)", "4"),
            (
                "(seq-reduce (lambda (all n) (cons n all)) [1 2 3] nil)",
                "(3 2 1)",
            ),
            ("(seq-reduce '+ nil 7)", "7"),
        ]);
    }

    #[test]
    fn an_error_in_a_callback_goes_through() {
        for source in [
            "(seq-filter (lambda (n) (throw 'out n)) '(1 2))",
            "(seq-find (lambda (n) (throw 'out n)) '(1 2))",
            "(seq-some (lambda (n) (throw 'out n)) '(1 2))",
            "(seq-reduce (lambda (all n) (throw 'out n)) '(1 2) 0)",
        ] {
            assert_eq!(shown(&format!("(catch 'out {source})")), "1", "{source}");
        }
    }

    // -------------------------------------------------------------- strings

    #[test]
    fn affixes_are_compared_literally() {
        check(&[
            ("(string-prefix-p \"foo\" \"foobar\")", "t"),
            ("(string-prefix-p \"foobar\" \"foo\")", "nil"),
            ("(string-prefix-p \"\" \"\")", "t"),
            ("(string-suffix-p \".rs\" \"main.rs\")", "t"),
            ("(string-suffix-p \"xrs\" \"main.rs\")", "nil"),
            ("(string-suffix-p \"\" \"a\")", "t"),
        ]);
    }

    #[test]
    fn string_search_counts_characters_from_the_beginning() {
        check(&[
            ("(string-search \"b\" \"abcabc\")", "1"),
            ("(string-search \"b\" \"abcabc\" 2)", "4"),
            ("(string-search \"z\" \"abc\")", "nil"),
            ("(string-search \"c\" \"èèc\")", "2"),
            ("(string-search \"è\" \"èbè\" 1)", "2"),
            ("(string-search \"\" \"abc\" 3)", "3"),
            ("(string-search \"a.c\" \"abc a.c\")", "4"),
        ]);
        assert_eq!(
            condition("(string-search \"a\" \"è\" 2)"),
            "(args-out-of-range \"è\" 2)"
        );
        assert_eq!(
            condition("(string-search \"a\" \"è\" -1)"),
            "(args-out-of-range \"è\" -1)"
        );
    }

    #[test]
    fn string_replace_replaces_every_occurrence_once() {
        check(&[
            ("(string-replace \"::\" \"/\" \"a::b::c\")", "a/b/c"),
            ("(string-replace \"a\" \"aa\" \"aba\")", "aabaa"),
            ("(string-replace \"aa\" \"b\" \"aaaaa\")", "bba"),
            ("(string-replace \"x\" \"\" \"xaxbx\")", "ab"),
            ("(string-replace \"x\" \"y\" \"abc\")", "abc"),
        ]);
        assert_eq!(
            condition("(string-replace \"\" \"x\" \"abc\")"),
            "(wrong-length-argument 0)"
        );
    }

    #[test]
    fn format_lays_its_fields_out() {
        check(&[
            ("(format \"%5d|%-5d|%05d\" 42 42 -42)", "   42|42   |-0042"),
            ("(format \"%x %X %04x\" 255 -171 10)", "ff -AB 000a"),
            (
                "(format \"%-4s|%4s|%.2s\" \"ab\" 'ab \"abcd\")",
                "ab  |  ab|ab",
            ),
            (
                "(format \"%.2f|%8.3f|%07.2f\" (/ 2 3) 1.5 -1.5)",
                "0.67|   1.500|-001.50",
            ),
            // Characters, not bytes; and text wider than its field is whole.
            ("(format \"%4s|%2s\" \"èè\" \"abc\")", "  èè|abc"),
            ("(format \"%5s\" '(1 2))", "(1 2)"),
            ("(format \"%-05d|\" 7)", "7    |"),
            ("(format \"%d %x\" -0.5 -0.5)", "0 0"),
        ]);
    }

    #[test]
    fn format_leaves_what_is_no_directive_as_it_was() {
        check(&[
            ("(format \"100% of %d\" 5)", "100% of 5"),
            ("(format \"%z %5z %5\")", "%z %5z %5"),
            ("(format \"%.3d %5%\")", "%.3d %5%"),
            ("(format \"%\")", "%"),
            ("(format \"%5%%d\" 1)", "%5%d"),
        ]);
    }

    #[test]
    fn format_bounds_a_field_and_charges_for_its_filling() {
        assert!(condition("(format \"%10001s\" \"a\")").starts_with("(runtime-error"));
        assert!(condition("(format \"%.99999999999999999999f\" 1)").starts_with("(runtime-error"));
        assert_eq!(shown("(length (format \"%.10000f\" 1))"), "10002");
        assert!(condition("(format \"%x\" 1e300)").starts_with("(wrong-type-argument"));
        let wide = "(format \"%9000s%9000s\" \"\" \"\")";
        assert_eq!(with_budget(wide, 10_000), Err(EvalError::OutOfFuel));
        assert!(with_budget(wide, 20_000).is_ok());
    }

    // -------------------------------------------------------------- numbers

    #[test]
    fn numbers_round_each_way() {
        check(&[
            ("(mapcar 'round '(2.4 2.5 -2.5 -2.4))", "(2 3 -3 -2)"),
            ("(mapcar 'ceiling '(2.1 2 -2.9))", "(3 2 -2)"),
            ("(mapcar 'truncate '(2.9 -2.9))", "(2 -2)"),
            // No negative zero comes out.
            (
                "(mapcar (lambda (f) (prin1-to-string (funcall f -0.2)))
                         '(round ceiling truncate))",
                "(\"0\" \"0\" \"0\")",
            ),
        ]);
    }

    #[test]
    fn powers_and_roots_refuse_what_is_no_number() {
        check(&[
            ("(sqrt 9)", "3"),
            ("(expt 2 10)", "1024"),
            ("(expt 2 -1)", "0.5"),
            ("(expt -2 3)", "-8"),
            ("(expt 10 15)", "1000000000000000"),
            ("(expt 0 0)", "1"),
        ]);
        for (source, why) in [
            ("(sqrt -1)", "square root"),
            ("(expt 0 -1)", "division by zero"),
            ("(expt -8 0.5)", "fractional power"),
            ("(expt 10 400)", "too large"),
        ] {
            assert!(
                condition(source).contains(why),
                "{source}: {}",
                condition(source)
            );
        }
    }

    #[test]
    fn the_bitwise_operations_work_in_twos_complement() {
        check(&[
            (
                "(list (logand 12 10) (logior 12 10) (logxor 12 10))",
                "(8 14 6)",
            ),
            ("(list (logand) (logior) (logxor))", "(-1 0 0)"),
            (
                "(list (logand -1 255) (lognot 5) (lognot -1))",
                "(255 -6 0)",
            ),
            ("(list (ash 1 4) (ash 20 -2) (ash -5 -1))", "(16 5 -3)"),
            (
                "(list (ash -1 -2000) (ash 5 -2000) (ash 0 5000))",
                "(-1 0 0)",
            ),
            // The largest integers whose bits are all known.
            ("(= (logand (expt 2 53) (expt 2 53)) (expt 2 53))", "t"),
            ("(= (lognot (expt 2 53)) (- -1 (expt 2 53)))", "t"),
        ]);
        assert_eq!(
            condition("(logand 1.5)"),
            "(wrong-type-argument integerp 1.5)"
        );
        assert!(condition("(logand (expt 2 54))").starts_with("(args-out-of-range"));
        assert!(condition("(ash 1 5000)").contains("too large"));
    }

    // ------------------------------------------------- functions and errors

    #[test]
    fn fboundp_knows_functions_macros_and_special_forms() {
        // `if` as in Emacs, where fboundp answers t for a special form.
        check(&[(
            "(defun mine () 1) (mapcar 'fboundp '(car mine push if no-such-function))",
            "(t t t t nil)",
        )]);
    }

    #[test]
    fn symbol_function_keeps_a_definition_that_is_replaced() {
        check(&[
            (
                "(defun greet (who) who)
                 (setq old (symbol-function 'greet))
                 (defun greet (who) (concat (funcall old who) \"!\"))
                 (greet \"you\")",
                "you!",
            ),
            ("(symbol-function 'no-such-function)", "nil"),
            ("(symbol-function 'push)", "nil"),
        ]);
    }

    #[test]
    fn an_alias_follows_the_name_it_was_given() {
        check(&[
            ("(defalias 'first 'car) (first '(1 2))", "1"),
            (
                "(defalias 'later 'defined) (defun defined () 5) (later)",
                "5",
            ),
            (
                "(defun f () 1) (defalias 'g 'f) (defun f () 2) (list (g) (symbol-function 'g))",
                "(2 f)",
            ),
            ("(defalias 'add (lambda (a b) (+ a b))) (add 1 2)", "3"),
            ("(defalias 'add 'push) (setq l nil) (add 1 l) l", "(1)"),
            ("(defalias 'first 'car)", "first"),
        ]);
        assert!(condition("(defalias 'x 5)").starts_with("(wrong-type-argument"));
        assert!(condition("(defalias 'x nil)").starts_with("(wrong-type-argument"));
        assert!(condition("(progn (defalias 'x 'x) (x))").starts_with("(invalid-function"));
    }

    #[test]
    fn an_alias_has_the_documentation_of_what_it_names() {
        check(&[
            (
                "(defalias 'first 'car) (equal (function-doc 'first) (function-doc 'car))",
                "t",
            ),
            (
                "(defun f (a &optional b) a) (defalias 'g 'f) (function-arglist 'g)",
                "(\"a\" \"&optional\" \"b\")",
            ),
            (
                "(defalias 'nowhere 'missing) (function-doc 'nowhere)",
                "nil",
            ),
        ]);
    }

    #[test]
    fn error_signals_its_formatted_text() {
        assert_eq!(
            condition("(error \"No %s in %d\" 'key 3)"),
            "(error \"No key in 3\")"
        );
        assert_eq!(condition("(error \"plain\")"), "(error \"plain\")");
        assert_eq!(condition("(error)"), "(wrong-number-of-arguments 1 0)");
    }

    // ----------------------------------------------------------------- fuel

    #[test]
    fn a_budget_stops_work_that_is_too_large() {
        let list = "(setq l (number-sequence 1 2000))";
        for source in [
            "(number-sequence 1 1e12)".to_string(),
            "(string-replace \"a\" (make-string 1000 \"b\") (make-string 1000 \"a\"))".to_string(),
            format!("{list} (remove 0 l) (remove 0 l)"),
            format!("{list} (delete-dups l) (delete-dups l) (delete-dups l)"),
            format!("{list} (seq-filter 'consp l) (seq-filter 'consp l) (seq-filter 'consp l)"),
            format!("{list} (plist-get l 0) (plist-put l 0 1) (take 1999 l) (take 1999 l)"),
        ] {
            assert_eq!(
                with_budget(&source, 6_000),
                Err(EvalError::OutOfFuel),
                "{source}"
            );
        }
        // A search pays for what it looks at, not for the whole list.
        let early = format!("{list} (dotimes (i 100) (seq-find 'numberp l) (take 1 l))");
        assert!(with_budget(&early, 6_000).is_ok());
    }

    #[test]
    fn delete_dups_does_not_compare_every_pair() {
        // Two thousand different numbers: two million pairs.
        let source = "(length (delete-dups (number-sequence 1 2000)))";
        assert_eq!(with_budget(source, 20_000), Ok(LispExp::number(2000.0)));
    }
}
