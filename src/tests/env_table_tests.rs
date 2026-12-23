//! Scopes keyed by interned names: what the tables must keep doing.
#[cfg(test)]
mod tests {
    use crate::{Env, LispExp, Parser, eval, lisp_display, setup_base_env};
    use std::sync::Arc;

    fn root() -> Arc<Env<()>> {
        let env = Env::new_root();
        setup_base_env(env.clone());
        env
    }

    fn run(env: &Arc<Env<()>>, source: &str) -> String {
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

    /// A symbol with the right text in an allocation of its own.
    fn stray(name: &str) -> LispExp<()> {
        LispExp::Symbol(Arc::new(name.to_string()))
    }

    #[test]
    fn a_symbol_built_outside_the_obarray_finds_every_kind_of_binding() {
        let env = root();
        run(
            &env,
            "(setq zz-stray-var 7) (defun zz-stray-fn (x) (* x 2))",
        );
        run(&env, "(defmacro zz-stray-mac (x) x)");
        assert_eq!(
            eval(&stray("zz-stray-var"), env.clone(), &()),
            Ok(LispExp::number(7.0))
        );
        let call = LispExp::form(vec![stray("zz-stray-fn"), LispExp::number(4.0)]);
        assert_eq!(eval(&call, env.clone(), &()), Ok(LispExp::number(8.0)));
        let expand = LispExp::form(vec![stray("zz-stray-mac"), LispExp::number(5.0)]);
        assert_eq!(eval(&expand, env.clone(), &()), Ok(LispExp::number(5.0)));
    }

    #[test]
    fn a_binding_made_through_a_stray_symbol_is_found_by_its_text() {
        let env = root();
        let setq = LispExp::form(vec![
            LispExp::symbol("setq".into()),
            stray("zz-stray-set"),
            LispExp::number(3.0),
        ]);
        eval(&setq, env.clone(), &()).unwrap();
        assert_eq!(env.get_variable("zz-stray-set"), Some(LispExp::number(3.0)));
        assert_eq!(run(&env, "(setq zz-stray-set (+ zz-stray-set 1))"), "4");
        // The same text, bound once: the stray name was exchanged for the interned one.
        assert_eq!(
            env.variable_names()
                .iter()
                .filter(|name| *name == "zz-stray-set")
                .count(),
            1
        );
    }

    #[test]
    fn the_last_of_two_parameters_or_bindings_with_one_name_wins() {
        let env = root();
        assert_eq!(run(&env, "((lambda (a a) a) 1 2)"), "2");
        assert_eq!(run(&env, "(let ((a 1) (a 2)) a)"), "2");
        assert_eq!(run(&env, "(let* ((a 1) (a (+ a 10))) a)"), "11");
    }

    #[test]
    fn a_scope_with_more_bindings_than_a_list_holds_keeps_them_all() {
        let env = root();
        let names: Vec<String> = (0..12).map(|i| format!("v{i}")).collect();
        let bindings: String = names
            .iter()
            .enumerate()
            .map(|(i, name)| format!("({name} {i})"))
            .collect();
        let sum = names.join(" ");
        let program = format!("(let ({bindings}) (setq v11 100) (+ {sum}))");
        assert_eq!(run(&env, &program), (55 + 100).to_string());
        let params = names.join(" ");
        let args: String = (0..12).map(|i| format!(" {i}")).collect();
        assert_eq!(
            run(
                &env,
                &format!("((lambda ({params}) (list v0 v5 v11)){args})")
            ),
            "(0 5 11)"
        );
        // A root grows past the list as it is given functions; each is found.
        for i in 0..40 {
            run(&env, &format!("(defun zz-grown-{i} () {i})"));
        }
        assert_eq!(
            run(&env, "(+ (zz-grown-0) (zz-grown-20) (zz-grown-39))"),
            "59"
        );
    }

    #[test]
    fn a_name_bound_after_a_lookup_missed_is_found_by_the_next_one() {
        let root = Env::<()>::new_root();
        let child = Env::new_child(&root);
        assert_eq!(child.get_variable("zz-late"), None);
        child.set_variable("zz-late".into(), LispExp::number(1.0));
        assert_eq!(child.get_variable("zz-late"), Some(LispExp::number(1.0)));
        root.set_function("zz-late-fn".into(), LispExp::number(2.0));
        assert_eq!(child.get_function("zz-late-fn"), Some(LispExp::number(2.0)));
    }

    #[test]
    fn a_name_nobody_interned_is_unbound_and_cannot_be_updated() {
        let root = Env::<()>::new_root();
        let name = "zz-never-interned-anywhere";
        assert_eq!(root.get_variable(name), None);
        assert!(!root.update_variable(name, LispExp::number(1.0)));
        assert!(root.variable_names().iter().all(|bound| bound != name));
    }

    #[test]
    fn names_are_listed_from_lists_and_hash_tables_alike() {
        let root = Env::<()>::new_root();
        let child = Env::new_child(&root);
        for i in 0..20 {
            root.set_variable(format!("zz-root-{i:02}"), LispExp::number(0.0));
        }
        child.set_variable("zz-child".into(), LispExp::number(0.0));
        let names = child.variable_names();
        assert_eq!(names.len(), 21);
        assert_eq!(names.first().map(String::as_str), Some("zz-child"));
        assert_eq!(names.last().map(String::as_str), Some("zz-root-19"));
    }
}
