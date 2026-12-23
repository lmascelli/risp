#[cfg(test)]
mod tests {
    use crate::LispExp;
    use std::collections::HashMap;

    fn check_deep_drop(kind: usize) {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(move || {
                let mut value = LispExp::<()>::number(1.0);

                for i in 0..100_000 {
                    let container = if kind == 3 { i % 4 } else { kind };

                    value = match container {
                        0 => LispExp::vec(vec![value]),

                        1 => LispExp::form(vec![value]),

                        2 => LispExp::map(HashMap::from([("child".into(), value)])),

                        _ => LispExp::cons(value, LispExp::nil()),
                    };
                }

                drop(value);
            })
            .expect("could not create test thread")
            .join()
            .expect("test thread panicked");
    }

    #[test]
    fn dropping_deep_vectors_does_not_overflow() {
        check_deep_drop(0);
    }

    #[test]
    fn dropping_deep_forms_does_not_overflow() {
        check_deep_drop(1);
    }

    #[test]
    fn dropping_deep_maps_does_not_overflow() {
        check_deep_drop(2);
    }

    #[test]
    fn dropping_mixed_containers_does_not_overflow() {
        check_deep_drop(3);
    }

    #[test]
    fn dropping_a_container_preserves_shared_children() {
        let child = LispExp::<()>::vec(vec![LispExp::number(42.0)]);

        let parent = LispExp::map(HashMap::from([
            ("first".into(), child.clone()),
            ("second".into(), child.clone()),
        ]));

        drop(parent);

        let LispExp::Vector(items) = &child else {
            panic!("expected a vector");
        };

        assert_eq!(items.len(), 1);
        assert_eq!(items[0], LispExp::number(42.0));
        assert_eq!(std::sync::Arc::strong_count(items), 1);
    }

    fn closure_over(scope: std::sync::Arc<crate::Env<()>>) -> LispExp<()> {
        LispExp::lambda(crate::Lambda {
            params: vec![],
            optionals: vec![],
            rest: None,
            body: vec![LispExp::symbol("x".into())],
            env: scope,
            doc: None,
        })
    }

    #[test]
    fn dropping_a_closure_keeps_a_scope_another_closure_shares() {
        let scope = crate::Env::new_child(&crate::Env::new_root());
        scope.set_variable("x".into(), LispExp::proper_list(vec![LispExp::number(1.0)]));
        let first = closure_over(scope.clone());
        let second = closure_over(scope);

        drop(first);

        let LispExp::Lambda(lambda) = &second else {
            panic!("expected a closure");
        };
        assert_eq!(
            lambda.env.get_variable("x"),
            Some(LispExp::proper_list(vec![LispExp::number(1.0)]))
        );
        assert!(lambda.env.parent().is_some());
    }

    #[test]
    fn dropping_the_last_closure_releases_its_scope_and_bindings() {
        let root = crate::Env::new_root();
        let scope = crate::Env::new_child(&root);
        let list = LispExp::proper_list(vec![LispExp::number(1.0)]);
        let LispExp::Cons(cell) = &list else {
            panic!("expected a cons");
        };
        let cell = std::sync::Arc::downgrade(cell);
        scope.set_variable("x".into(), list);
        let weak_scope = std::sync::Arc::downgrade(&scope);

        drop(closure_over(scope));

        assert!(weak_scope.upgrade().is_none());
        assert!(cell.upgrade().is_none());
        // The shared root keeps working.
        assert_eq!(std::sync::Arc::strong_count(&root), 1);
    }

    #[test]
    fn dropping_an_atom_clone_keeps_the_value() {
        let atom = LispExp::<()>::Atom(crate::SharedAtom(std::sync::Arc::new(
            std::sync::RwLock::new(LispExp::proper_list(vec![LispExp::number(7.0)])),
        )));
        let holder = LispExp::proper_list(vec![atom.clone()]);

        drop(holder);

        let LispExp::Atom(shared) = &atom else {
            panic!("expected an atom");
        };
        assert_eq!(
            *shared.0.read().unwrap(),
            LispExp::proper_list(vec![LispExp::number(7.0)])
        );
    }
}
