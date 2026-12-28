//! Allocation windows complementing the destruction-only measurements.
use super::allocations::{Counts, measure};
use super::report::{Report, Row};
use super::suite::{Bench, alist, string_workloads};
use crate::{LispExp, Parser, set_remaining};
use std::hint::black_box;

fn rows(key: &str, label: &str, counts: Counts) -> Vec<Row> {
    [
        ("alloc", "alloc calls", counts.allocs),
        ("realloc", "realloc calls", counts.reallocs),
        ("bytes", "requested bytes", counts.requested_bytes),
    ]
    .into_iter()
    .map(|(suffix, metric, value)| {
        Row::new(
            format!("allocation/v1/{key}/{suffix}"),
            format!("{label}: {metric}"),
            value as f64,
            value.to_string(),
            "one operation; inputs prepared outside counting; output release excluded",
        )
    })
    .collect()
}

pub(super) fn run(report: &mut Report) {
    let mut measured = Vec::new();
    let make_list =
        || LispExp::<()>::proper_list((0..4_096).map(|i| LispExp::number(i as f64)).collect());
    let (list, counts) = measure(|| black_box(make_list()));
    measured.extend(rows("build-list4096", "build 4,096-cell list", counts));
    let other = make_list();

    // Warm symbol interning and any one-time implementation state.
    black_box(&list == &other);
    let (equal, counts) = measure(|| black_box(black_box(&list) == black_box(&other)));
    assert!(equal);
    measured.extend(rows(
        "equal-list4096",
        "compare equal 4,096-cell lists",
        counts,
    ));

    drop(format!("{list:?}"));
    let (text, counts) = measure(|| black_box(format!("{:?}", black_box(&list))));
    assert!(text.starts_with("(0 1 2 "));
    measured.extend(rows("format-list4096", "format 4,096-cell list", counts));
    drop(text);

    let source = format!("(progn {})", "(+ 1 2) ".repeat(512));
    drop(
        Parser::new(&source)
            .next::<()>()
            .expect("fixture must parse"),
    );
    let (ast, counts) = measure(|| black_box(Parser::new(black_box(&source)).next::<()>()));
    let ast = ast.expect("fixture must parse");
    measured.extend(rows(
        "parse512-warm",
        "parse 512 forms, warmed symbols",
        counts,
    ));
    drop(ast);

    let bench = Bench::new();
    bench.run(&bench.parse("(defun perf-alloc-inc (x) (+ x 1))"));
    let ast = bench.parse("(perf-alloc-inc 41)");
    set_remaining(u32::MAX);
    drop(bench.run(&ast));
    set_remaining(u32::MAX);
    let (value, counts) = measure(|| black_box(bench.run(black_box(&ast))));
    assert_eq!(value, LispExp::number(42.0));
    measured.extend(rows(
        "function-call",
        "one prepared user-function call",
        counts,
    ));

    let strings = Bench::new();
    for (key, label, ast, expected) in string_workloads(&strings) {
        set_remaining(u32::MAX);
        drop(strings.run(&ast));
        set_remaining(u32::MAX);
        let (value, counts) = measure(|| black_box(strings.run(black_box(&ast))));
        assert_eq!(value, expected, "{key}");
        measured.extend(rows(&format!("string-{key}"), label, counts));
    }

    let alists = Bench::new();
    alists.env.set_variable(
        "perf-symbol-alist".into(),
        alist(20, |i| LispExp::symbol(format!("k{i}"))),
    );
    alists.env.set_variable(
        "perf-number-alist".into(),
        alist(4_096, |i| LispExp::number(i as f64)),
    );
    for (key, label, source) in [
        (
            "assq-hit-20",
            "assq, key in the last of 20 entries",
            "(assq 'k19 perf-symbol-alist)",
        ),
        (
            "assoc-miss-4096",
            "assoc, missing key over 4,096 entries",
            "(assoc -1 perf-number-alist)",
        ),
    ] {
        let ast = alists.parse(source);
        set_remaining(u32::MAX);
        drop(alists.run(&ast));
        set_remaining(u32::MAX);
        let (value, counts) = measure(|| black_box(alists.run(black_box(&ast))));
        assert_eq!(value.is_nil(), key.ends_with("4096"), "{key}");
        measured.extend(rows(key, label, counts));
    }

    report.section(
        "OPERATION ALLOCATIONS",
        "Prepared, warmed operations help track future changes in parsing, value construction, comparison, formatting and call frames. List construction intentionally includes its input Vec and cons allocations. Counters include successful Rust System allocator requests on this thread only. Outputs are retained until the window closes; bytes are cumulative requested sizes, not live or peak memory. Allocations optimized away by the compiler cannot be counted.",
        measured,
    );
}

#[cfg(test)]
mod tests {
    use super::super::allocations::measure;
    use super::super::suite::Bench;
    use crate::{EvalError, LispExp, set_remaining};
    use std::hint::black_box;

    #[test]
    fn setq_of_bound_variables_allocates_nothing() {
        let bench = Bench::new();
        bench
            .env
            .set_variable("perf-a".into(), LispExp::number(0.0));
        bench
            .env
            .set_variable("perf-b".into(), LispExp::number(0.0));
        let ast = bench.parse("(setq perf-a 1 perf-b perf-a)");
        set_remaining(u32::MAX);
        drop(bench.run(&ast));
        set_remaining(u32::MAX);
        let (value, counts) = measure(|| black_box(bench.run(black_box(&ast))));
        assert_eq!(value, LispExp::number(1.0));
        assert_eq!(counts.allocs + counts.reallocs, 0, "{counts:?}");
    }

