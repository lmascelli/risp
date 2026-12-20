//! Standalone performance characterization for the interpreter.
//!
//! Run only with:
//! `cargo test tests::perf::interpreter_performance_suite -- --ignored --exact --test-threads=1`
#![cfg(test)]
#[cfg(feature = "perf-alloc")]
mod allocation_workloads;
#[cfg(feature = "perf-alloc")]
mod allocations;
mod destruction;
#[cfg(not(feature = "perf-alloc"))]
mod interpreter;
#[cfg(not(feature = "perf-alloc"))]
mod metrics;
mod report;
#[cfg(not(feature = "perf-alloc"))]
mod workloads;

use report::{Kind, Report};
#[test]
#[cfg(not(feature = "perf-alloc"))]
#[ignore = "run explicitly with the documented performance command"]
fn interpreter_performance_suite() {
    let mut cost = Report::new(
        Kind::Cost,
        "performance-cost.txt",
        "risp performance: interpreter fuel accounting",
        "Fuel units describe reductions and the per-element charges assigned to list primitives. They are exact and machine-independent; they do not measure Rust execution time.".into(),
    );
    interpreter::cost(&mut cost);
    let mut failures = cost.finish();

    let mut timing = Report::new(
        Kind::Timing,
        "performance-timing.txt",
        "risp performance: elapsed time",
        "Each duration is the median of nine measured repetitions, with the observed min–max range shown. Ratios use medians. Timing targets are advisory; only fuel-accounting and functional checks fail the command.".into(),
    );
    interpreter::timing(&mut timing);
    workloads::timing(&mut timing);
    destruction::timing(&mut timing);
    failures.extend(timing.finish());

    assert!(
        failures.is_empty(),
        "{} behavioral or fuel-accounting check(s) failed; see performance-cost.txt and performance-timing.txt:\n  - {}",
        failures.len(),
        failures.join("\n  - ")
    );
}

#[test]
#[cfg(feature = "perf-alloc")]
#[ignore = "run explicitly with --features perf-alloc; not an elapsed-time benchmark"]
fn interpreter_allocation_suite() {
    let mut report = Report::new(
        Kind::Allocations,
        "performance-allocations.txt",
        "risp performance: allocator requests",
        "Current-thread successful System allocator requests in explicit windows. Fixture setup, validation and report writing are excluded. Requested bytes are cumulative requests, not live memory or RSS. This instrumented binary must not be used for elapsed-time comparisons.".into(),
    );
    destruction::allocations(&mut report);
    allocation_workloads::run(&mut report);
    assert!(report.finish().is_empty());
}

mod suite {
    #[cfg(not(feature = "perf-alloc"))]
    use crate::measure;
    use crate::{Env, EvalError, FuelMeter, LispContext, LispExp, Parser, eval};

    /// Minimal host for measuring interpreter fuel costs.
    #[derive(Debug, Clone)]
    pub(super) struct Meter {
        fuel: Arc<FuelMeter>,
    }

    use std::sync::Arc;

    impl Meter {
        fn new() -> Self {
            Self {
                fuel: Arc::new(FuelMeter::new(u32::MAX)),
            }
        }
    }

    impl PartialEq for Meter {
        fn eq(&self, other: &Self) -> bool {
            Arc::ptr_eq(&self.fuel, &other.fuel)
        }
    }

    impl LispContext for Meter {
        fn consume_fuel(&self, amount: u32) -> Result<(), EvalError<Meter>> {
            self.fuel.consume(amount).map_err(|_| EvalError::OutOfFuel)
        }

        fn log_diagnostic(&self, _msg: &str) {}
    }

