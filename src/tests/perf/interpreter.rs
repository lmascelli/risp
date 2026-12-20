//! Interpreter benchmarks using the minimal metering host in [`super::suite`].
use super::metrics::{per_unit_ns, ratio, repeat_elapsed, time_median};
use super::report::{Report, Row};
use super::suite::{Bench, Meter, SHAPE_TOLERANCE, Scaling};
use crate::{LispExp, Parser};

/// Iterations per scaling measurement. Large enough that the per-unit cost
/// dominates the fixed setup, small enough that four sizes stay quick.
const N: usize = 2_000;

/// Add the exact-cost sections. Every assertion in the suite is made here.
pub(super) fn cost(report: &mut Report) {
    eval_core(report);
    calls(report);
    list_primitives(report);
    association_lists(report);
}

fn eval_core(report: &mut Report) {
    let bench = Bench::new();
    bench.run(&bench.parse("(defun countdown (n) (if (= n 0) 0 (countdown (- n 1))))"));

    let loop_ = Scaling::measure(&bench, N, |n| {
        format!("(setq i 0) (while (< i {n}) (setq i (+ i 1)))")
    });
    let tail = Scaling::measure(&bench, N, |n| format!("(countdown {n})"));

    // This depth also checks trampoline stack safety without a second workload.
    bench.run(&bench.parse("(countdown 100000)"));

    report.section(
        "EVALUATOR CORE LOOP",
        "Special-form dispatch, variable lookup and primitive invocation, exercised\n\
         together. These counts describe charged Lisp work, not Rust execution time.\n\
         Elapsed rows separately expose implementation overhead that fuel cannot see.",
        vec![
            scaling_row(
                "eval/loop-iteration",
                "while iteration",
                &loop_,
                "units/iteration",
            ),
            scaling_row("eval/tail-call", "tail call", &tail, "units/frame"),
        ],
    );

    linear(report, "while iteration", &loop_);
    linear(report, "tail call", &tail);
    report.verdict(
        true,
        "tail-call stack",
        "100,000 tail-recursive frames ran without growing the Rust stack",
    );
}

fn calls(report: &mut Report) {
    let bench = Bench::new();
    bench.run(&bench.parse("(defun inc (x) (+ x 1))"));
    bench.run(&bench.parse("(defmacro inc-macro (x) (list '+ x 1))"));

    let inline = Scaling::measure(&bench, N, |n| {
        format!("(setq i 0) (while (< i {n}) (setq i (+ i 1)))")
    });
    let called = Scaling::measure(&bench, N, |n| {
        format!("(setq i 0) (while (< i {n}) (setq i (inc i)))")
    });
    let expanded = Scaling::measure(&bench, N, |n| {
        format!("(setq i 0) (while (< i {n}) (setq i (inc-macro i)))")
    });

    let call_overhead = called.per_unit() - inline.per_unit();
    let macro_overhead = expanded.per_unit() - called.per_unit();

    report.section(
        "CALLS",
        "What a user-defined call costs over the same arithmetic written inline:\n\
         argument evaluation, a child `Env`, parameter binding, the trampolined body.\n\
         And what a macro costs over a function -- macros are re-expanded on every\n\
         evaluation, never cached, so each invocation rebuilds its expansion before it\n\
         can run it. These are the numbers that would move if frames were pooled, if\n\
         binding stopped allocating per call, or if expansion were memoised.",
        vec![
            scaling_row("call/inline", "inline (+ i 1)", &inline, "units/iteration"),
            scaling_row("call/function", "via (inc i)", &called, "units/iteration"),
            scaling_row(
                "call/macro",
                "via (inc-macro i)",
                &expanded,
                "units/iteration",
            ),
            Row::new(
                "call/function-overhead",
                "  function overhead",
                call_overhead,
                format!("{call_overhead:+.3}"),
                "units a call adds over inline",
            ),
            Row::new(
                "call/macro-overhead",
                "  macro overhead",
                macro_overhead,
                format!("{macro_overhead:+.3}"),
                "units expansion adds over a call",
            ),
        ],
    );

    linear(report, "function call", &called);
    linear(report, "macro call", &expanded);
}