    #[test]
    fn numeric_comparisons_allocate_nothing() {
        let bench = Bench::new();
        let args = [
            LispExp::number(1.0),
            LispExp::number(2.0),
            LispExp::number(2.0),
        ];
        let comparisons = ["=", "<", ">", "<=", ">="].map(|name| {
            let Some(LispExp::Primitive(primitive)) = bench.env.get_function(name) else {
                panic!("{name} is not a primitive");
            };
            let pointer = primitive.pointer;
            // Warm the interned t and nil the results share.
            drop(pointer(&args, bench.env.clone(), &bench.ctx));
            (name, pointer)
        });
        for (name, pointer) in comparisons {
            let (value, counts) =
                measure(|| black_box(pointer(black_box(&args), bench.env.clone(), &bench.ctx)));
            assert!(value.is_ok(), "{name}");
            assert_eq!(counts.allocs + counts.reallocs, 0, "{name}: {counts:?}");
        }
    }

    #[test]
    fn a_list_the_budget_cannot_pay_for_is_not_collected() {
        let bench = Bench::new();
        let long = LispExp::proper_list((0..100_000).map(|n| LispExp::number(n as f64)).collect());
        let args = [LispExp::symbol("list".into()), long];
        let Some(LispExp::Primitive(primitive)) = bench.env.get_function("apply") else {
            panic!("apply is not a primitive");
        };
        let pointer = primitive.pointer;
        set_remaining(10);
        let (value, counts) =
            measure(|| black_box(pointer(black_box(&args), bench.env.clone(), &bench.ctx)));
        set_remaining(u32::MAX);
        assert_eq!(value, Err(EvalError::OutOfFuel));
        // The ten cells paid for take under a kilobyte; the whole list,
        // collected before charging, requested megabytes.
        assert!(counts.requested_bytes < 64 * 1024, "{counts:?}");
    }

    #[test]
    fn make_string_refused_by_the_budget_allocates_nothing() {
        let bench = Bench::new();
        let args = [LispExp::number(1e9), LispExp::string("x".into())];
        let Some(LispExp::Primitive(primitive)) = bench.env.get_function("make-string") else {
            panic!("make-string is not a primitive");
        };
        let pointer = primitive.pointer;
        set_remaining(10);
        let (value, counts) =
            measure(|| black_box(pointer(black_box(&args), bench.env.clone(), &bench.ctx)));
        set_remaining(u32::MAX);
        assert_eq!(value, Err(EvalError::OutOfFuel));
        assert_eq!(counts.allocs + counts.reallocs, 0, "{counts:?}");
    }

    #[test]
    fn format_allocates_only_its_result() {
        let bench = Bench::new();
        let Some(LispExp::Primitive(primitive)) = bench.env.get_function("format") else {
            panic!("format is not a primitive");
        };
        let pointer = primitive.pointer;
        let args = [
            LispExp::string("%s, %S and 100%%".into()),
            LispExp::string("é".repeat(16)),
            LispExp::symbol("a-symbol-name".into()),
        ];
        assert!(pointer(&args, bench.env.clone(), &bench.ctx).is_ok());
        let (value, counts) =
            measure(|| black_box(pointer(black_box(&args), bench.env.clone(), &bench.ctx)));
        assert!(value.is_ok());
        // The String of the result, made large enough at once, and its Arc.
        assert_eq!((counts.allocs, counts.reallocs), (2, 0), "{counts:?}");
    }

    #[test]
    fn split_string_allocates_only_its_pieces() {
        let bench = Bench::new();
        let Some(LispExp::Primitive(primitive)) = bench.env.get_function("split-string") else {
            panic!("split-string is not a primitive");
        };
        let pointer = primitive.pointer;
        let fields = vec!["field"; 128].join(",");
        let cases = [
            vec![LispExp::string(fields.clone()), LispExp::string(",".into())],
            vec![LispExp::string(fields.replace(',', " "))],
            vec![LispExp::string("x".repeat(128)), LispExp::string("".into())],
        ];
        for args in cases {
            // The first call of a thread also sets up its thread-local state.
            assert!(pointer(&args, bench.env.clone(), &bench.ctx).is_ok());
            let (value, counts) =
                measure(|| black_box(pointer(black_box(&args), bench.env.clone(), &bench.ctx)));
            assert!(value.is_ok());
            // Each of the 128 pieces: its String, the Arc that holds it and
            // its cons cell. No Vec of the pieces, so no reallocation.
            assert_eq!((counts.allocs, counts.reallocs), (3 * 128, 0), "{counts:?}");
        }
    }

    #[test]
    fn substring_allocates_only_its_result() {
        let bench = Bench::new();
        let Some(LispExp::Primitive(primitive)) = bench.env.get_function("substring") else {
            panic!("substring is not a primitive");
        };
        let pointer = primitive.pointer;
        for text in ["x".repeat(64), "é".repeat(64)] {
            let args = [
                LispExp::string(text),
                LispExp::number(16.0),
                LispExp::number(48.0),
            ];
            let (value, counts) =
                measure(|| black_box(pointer(black_box(&args), bench.env.clone(), &bench.ctx)));
            assert!(value.is_ok());
            // The String of the result and the Arc that holds it.
            assert_eq!((counts.allocs, counts.reallocs), (2, 0), "{counts:?}");
        }
    }
}
