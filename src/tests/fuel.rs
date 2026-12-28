#[cfg(test)]
mod tests {
    use crate::fuel::Exhausted;
    use crate::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, RwLock};

    #[test]
    fn a_nested_scope_does_not_refill_the_budget() {
        // Reentrant evaluation must spend the enclosing scope's remaining budget.
        let meter = FuelMeter::new(1_000);

        let outer = meter.begin();
        meter.consume(400).expect("600 should remain");
        {
            let _inner = meter.begin();
            meter.consume(400).expect("200 should remain");
        }
        assert!(
            meter.consume(300).is_err(),
            "the inner scope refilled the budget -- nested evaluation can launder its own limit"
        );
        drop(outer);
    }

    #[test]
    fn a_fresh_outermost_scope_does_refill() {
        let meter = FuelMeter::new(1_000);
        {
            let _scope = meter.begin();
            meter.consume(900).expect("first scope has a full budget");
        }
        let _scope = meter.begin();
        meter
            .consume(900)
            .expect("a new outermost scope must start from a full budget");
    }

    #[test]
    fn consume_spends_the_last_unit_and_then_reports_exhaustion() {
        // Spending the final unit succeeds; the following charge must not wrap the counter.
        let meter = FuelMeter::new(10);
        let _scope = meter.begin();
        meter
            .consume(10)
            .expect("spending exactly the remaining budget must succeed");
        assert_eq!(meter.consume(1).unwrap_err(), Exhausted);
    }

    // Spawned threads must use the configured budget and keep fuel independent
    // of their parent, both through the meter and the Lisp `spawn` form.

    #[test]
    fn a_spawned_thread_does_not_inherit_the_parents_remaining_fuel() {
        let meter = Arc::new(FuelMeter::new(1_000));
        let _scope = meter.begin();
        meter
            .consume(999)
            .expect("one unit should be left on this thread");

        let child = Arc::clone(&meter);
        std::thread::spawn(move || {
            // Without `arm_thread`, a new thread starts on `DEFAULT_FUEL`.
            child
                .consume(DEFAULT_FUEL)
                .expect("a fresh thread starts from DEFAULT_FUEL");
            assert_eq!(child.consume(1).unwrap_err(), Exhausted);
        })
        .join()
        .expect("the child thread panicked");

        // The child's consumption must not affect its parent.
        meter
            .consume(1)
            .expect("the parent still holds its last unit");
        assert_eq!(meter.consume(1).unwrap_err(), Exhausted);
    }

    #[test]
    fn arm_thread_starts_a_thread_on_the_configured_budget() {
        // Use a value distinct from `DEFAULT_FUEL` to detect a missing reset.
        let meter = Arc::new(FuelMeter::new(500));
        let child = Arc::clone(&meter);
        std::thread::spawn(move || {
            child.arm_thread();
            child
                .consume(500)
                .expect("the child starts from the configured budget");
            assert_eq!(child.consume(1).unwrap_err(), Exhausted);
        })
        .join()
        .expect("the child thread panicked");
    }

    /// Metering host that arms each spawned evaluation through `begin_thread_evaluation`.
    #[derive(Clone, Debug)]
    struct FuelCtx {
        fuel: Arc<FuelMeter>,
        logs: Arc<RwLock<Vec<String>>>,
        ticks: Arc<AtomicU32>,
    }

    impl PartialEq for FuelCtx {
        fn eq(&self, other: &Self) -> bool {
            Arc::ptr_eq(&self.fuel, &other.fuel)
        }
    }

    impl LispContext for FuelCtx {
        fn consume_fuel(&self, amount: u32) -> Result<(), EvalError<FuelCtx>> {
            self.fuel.consume(amount).map_err(|_| EvalError::OutOfFuel)
        }

        fn log_diagnostic(&self, msg: &str) {
            self.logs
                .write()
                .expect("log lock poisoned")
                .push(msg.to_string());
        }

        fn begin_thread_evaluation(&self) {
            self.fuel.arm_thread();
        }

        fn with_unwind<R>(&self, cleanup: impl FnOnce() -> R) -> R {
            self.fuel.with_unwind(100, cleanup)
        }
    }

    fn fuel_env(budget: u32) -> (Arc<Env<FuelCtx>>, FuelCtx) {
        let env = Env::new_root();
        setup_base_env(env.clone());
        // Count background iterations to check the child's budget without relying on timing.
        env.set_function(
            "tick!".into(),
            LispExp::primitive(
                |_args, _env, ctx: &FuelCtx| {
                    ctx.ticks.fetch_add(1, Ordering::Relaxed);
                    Ok(LispExp::nil())
                },
                None,
            ),
        );
        let ctx = FuelCtx {
            fuel: Arc::new(FuelMeter::new(budget)),
            logs: Arc::new(RwLock::new(Vec::new())),
            ticks: Arc::new(AtomicU32::new(0)),
        };
        (env, ctx)
    }

    fn eval_script(
        script: &str,
        env: Arc<Env<FuelCtx>>,
        ctx: &FuelCtx,
    ) -> Result<LispExp<FuelCtx>, EvalError<FuelCtx>> {
        let wrapped = format!("(progn {script})");
        let mut parser = Parser::new(&wrapped);
        eval(
            &parser.next().expect("failed to parse test script"),
            env,
            ctx,
        )
    }

    #[test]
    fn sort_charges_for_input_and_before_each_comparison() {
        // Four elements and four comparisons when every pair ties. The
        // native predicate itself consumes no fuel, so count its calls.
        let items = || (0..4).map(|n| LispExp::number(n as f64)).collect();
        for seq in [LispExp::proper_list(items()), LispExp::vec(items())] {
            for (budget, comparisons) in [(0, 0), (3, 0), (4, 0), (5, 1), (7, 3), (8, 4)] {
                let (env, ctx) = fuel_env(budget);
                let _scope = ctx.fuel.begin();
                let LispExp::Primitive(primitive) = env.get_function("sort").unwrap() else {
                    panic!("sort is not a primitive");
                };
                let pointer = primitive.pointer;
                let result = pointer(&[seq.clone(), LispExp::symbol("tick!".into())], env, &ctx);
                assert_eq!(ctx.ticks.load(Ordering::Relaxed), comparisons);
                if budget == 8 {
                    assert_eq!(result, Ok(seq.clone()));
                } else {
                    assert_eq!(result, Err(EvalError::OutOfFuel));
                }
            }
        }
    }

    #[test]
    fn member_and_memq_charge_only_visited_cells() {
        for search in ["member", "memq"] {
            for (needle, budget, succeeds) in [
                (1, 1, true),
                (2, 2, true),
                (3, 3, true),
                (9, 3, true),
                (1, 0, false),
                (2, 1, false),
                (9, 2, false),
            ] {
                let (env, ctx) = fuel_env(budget);
                let _scope = ctx.fuel.begin();
                let LispExp::Primitive(primitive) = env.get_function(search).unwrap() else {
                    panic!("{search} is not a primitive");
                };
                let pointer = primitive.pointer;
                let list =
                    LispExp::proper_list((1..=3).map(|n| LispExp::number(n as f64)).collect());
                let result = pointer(&[LispExp::number(needle as f64), list], env.clone(), &ctx);
                if succeeds {
                    assert_eq!(result.unwrap().is_nil(), needle == 9, "{search}: {needle}");
                } else {
                    assert_eq!(result, Err(EvalError::OutOfFuel), "{search}: {needle}");
                }
                assert_eq!(ctx.fuel.consume(1), Err(Exhausted));
                // An empty list visits no cells, even when the budget is exhausted.
                assert_eq!(
                    pointer(&[LispExp::number(1.0), LispExp::nil()], env, &ctx),
                    Ok(LispExp::nil())
                );
            }
        }
    }

    #[test]
    fn assoc_and_assq_charge_only_visited_entries() {
        for search in ["assoc", "assq"] {
            for (key, budget, succeeds) in [
                (1, 1, true),
                (2, 2, true),
                (3, 3, true),
                (9, 3, true),
                (1, 0, false),
                (2, 1, false),
                (9, 2, false),
            ] {
                let (env, ctx) = fuel_env(budget);
                let _scope = ctx.fuel.begin();
                let LispExp::Primitive(primitive) = env.get_function(search).unwrap() else {
                    panic!("{search} is not a primitive");
                };
                let pointer = primitive.pointer;
                let alist = LispExp::proper_list(
                    (1..=3)
                        .map(|n| {
                            LispExp::cons(
                                LispExp::number(n as f64),
                                LispExp::number(n as f64 * 10.0),
                            )
                        })
                        .collect(),
                );
                let result = pointer(&[LispExp::number(key as f64), alist], env.clone(), &ctx);
                if succeeds {
                    let expected = if key == 9 {
                        LispExp::nil()
                    } else {
                        LispExp::cons(
                            LispExp::number(key as f64),
                            LispExp::number(key as f64 * 10.0),
                        )
                    };
                    assert_eq!(result, Ok(expected), "{search}: {key}");
                } else {
                    assert_eq!(result, Err(EvalError::OutOfFuel), "{search}: {key}");
                }
                assert_eq!(ctx.fuel.consume(1), Err(Exhausted));
                // An empty alist visits no entries, even when the budget is exhausted.
                assert_eq!(
                    pointer(&[LispExp::number(1.0), LispExp::nil()], env, &ctx),
                    Ok(LispExp::nil())
                );
            }
        }
    }

    #[test]
    fn string_join_charges_each_string_and_each_byte_of_the_result() {
        // Three elements, then the five bytes of "a-b-c".
        let strings = || ["a", "b", "c"].map(|s| LispExp::string(s.into())).to_vec();
        for sequence in [LispExp::proper_list(strings()), LispExp::vec(strings())] {
            for (budget, succeeds) in [(8, true), (9, true), (7, false), (3, false), (0, false)] {
                let (env, ctx) = fuel_env(budget);
                let _scope = ctx.fuel.begin();
                let LispExp::Primitive(primitive) = env.get_function("string-join").unwrap() else {
                    panic!("string-join is not a primitive");
                };
                let pointer = primitive.pointer;
                let result = pointer(
                    &[sequence.clone(), LispExp::string("-".into())],
                    env.clone(),
                    &ctx,
                );
                if succeeds {
                    assert_eq!(result, Ok(LispExp::string("a-b-c".into())), "{budget}");
                } else {
                    assert_eq!(result, Err(EvalError::OutOfFuel), "{budget}");
                }
            }
        }
        // Nothing to join costs nothing, even with the budget spent.
        let (env, ctx) = fuel_env(0);
        let _scope = ctx.fuel.begin();
        let LispExp::Primitive(primitive) = env.get_function("string-join").unwrap() else {
            panic!("string-join is not a primitive");
        };
        let pointer = primitive.pointer;
        assert_eq!(
            pointer(&[LispExp::nil()], env, &ctx),
            Ok(LispExp::string("".into()))
        );
    }

    #[test]
    fn collected_list_arguments_charge_each_cell_as_it_is_reached() {
        // A budget that runs out stops the walk at the cell it cannot pay
        // for: it is spent on the cells visited, and mapc calls nothing.
        let list = || LispExp::proper_list((1..=3).map(|n| LispExp::number(n as f64)).collect());
        let calls = [
            ("append", [list(), LispExp::nil()]),
            ("apply", [LispExp::symbol("list".into()), list()]),
            ("mapcar", [LispExp::symbol("identity".into()), list()]),
            ("mapc", [LispExp::symbol("tick!".into()), list()]),
        ];
        for (name, args) in calls {
            for budget in 0..=4 {
                let (env, ctx) = fuel_env(budget);
                let _scope = ctx.fuel.begin();
                let LispExp::Primitive(primitive) = env.get_function(name).unwrap() else {
                    panic!("{name} is not a primitive");
                };
                let pointer = primitive.pointer;
                let result = pointer(&args, env, &ctx);
                if budget >= 3 {
                    assert_eq!(result, Ok(list()), "{name}: {budget}");
                    assert_eq!(ctx.fuel.consume(budget - 3), Ok(()), "{name}: {budget}");
                } else {
                    assert_eq!(result, Err(EvalError::OutOfFuel), "{name}: {budget}");
                    assert_eq!(ctx.ticks.load(Ordering::Relaxed), 0, "{name}: {budget}");
                }
                assert_eq!(ctx.fuel.consume(1), Err(Exhausted), "{name}: {budget}");
            }
        }
    }

    fn primitive(env: &Env<FuelCtx>, name: &str) -> LispPrimitive<FuelCtx> {
        let Some(LispExp::Primitive(primitive)) = env.get_function(name) else {
            panic!("{name} is not a primitive");
        };
        primitive.pointer
    }

    #[test]
    fn make_string_charges_each_byte_before_allocating() {
        // "é" is two bytes in UTF-8: the result costs two units a character.
        for (count, budget) in [(4, 8), (4, 9), (4, 7), (5, 8), (0, 0), (1, 1)] {
            let (env, ctx) = fuel_env(budget);
            let _scope = ctx.fuel.begin();
            let make_string = primitive(&env, "make-string");
            let args = [LispExp::number(count as f64), LispExp::string("é".into())];
            let result = make_string(&args, env, &ctx);
            let bytes = 2 * count;
            if budget >= bytes {
                assert_eq!(result, Ok(LispExp::string("é".repeat(count as usize))));
                assert_eq!(
                    ctx.fuel.consume(budget - bytes),
                    Ok(()),
                    "{count}: {budget}"
                );
            } else {
                // The refused charge spends nothing, and nothing was built.
                assert_eq!(result, Err(EvalError::OutOfFuel), "{count}: {budget}");
                assert_eq!(ctx.fuel.consume(budget), Ok(()), "{count}: {budget}");
            }
            assert_eq!(ctx.fuel.consume(1), Err(Exhausted), "{count}: {budget}");
        }
    }

    #[test]
    fn make_string_past_u32_costs_its_full_count() {
        // u32::MAX units pay for u32::MAX bytes and not one more: the
        // count is not saturated into a charge the budget can pay.
        let (env, ctx) = fuel_env(u32::MAX);
        let _scope = ctx.fuel.begin();
        let make_string = primitive(&env, "make-string");
        let args = [
            LispExp::number(u32::MAX as f64 + 1.0),
            LispExp::string("x".into()),
        ];
        assert_eq!(make_string(&args, env, &ctx), Err(EvalError::OutOfFuel));
    }

    #[test]
    fn list_walks_charge_each_cell_as_it_is_reached() {
        let n = |n: u32| LispExp::number(n as f64);
        let list = || LispExp::proper_list((1..=3).map(n).collect());
        // (primitive, arguments, cells reached, result)
        let walks = [
            ("length", vec![list()], 3, n(3)),
            ("nth", vec![n(1), list()], 2, n(2)),
            ("nth", vec![n(9), list()], 3, LispExp::nil()),
            ("elt", vec![list(), n(1)], 2, n(2)),
            ("last", vec![list()], 5, LispExp::proper_list(vec![n(3)])),
            (
                "reverse",
                vec![list()],
                3,
                LispExp::proper_list(vec![n(3), n(2), n(1)]),
            ),
        ];
        for (name, args, cost, expected) in walks {
            for budget in 0..=cost + 1 {
                let (env, ctx) = fuel_env(budget);
                let _scope = ctx.fuel.begin();
                let result = primitive(&env, name)(&args, env, &ctx);
                if budget >= cost {
                    assert_eq!(result, Ok(expected.clone()), "{name}: {budget}");
                    assert_eq!(ctx.fuel.consume(budget - cost), Ok(()), "{name}: {budget}");
                } else {
                    assert_eq!(result, Err(EvalError::OutOfFuel), "{name}: {budget}");
                }
                assert_eq!(ctx.fuel.consume(1), Err(Exhausted), "{name}: {budget}");
            }
        }
    }

    #[test]
    fn list_updates_are_paid_for_before_the_variable_changes() {
        let n = |n: u32| LispExp::number(n as f64);
        let list = |items: &[u32]| LispExp::proper_list(items.iter().copied().map(n).collect());
        // Three cells, then one unit per comparison.
        let updates = [
            ("add-to-list", 4, 6, list(&[4, 1, 2, 3])),
            ("add-to-list", 2, 5, list(&[1, 2, 3])),
            ("append-to-list", 4, 6, list(&[1, 2, 3, 4])),
            ("remove-from-list", 2, 6, list(&[1, 3])),
        ];
        for (name, item, cost, expected) in updates {
            for budget in 0..=cost {
                let (env, ctx) = fuel_env(budget);
                env.set_variable("l".into(), list(&[1, 2, 3]));
                let _scope = ctx.fuel.begin();
                let args = [LispExp::symbol("l".into()), n(item)];
                let result = primitive(&env, name)(&args, env.clone(), &ctx);
                if budget >= cost {
                    assert!(result.is_ok(), "{name}: {budget}");
                    assert_eq!(
                        env.get_variable("l"),
                        Some(expected.clone()),
                        "{name}: {budget}"
                    );
                } else {
                    assert_eq!(result, Err(EvalError::OutOfFuel), "{name}: {budget}");
                    assert_eq!(
                        env.get_variable("l"),
                        Some(list(&[1, 2, 3])),
                        "{name}: {budget}"
                    );
                }
                assert_eq!(ctx.fuel.consume(1), Err(Exhausted), "{name}: {budget}");
            }
        }
    }

    #[test]
    fn unwind_protect_does_not_refill_normal_evaluation() {
        let (env, ctx) = fuel_env(50);
        let _scope = ctx.fuel.begin();

        assert_eq!(
            eval_script("(dotimes (i 1000) (unwind-protect nil nil))", env, &ctx,),
            Err(EvalError::OutOfFuel),
        );
    }

    #[test]
    fn unwind_protect_runs_cleanup_after_exhaustion() {
        let (env, ctx) = fuel_env(20);
        env.set_variable("cleaned".into(), LispExp::nil());

        let _scope = ctx.fuel.begin();

        assert_eq!(
            eval_script(
                "(unwind-protect
                     (while t nil)
                     (setq cleaned t))",
                env.clone(),
                &ctx,
            ),
            Err(EvalError::OutOfFuel),
        );

        assert_eq!(env.get_variable("cleaned"), Some(LispExp::t()),);

        assert_eq!(ctx.fuel.consume(1), Err(Exhausted));
    }

    #[test]
    fn unwind_protect_runs_cleanup_after_last_ordinary_unit() {
        // progn, unwind-protect and nil consume three ordinary units.
        let (env, ctx) = fuel_env(3);
        env.set_variable("cleaned".into(), LispExp::nil());

        let _scope = ctx.fuel.begin();

        assert_eq!(
            eval_script("(unwind-protect nil (setq cleaned t))", env.clone(), &ctx,),
            Ok(LispExp::nil()),
        );

        assert_eq!(env.get_variable("cleaned"), Some(LispExp::t()),);

        assert_eq!(ctx.fuel.consume(1), Err(Exhausted));
    }

    #[test]
    fn nested_unwind_protect_cannot_refill_the_reserve() {
        let (env, ctx) = fuel_env(20);
        let _scope = ctx.fuel.begin();

        assert_eq!(
            eval_script(
                "(unwind-protect
                     (while t nil)
                     (tick!)
                     (unwind-protect
                         (while t nil)
                         (tick!)))",
                env,
                &ctx,
            ),
            Err(EvalError::OutOfFuel),
        );

        assert_eq!(ctx.ticks.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn unwind_reserve_is_shared_between_cleanups() {
        let meter = FuelMeter::new(20);
        let _scope = meter.begin();

        // Ordinary cleanup work consumes ordinary fuel.
        meter.with_unwind(10, || meter.consume(7).unwrap());
        meter.consume(13).unwrap();

        assert_eq!(meter.consume(1), Err(Exhausted));

        // First cleanup spends seven reserve units.
        meter.with_unwind(10, || meter.consume(7).unwrap());

        // Reserve fuel is unavailable outside cleanup.
        assert_eq!(meter.consume(1), Err(Exhausted));

        // The next cleanup receives only the remaining three.
        meter.with_unwind(10, || {
            meter.consume(3).unwrap();
            assert_eq!(meter.consume(1), Err(Exhausted));
        });
    }

    /// Wait for the effect because `spawn` does not join. The timeout also allows
    /// an incorrectly armed thread to exhaust `DEFAULT_FUEL`, so the test can
    /// report the budget mismatch.
    fn wait_for(ctx: &FuelCtx, needle: &str) -> bool {
        for _ in 0..2_000 {
            if ctx
                .logs
                .read()
                .expect("log lock poisoned")
                .iter()
                .any(|line| line.contains(needle))
            {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        false
    }

    #[test]
    fn a_runaway_spawned_thread_is_stopped_by_its_own_budget() {
        let (env, ctx) = fuel_env(50_000);
        eval_script("(spawn (lambda () (while t 1)))", env, &ctx)
            .expect("spawning should succeed on the parent");
        assert!(
            wait_for(&ctx, "OutOfFuel"),
            "the child looped without ever being charged -- a spawned thread is unmetered"
        );
    }

    #[test]
    fn a_childs_exhaustion_leaves_the_parent_free_to_keep_running() {
        let (env, ctx) = fuel_env(30_000);
        eval_script("(spawn (lambda () (while t 1)))", env.clone(), &ctx).expect("spawn failed");
        assert!(
            wait_for(&ctx, "OutOfFuel"),
            "the child never reported running out of fuel"
        );

        // Exhausting the child's allowance must not consume the parent's fuel.
        eval_script("(setq i 0) (while (< i 500) (setq i (+ i 1)))", env, &ctx)
            .expect("the child's exhaustion must not touch the parent's counter");
    }

    #[test]
    fn a_spawned_thread_is_armed_from_the_meter_not_the_compile_time_default() {
        // A small configured budget makes a missing thread reset visible in iteration counts.
        let (env, ctx) = fuel_env(2_000);
        eval_script("(spawn (lambda () (while t (tick!))))", env, &ctx).expect("spawn failed");
        assert!(
            wait_for(&ctx, "OutOfFuel"),
            "the child never reported running out of fuel"
        );

        let ticks = ctx.ticks.load(Ordering::Relaxed);
        assert!(
            ticks < 2_000,
            "the child got through {ticks} iterations on a 2000-step budget -- it was left on \
             DEFAULT_FUEL instead of being armed from the meter"
        );
    }

    #[test]
    fn dotimes_with_empty_body_respects_fuel() {
        let (env, ctx) = fuel_env(10);
        let _scope = ctx.fuel.begin();

        assert_eq!(
            eval_script("(dotimes (i 1000))", env, &ctx),
            Err(EvalError::OutOfFuel)
        );
    }

    #[test]
    fn dotimes_completes_with_enough_fuel() {
        let (env, ctx) = fuel_env(100);
        let _scope = ctx.fuel.begin();

        let result = eval_script(
            "(setq total 0)
             (dotimes (i 3)
               (setq total (+ total 1)))
             total",
            env,
            &ctx,
        );

        assert_eq!(result, Ok(LispExp::number(3.0)));
    }

    #[test]
    fn dolist_with_empty_body_respects_fuel() {
        let (env, ctx) = fuel_env(10);
        env.set_variable(
            "items".into(),
            LispExp::proper_list(vec![LispExp::number(1.0); 1000]),
        );

        let _scope = ctx.fuel.begin();

        assert_eq!(
            eval_script("(dolist (item items))", env, &ctx),
            Err(EvalError::OutOfFuel)
        );
    }

    #[test]
    fn dolist_completes_with_enough_fuel() {
        let (env, ctx) = fuel_env(100);
        let _scope = ctx.fuel.begin();

        let result = eval_script(
            "(setq total 0)
             (dolist (item '(1 2 3))
               (setq total (+ total item)))
             total",
            env,
            &ctx,
        );

        assert_eq!(result, Ok(LispExp::number(6.0)));
    }

    /// Check that calling the primitive `name` costs exactly `units`: it
    /// succeeds with that budget, leaving nothing, and runs out with one less.
    fn assert_costs(name: &str, args: &[LispExp<FuelCtx>], units: u32) {
        let (env, ctx) = fuel_env(units);
        let _scope = ctx.fuel.begin();
        let result = primitive(&env, name)(args, env.clone(), &ctx);
        assert!(result.is_ok(), "{name} with {units}: {result:?}");
        assert_eq!(ctx.fuel.consume(1), Err(Exhausted), "{name} left fuel");
        if units > 0 {
            let (env, ctx) = fuel_env(units - 1);
            let _scope = ctx.fuel.begin();
            let result = primitive(&env, name)(args, env.clone(), &ctx);
            assert_eq!(
                result,
                Err(EvalError::OutOfFuel),
                "{name} with {}",
                units - 1
            );
        }
    }

    fn list(items: &[f64]) -> LispExp<FuelCtx> {
        LispExp::proper_list(items.iter().map(|&n| LispExp::number(n)).collect())
    }

    fn text(s: &str) -> LispExp<FuelCtx> {
        LispExp::string(s.into())
    }

    #[test]
    fn equal_charges_one_unit_per_node_compared() {
        assert_costs("equal", &[LispExp::number(1.0), LispExp::number(1.0)], 1);
        assert_costs("equal", &[LispExp::number(1.0), LispExp::number(2.0)], 1);
        // Two cells, two elements and the final nils.
        assert_costs("equal", &[list(&[1.0, 2.0]), list(&[1.0, 2.0])], 5);
        // The comparison stops at the first difference.
        assert_costs("equal", &[list(&[9.0, 2.0]), list(&[1.0, 2.0])], 2);
        // A list of a thousand elements is not one unit.
        let long: Vec<f64> = (0..1000).map(f64::from).collect();
        assert_costs("equal", &[list(&long), list(&long)], 2001);
    }

    #[test]
    fn member_and_assoc_pay_for_each_comparison_memq_one_unit_a_cell() {
        let nested = |n: f64| list(&[n, n]);
        let items = LispExp::proper_list(vec![nested(1.0), nested(2.0)]);
        // (1 1) against (2 2) stops at the first element, after 2 units;
        // (2 2) against (2 2) costs 5.
        assert_costs("member", &[nested(2.0), items.clone()], 2 + 5);
        assert_costs("memq", &[nested(2.0), items], 2);
        let alist = LispExp::proper_list(vec![
            LispExp::cons(nested(1.0), LispExp::nil()),
            LispExp::number(0.0),
            LispExp::cons(nested(2.0), LispExp::nil()),
        ]);
        // A key that differs, an entry that is not a pair, a match.
        assert_costs("assoc", &[nested(2.0), alist.clone()], 2 + 1 + 5);
        assert_costs("assq", &[nested(2.0), alist], 3);
    }

    #[test]
    fn string_primitives_charge_the_bytes_they_receive() {
        assert_costs("concat", &[text("ab"), text("é")], 4);
        assert_costs("concat", &[], 0);
        assert_costs("string=", &[text("abc"), text("ab")], 5);
        assert_costs("string<", &[text("abc"), text("ab")], 5);
        assert_costs("string-diff", &[text("abc"), text("ab")], 5);
        assert_costs("substring", &[text("hello"), LispExp::number(1.0)], 5);
        assert_costs("upcase", &[text("abc")], 3);
        assert_costs("downcase", &[text("ÀB")], 3);
        assert_costs("string-trim", &[text(" a ")], 3);
        assert_costs("string-trim-left", &[text(" a ")], 3);
        assert_costs("string-trim-right", &[text(" a ")], 3);
        assert_costs("split-string", &[text("a b")], 3);
        assert_costs("split-string", &[text("a,b"), text(",")], 4);
        assert_costs("string-to-number", &[text(" 42 ")], 4);
        assert_costs("intern", &[text("foo")], 3);
        assert_costs("symbol-name", &[LispExp::symbol("foo".into())], 3);
        // format pays for its result: "x=12" is four bytes.
        assert_costs("format", &[text("x=%d"), LispExp::number(12.0)], 4);
    }
}
