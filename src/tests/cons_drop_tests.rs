#[cfg(test)]
mod tests {
    use crate::LispExp;
    use std::sync::{Arc, Barrier};

    fn list(items: Vec<LispExp<()>>) -> LispExp<()> {
        let items = items.into_iter().rev();
        items.fold(LispExp::nil(), |tail, item| LispExp::cons(item, tail))
    }

    /// How many own `text`.
    fn owners(text: &LispExp<()>) -> usize {
        match text {
            LispExp::String(text) => Arc::strong_count(text),
            other => panic!("expected a string, got {other:?}"),
        }
    }

    fn on_small_stack(body: impl FnOnce() + Send + 'static) {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(body)
            .expect("could not create test thread")
            .join()
            .expect("test thread panicked");
    }

    #[test]
    fn dropping_a_deep_car_chain_does_not_overflow() {
        on_small_stack(|| {
            let mut value = LispExp::<()>::nil();

            for _ in 0..100_000 {
                value = LispExp::cons(value, LispExp::nil());
            }

            drop(value);
        });
    }

    #[test]
    fn dropping_a_long_cdr_chain_does_not_overflow() {
        on_small_stack(|| {
            let mut value = LispExp::<()>::nil();

            for _ in 0..100_000 {
                value = LispExp::cons(LispExp::number(1.0), value);
            }

            drop(value);
        });
    }

    #[test]
    fn dropping_an_alternating_chain_does_not_overflow() {
        on_small_stack(|| {
            let mut value = LispExp::<()>::nil();

            for i in 0..100_000 {
                value = if i % 2 == 0 {
                    LispExp::cons(value, LispExp::nil())
                } else {
                    LispExp::cons(LispExp::number(1.0), value)
                };
            }

            drop(value);
        });
    }

    #[test]
    fn dropping_a_parent_preserves_a_shared_child() {
        let child = LispExp::<()>::cons(LispExp::number(42.0), LispExp::nil());

        let parent = LispExp::cons(child.clone(), child.clone());

        drop(parent);

        let LispExp::Cons(cell) = &child else {
            panic!("expected a cons cell");
        };

        assert_eq!(cell.car, LispExp::number(42.0));
        assert!(cell.cdr.is_nil());
        assert_eq!(std::sync::Arc::strong_count(cell), 1);
    }

    #[test]
    fn dropping_a_list_releases_all_that_only_it_has() {
        let text = LispExp::<()>::string("held".into());
        let held = || text.clone();
        let shared = list(vec![held(), list(vec![held()])]);
        let value = list(vec![
            held(),
            // A pair with nothing further, lists to go into, one that stays.
            LispExp::cons(held(), held()),
            list(vec![list(vec![held()]), held()]),
            shared.clone(),
            LispExp::vec(vec![held(), shared.clone()]),
            shared.clone(),
            LispExp::cons(held(), held()),
        ]);
        assert_eq!(owners(&text), 1 + 2 + 8);

        drop(value);
        assert_eq!(owners(&text), 1 + 2);
        assert_eq!(format!("{shared:?}"), "(\"held\" (\"held\"))");

        drop(shared);
        assert_eq!(owners(&text), 1);
    }

    #[test]
    fn two_lists_dropped_at_once_release_what_they_share() {
        on_small_stack(|| {
            let text = LispExp::<()>::string("held".into());
            for _ in 0..50 {
                // Each may be the last to have an element, whatever its depth.
                let element = |i: usize| {
                    (0..i % 3 * 100).fold(list(vec![text.clone()]), |inner, _| list(vec![inner]))
                };
                let elements: Vec<_> = (0..100).map(element).collect();
                let lists = [list(elements.clone()), list(elements)];
                let start = Barrier::new(2);
                std::thread::scope(|scope| {
                    for value in lists {
                        let start = &start;
                        scope.spawn(move || {
                            start.wait();
                            drop(value);
                        });
                    }
                });
                assert_eq!(owners(&text), 1);
            }
        });
    }
}