    pub(super) struct Bench {
        pub ctx: Meter,
        pub env: Arc<Env<Meter>>,
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            // Named closures capture this root. Break fixture-owned cycles.
            self.env.variables.write().unwrap().clear();
            self.env.functions.write().unwrap().clear();
            self.env.macros.write().unwrap().clear();
        }
    }

    impl Bench {
        pub fn new() -> Self {
            let env = Env::new_root();
            crate::setup_base_env(env.clone());
            Self {
                ctx: Meter::new(),
                env,
            }
        }

        pub fn parse(&self, src: &str) -> LispExp<Meter> {
            Parser::new(&format!("(progn {src})"))
                .next()
                .unwrap_or_else(|e| panic!("benchmark source failed to parse: {e:?}\n{src}"))
        }

        pub fn run(&self, ast: &LispExp<Meter>) -> LispExp<Meter> {
            eval(ast, self.env.clone(), &self.ctx).expect("benchmark script failed to evaluate")
        }

        #[cfg(not(feature = "perf-alloc"))]
        pub fn cost(&self, ast: &LispExp<Meter>) -> u64 {
            measure(&self.ctx.fuel, || {
                self.run(ast);
            })
            .1
        }
    }

    /// An association list of N entries `(KEY . I)`, the key made from I.
    pub(super) fn alist(n: usize, key: impl Fn(usize) -> LispExp<Meter>) -> LispExp<Meter> {
        LispExp::proper_list(
            (0..n)
                .map(|i| LispExp::cons(key(i), LispExp::number(i as f64)))
                .collect(),
        )
    }

    /// A workload of the string primitives: key, label, prepared call and the
    /// value it must return.
    pub(super) type StringWorkload = (&'static str, &'static str, LispExp<Meter>, LispExp<Meter>);

    /// Bind the inputs of the string workloads in BENCH and return the calls.
    ///
    /// Shared by the timing and the allocation suites, so both measure the same
    /// operations on the same arguments.
    pub(super) fn string_workloads(bench: &Bench) -> Vec<StringWorkload> {
        let short = |c: &str| c.repeat(16);
        let words: Vec<String> = (0..64).map(|i| format!("word{i}")).collect();
        let fields: Vec<String> = (0..128).map(|i| format!("f{i}")).collect();
        let strings = |items: &[String]| {
            LispExp::proper_list(items.iter().cloned().map(LispExp::string).collect())
        };
        for (name, value) in [
            ("perf-a", LispExp::string(short("a"))),
            ("perf-b", LispExp::string(short("b"))),
            ("perf-c", LispExp::string(short("c"))),
            ("perf-long", LispExp::string("x".repeat(64))),
            ("perf-long-copy", LispExp::string("x".repeat(64))),
            ("perf-words", strings(&words)),
            ("perf-csv", LispExp::string(fields.join(","))),
            ("perf-accented", LispExp::string("é".repeat(64))),
        ] {
            bench.env.set_variable(name.into(), value);
        }
        vec![
            (
                "concat-3",
                "concat of three 16-byte strings",
                bench.parse("(concat perf-a perf-b perf-c)"),
                LispExp::string(format!("{}{}{}", short("a"), short("b"), short("c"))),
            ),
            (
                "string-equal-64",
                "string= on equal 64-byte strings",
                bench.parse("(string= perf-long perf-long-copy)"),
                LispExp::t(),
            ),
            (
                "string-join-64",
                "string-join of 64 words",
                bench.parse("(string-join perf-words \"-\")"),
                LispExp::string(words.join("-")),
            ),
            (
                "split-string-128",
                "split-string into 128 fields",
                bench.parse("(split-string perf-csv \",\")"),
                strings(&fields),
            ),
            (
                "format-2",
                "format with two %s",
                bench.parse("(format \"%s-%s\" perf-a perf-b)"),
                LispExp::string(format!("{}-{}", short("a"), short("b"))),
            ),
            (
                "substring-ascii-64",
                "substring of 32 of 64 ASCII characters",
                bench.parse("(substring perf-long 16 48)"),
                LispExp::string("x".repeat(32)),
            ),
            (
                "substring-utf8-64",
                "substring of 32 of 64 two-byte characters",
                bench.parse("(substring perf-accented 16 48)"),
                LispExp::string("é".repeat(32)),
            ),
        ]
    }

    /// Exact fuel scaling at `n`, `2n` and `4n`.
    #[cfg(not(feature = "perf-alloc"))]
    pub(super) struct Scaling {
        pub n: usize,
        pub c1: u64,
        pub c2: u64,
        pub c4: u64,
    }

    #[cfg(not(feature = "perf-alloc"))]
    impl Scaling {
        pub fn measure(bench: &Bench, n: usize, build: impl Fn(usize) -> String) -> Self {
            let cost_at = |size: usize| bench.cost(&bench.parse(&build(size)));
            Self {
                n,
                c1: cost_at(n),
                c2: cost_at(n * 2),
                c4: cost_at(n * 4),
            }
        }

        pub fn per_unit(&self) -> f64 {
            (self.c2 as f64 - self.c1 as f64) / self.n as f64
        }

        pub fn shape(&self) -> f64 {
            let first = self.c2 as f64 - self.c1 as f64;
            (self.c4 as f64 - self.c2 as f64) / first.max(f64::EPSILON)
        }

        pub fn counts(&self) -> String {
            format!(
                "{} at {}, {} at {}, {} at {}",
                self.c1,
                self.n,
                self.c2,
                self.n * 2,
                self.c4,
                self.n * 4
            )
        }
    }

    #[cfg(not(feature = "perf-alloc"))]
    pub(super) const SHAPE_TOLERANCE: f64 = 0.02;
}