fn list_primitives(report: &mut Report) {
    let bench = Bench::new();

    // `cons` must share its tail so cons-then-reverse accumulation remains linear.
    let cons = Scaling::measure(&bench, N, |n| {
        format!(
            "(setq acc nil) (setq i 0) \
             (while (< i {n}) (setq acc (cons i acc)) (setq i (+ i 1))) \
             (length acc)"
        )
    });

    // Walking primitives are measured on a list built *outside* the
    // measurement, so what is counted is the walk and not the construction.
    let walk = |src: &'static str| -> Scaling {
        let bench = Bench::new();
        Scaling::measure(&bench, N, move |n| {
            format!(
                "(setq lst nil) (setq i 0) \
                 (while (< i {n}) (setq lst (cons i lst)) (setq i (+ i 1)))"
            ) + " "
                + src
        })
    };
    // Each of these includes the same construction loop, so the *shape* is what
    // matters here; the per-element figure is construction plus the walk.
    let length = walk("(length lst)");
    let reverse = walk("(reverse lst)");
    let member = walk("(member -1 lst)");

    // The cost the walk itself adds, isolated by differencing against a run
    // that builds the identical list and does nothing with it.
    let build_only = walk("nil");
    let per_element = |s: &Scaling| s.per_unit() - build_only.per_unit();

    report.section(
        "LIST PRIMITIVES",
        "Accumulation, and the primitives that walk what was accumulated.\n\
         The per-element charge on the walking primitives is not bookkeeping: the\n\
         evaluator charges per reduction step, so before these were priced by length\n\
         `(length lst)` cost one unit whether the list held three elements or a\n\
         hundred thousand, and the execution budget bounded the number of steps\n\
         rather than the amount of work. The execution-budget section of the timing\n\
         report shows what that cost in practice.",
        vec![
            scaling_row("list/cons", "cons accumulation", &cons, "units/element"),
            scaling_row(
                "list/build",
                "build only (control)",
                &build_only,
                "units/element",
            ),
            scaling_row(
                "list/length",
                "build + (length lst)",
                &length,
                "units/element",
            ),
            scaling_row(
                "list/reverse",
                "build + (reverse lst)",
                &reverse,
                "units/element",
            ),
            scaling_row(
                "list/member",
                "build + (member .. lst)",
                &member,
                "units/element",
            ),
            Row::new(
                "list/length-walk",
                "  (length lst) alone",
                per_element(&length),
                format!("{:.3}", per_element(&length)),
                "units per element walked",
            ),
            Row::new(
                "list/reverse-walk",
                "  (reverse lst) alone",
                per_element(&reverse),
                format!("{:.3}", per_element(&reverse)),
                "units per element walked",
            ),
            Row::new(
                "list/member-walk",
                "  (member .. lst) alone",
                per_element(&member),
                format!("{:.3}", per_element(&member)),
                "units per element walked",
            ),
        ],
    );

    linear(report, "cons accumulation", &cons);
    linear(report, "(length LIST)", &length);
    linear(report, "(reverse LIST)", &reverse);
    linear(report, "(member ELT LIST)", &member);

    for (name, cost) in [
        ("length", per_element(&length)),
        ("reverse", per_element(&reverse)),
        ("member", per_element(&member)),
    ] {
        report.verdict(
            cost >= 0.9,
            format!("{name} charges per element"),
            format!(
                "`{name}` charges {cost:.2} units per element walked -- a list-walking \
                 primitive must be priced by length, or the budget bounds steps, not work"
            ),
        );
    }
}

fn association_lists(report: &mut Report) {
    // Built entry by entry in front of the lookup, as the list walks above are,
    // and differenced against the same construction alone.
    let walk = |src: &'static str| -> Scaling {
        let bench = Bench::new();
        Scaling::measure(&bench, N, move |n| {
            format!(
                "(setq alist nil) (setq i 0) \
                 (while (< i {n}) (setq alist (cons (cons i i) alist)) (setq i (+ i 1)))"
            ) + " "
                + src
        })
    };
    let build_only = walk("nil");
    let assq = walk("(assq -1 alist)");
    let assoc = walk("(assoc -1 alist)");
    let per_entry = |s: &Scaling| s.per_unit() - build_only.per_unit();

    report.section(
        "ASSOCIATION LISTS",
        "Lookups for a key that is not there, so every entry is visited. As for the\n\
         list walks, the charge must follow the entries visited: a lookup priced as\n\
         one step would let the budget bound steps rather than work.",
        vec![
            scaling_row(
                "alist/build",
                "build only (control)",
                &build_only,
                "units/entry",
            ),
            scaling_row(
                "alist/assq",
                "build + (assq .. alist)",
                &assq,
                "units/entry",
            ),
            scaling_row(
                "alist/assoc",
                "build + (assoc .. alist)",
                &assoc,
                "units/entry",
            ),
            Row::new(
                "alist/assq-walk",
                "  (assq .. alist) alone",
                per_entry(&assq),
                format!("{:.3}", per_entry(&assq)),
                "units per entry visited",
            ),
            Row::new(
                "alist/assoc-walk",
                "  (assoc .. alist) alone",
                per_entry(&assoc),
                format!("{:.3}", per_entry(&assoc)),
                "units per entry visited",
            ),
        ],
    );

    linear(report, "(assq KEY ALIST)", &assq);
    linear(report, "(assoc KEY ALIST)", &assoc);

    for (name, cost) in [("assq", per_entry(&assq)), ("assoc", per_entry(&assoc))] {
        report.verdict(
            cost >= 0.9,
            format!("{name} charges per entry"),
            format!(
                "`{name}` charges {cost:.2} units per entry visited -- a lookup must be \
                 priced by the entries it walks, or the budget bounds steps, not work"
            ),
        );
    }
}

pub(super) fn timing(report: &mut Report) {
    parser(report);
    scope_depth(report);
}

