//! make-hash-table and its primitives.
#[cfg(test)]
mod tests {
    use crate::{Env, LispExp, Parser, eval, lisp_display, setup_base_env};
    use std::sync::Arc;

    fn run(source: &str) -> String {
        let env = Env::<()>::new_root();
        setup_base_env(env.clone());
        run_in(&env, source)
    }

    fn run_in(env: &Arc<Env<()>>, source: &str) -> String {
        let mut parser = Parser::new(source);
        let mut last = String::new();
        while let Ok(form) = parser.next::<()>() {
            last = match eval(&form, env.clone(), &()) {
                Ok(value) => lisp_display(&value),
                Err(error) => format!("error: {error:?}"),
            };
        }
        last
    }

    #[test]
    fn eql_compares_numbers_and_symbols_by_value_and_strings_by_identity() {
        let program = "(setq h (make-hash-table))
             (setq s \"key\")
             (puthash 1 'one h) (puthash 'a 'sym h) (puthash s 'str h) (puthash 0 'zero h)
             (list (gethash 1 h) (gethash 'a h) (gethash s h)
                   (gethash (concat \"k\" \"ey\") h) (gethash -0 h) (hash-table-test h))";
        assert_eq!(run(program), "(one sym str nil zero eql)");
    }

    #[test]
    fn equal_compares_strings_lists_and_vectors_by_contents() {
        let program = "(setq h (make-hash-table :test 'equal))
             (puthash \"key\" 1 h) (puthash (list 1 \"two\" 'three) 2 h) (puthash [1 2] 3 h)
             (list (gethash (concat \"k\" \"ey\") h) (gethash (list 1 \"two\" 'three) h)
                   (gethash (vector 1 2) h) (gethash (list 1 2) h) (hash-table-test h))";
        assert_eq!(run(program), "(1 2 3 nil equal)");
    }

    #[test]
    fn keys_longer_than_the_hashed_part_are_still_told_apart() {
        // Both lists hash alike past their first nodes; equal tells them apart.
        let program = "(setq h (make-hash-table :test #'equal))
             (setq a nil)
             (dotimes (i 100) (setq a (cons (- 99 i) a)))
             (setq b (reverse (cons 'x (cdr (reverse a)))))
             (puthash a 'a h) (puthash b 'b h)
             (list (gethash (append a nil) h) (gethash (append b nil) h) (hash-table-count h))";
        assert_eq!(run(program), "(a b 2)");
    }

    #[test]
    fn a_second_puthash_replaces_and_remhash_and_clrhash_remove() {
        let program = "(setq h (make-hash-table))
             (puthash 'a 1 h) (puthash 'b 2 h) (puthash 'a 10 h)
             (setq before (list (gethash 'a h) (hash-table-count h)))
             (remhash 'a h)
             (setq after (list (gethash 'a h) (gethash 'a h 'gone) (hash-table-count h)))
             (list before after (hash-table-count (clrhash h)) (gethash 'b h))";
        assert_eq!(run(program), "((10 2) (nil gone 1) 0 nil)");
    }

    #[test]
    fn entries_keep_their_first_insertion_order_across_removals() {
        let program = "(setq h (make-hash-table))
             (dotimes (i 100) (puthash i (* i i) h))
             (dotimes (i 100) (when (< (mod i 5) 4) (remhash i h)))
             (puthash 4 'again h)
             (list (hash-table-count h) (hash-table-keys h) (gethash 99 h) (gethash 4 h))";
        assert_eq!(
            run(program),
            "(20 (4 9 14 19 24 29 34 39 44 49 54 59 64 69 74 79 84 89 94 99) 9801 again)"
        );
    }

    #[test]
    fn maphash_walks_the_entries_it_started_with() {
        let program = "(setq h (make-hash-table))
             (puthash 'a 1 h) (puthash 'b 2 h)
             (setq seen nil)
             (maphash (lambda (k v) (setq seen (cons k seen)) (puthash v k h)) h)
             (list (reverse seen) (hash-table-count h) (hash-table-values h))";
        assert_eq!(run(program), "((a b) 4 (1 2 a b))");
    }

    #[test]
    fn many_insertions_cost_one_each() {
        // A map copies itself at each insertion; fifty thousand would take
        // seconds. A table does not.
        let program = "(setq h (make-hash-table :test 'equal))
             (dotimes (i 50000) (puthash (number-to-string i) i h))
             (list (hash-table-count h) (gethash \"49999\" h))";
        assert_eq!(run(program), "(50000 49999)");
    }

    #[test]
    fn a_table_is_its_own_kind_of_value() {
        let program = "(setq h (make-hash-table))
             (list (hash-table-p h) (hash-table-p (make-map)) (eq h h)
                   (eq h (make-hash-table)) (equal h h) (format \"%s\" h))";
        assert_eq!(run(program), "(t nil t nil t \"#<hash-table>\")");
    }

    #[test]
    fn a_table_has_no_readable_or_json_form() {
        let env = Env::<()>::new_root();
        setup_base_env(env.clone());
        let table = eval(&Parser::new("(make-hash-table)").next().unwrap(), env, &()).unwrap();
        assert!(crate::write_readable(&table).is_err());
        assert!(crate::write_json(&table).is_err());
    }

    #[test]
    fn wrong_arguments_are_refused() {
        assert!(run("(make-hash-table :test 'string=)").starts_with("error"));
        assert!(run("(make-hash-table :weakness 'key)").starts_with("error"));
        assert!(run("(make-hash-table :test)").starts_with("error"));
        assert!(run("(gethash 'a (make-map))").starts_with("error"));
        assert!(run("(puthash 'a 1)").starts_with("error"));
        assert_eq!(run("(hash-table-count (make-hash-table :size 100))"), "0");
    }

    #[test]
    fn a_long_chain_of_tables_is_released_without_recursion() {
        let program = "(setq h nil)
             (dotimes (i 100000)
               (let ((next (make-hash-table)))
                 (puthash 'next h next)
                 (setq h next)))
             (setq h nil)
             'released";
        assert_eq!(run(program), "released");
    }

    #[test]
    fn a_table_holding_itself_prints_and_compares() {
        let program = "(setq h (make-hash-table))
             (puthash 'self h h)
             (list (eq (gethash 'self h) h) (format \"%s\" (gethash 'self h)))";
        assert_eq!(run(program), "(t \"#<hash-table>\")");
        let _ = LispExp::<()>::nil();
    }
}