fn parser(report: &mut Report) {
    // Parsing is not fuel-metered; measure its scaling with elapsed time.
    let build = |n: usize| {
        let mut src = String::from("(progn ");
        for i in 0..n {
            src.push_str(&format!(
                "(defun helper-{i} (a b) \"Doc.\" (if (< a b) (+ a b) (list a b {i}))) "
            ));
        }
        src.push(')');
        src
    };

    // Use a workload long enough to reduce scheduler noise in timing ratios.
    const FORMS: usize = 4_000;
    let measure = |src: &str, phase: &str| {
        repeat_elapsed(|| {
            if phase == "drop" {
                let ast: LispExp<Meter> = Parser::new(src).next().expect("source must parse");
                let start = std::time::Instant::now();
                drop(std::hint::black_box(ast));
                start.elapsed()
            } else {
                let start = std::time::Instant::now();
                let parsed = Parser::new(std::hint::black_box(src)).next::<Meter>();
                if phase == "parse-and-drop" {
                    drop(std::hint::black_box(parsed.expect("source must parse")));
                    start.elapsed()
                } else {
                    let elapsed = start.elapsed();
                    let ast = parsed.expect("source must parse");
                    assert!(matches!(ast, LispExp::Form(_)));
                    std::hint::black_box(&ast);
                    drop(ast);
                    elapsed
                }
            }
        })
    };
    let small_src = build(FORMS);
    let large_src = build(FORMS * 2);
    let mut rows = Vec::new();
    for (phase, label) in [
        ("parse", "parse only"),
        ("drop", "release prepared AST"),
        ("parse-and-drop", "parse + release AST"),
    ] {
        let small = measure(&small_src, phase);
        let large = measure(&large_src, phase);
        let growth = ratio(large.as_secs_f64(), small.as_secs_f64());
        rows.push(Row::timed(
            format!("parser/v2/{phase}/form-ns"),
            label,
            per_unit_ns(small, FORMS as u64),
            small.display_ns_per_unit(FORMS as u64, "ns/source-form"),
            "4,000 source forms; nine samples after one warm-up",
        ));
        rows.push(Row::new(
            format!("parser/v2/{phase}/growth"),
            format!("{label}: doubling source"),
            growth,
            format!("{growth:.2}x"),
            "ratio of medians at 8,000 vs 4,000 source forms; advisory",
        ));
    }
    report.section(
        "PARSER AND AST LIFETIME",
        "Parsing and AST destruction have separate measured intervals, alongside their combined lifetime cost. Source construction is always excluded. Isolated parse and drop samples have different cache histories; their medians need not sum to the combined median. Keys are versioned because the original parser row included destruction.",
        rows,
    );
}

fn scope_depth(report: &mut Report) {
    // Lookup cost grows with lexical depth, but fuel charges it as one step.
    // Measure elapsed time to expose the additional parent-chain traversal.
    const ITERS: usize = 20_000;
    const DEPTH: usize = 12;

    let bench = Bench::new();
    // `i` is created at the root first, so the `setq` inside the nested `let`s
    // updates that root binding -- walking the whole chain to reach it --
    // rather than shadowing it locally.
    bench.run(&bench.parse("(setq i 0)"));

    let nested = |depth: usize| {
        let mut src = String::new();
        for d in 0..depth {
            src.push_str(&format!("(let ((pad{d} 0)) "));
        }
        src.push_str(&format!(
            "(setq i 0) (while (< i {ITERS}) (setq i (+ i 1)))"
        ));
        src.push_str(&")".repeat(depth));
        bench.parse(&src)
    };

    let shallow_ast = nested(0);
    let deep_ast = nested(DEPTH);
    let shallow = time_median(|| {
        bench.run(&shallow_ast);
    });
    let deep = time_median(|| {
        bench.run(&deep_ast);
    });

    let ns = per_unit_ns(shallow, ITERS as u64);
    let penalty = ratio(deep.as_secs_f64(), shallow.as_secs_f64());

    report.section(
        "SCOPE CHAIN",
        "The same loop run at the top level and inside 12 nested `let`s. Lookup walks\n\
         the environment chain by name, so the gap between these two is what nesting\n\
         costs. Lexical addressing would collapse it toward 1.00x.",
        vec![
            Row::timed(
                "eval/step-ns",
                "eval step at depth 0",
                ns,
                shallow.display_ns_per_unit(ITERS as u64, "ns/iteration"),
                "median; loop at scope depth 0",
            ),
            Row::new(
                "scope/depth-penalty",
                format!("depth {DEPTH} vs depth 0"),
                penalty,
                format!("{penalty:.2}x"),
                "advisory target: below 12x",
            ),
        ],
    );
}

fn scaling_row(key: &str, label: &str, s: &Scaling, unit: &str) -> Row {
    Row::new(
        key,
        label,
        s.per_unit(),
        format!("{:.3}", s.per_unit()),
        format!("{unit}; shape {:.3}  [{}]", s.shape(), s.counts()),
    )
}

/// Assert that an operation is exactly linear, and record the check.
fn linear(report: &mut Report, name: &str, s: &Scaling) {
    let shape = s.shape();
    report.verdict(
        (shape - 2.0).abs() <= SHAPE_TOLERANCE,
        format!("{name} is linear"),
        format!(
            "{name} scales at {shape:.3} (2.000 is linear, 4.000 quadratic) -- {}",
            s.counts()
        ),
    );
}
