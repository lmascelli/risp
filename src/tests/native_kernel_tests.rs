//! That a kernel comes to the same as machine code and interpreted, and when
//! it is the one or the other. What it comes to is in `kernel_tests.rs`.
#[cfg(test)]
mod tests {
    use crate::{
        Env, EvalError, Lambda, LispContext, LispExp, Parser, eval, lisp_display, setup_base_env,
    };
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Barrier, Mutex, Weak};

    /// A host with a budget, which can also interrupt the program once it has
    /// spent so much, and that keeps what it is told.
    #[derive(Clone, Debug)]
    struct Host(Arc<Kept>);

    #[derive(Debug)]
    struct Kept {
        spent: AtomicU64,
        budget: AtomicU64,
        interrupt_after: AtomicU64,
        log: Mutex<Vec<String>>,
        frames: Mutex<Vec<String>>,
        files: Files,
        /// The keys it was asked for, and those it was given a file for.
        asked: Mutex<Vec<String>>,
        given: Mutex<Vec<String>>,
    }

    /// The machine code that hosts keep, by its key.
    type Files = Arc<Mutex<BTreeMap<String, Vec<u8>>>>;

    impl PartialEq for Host {
        fn eq(&self, other: &Self) -> bool {
            Arc::ptr_eq(&self.0, &other.0)
        }
    }

    impl LispContext for Host {
        fn consume_fuel(&self, amount: u32) -> Result<(), EvalError<Self>> {
            let amount = u64::from(amount);
            let spent = self.0.spent.fetch_add(amount, Ordering::Relaxed) + amount;
            if spent > self.0.interrupt_after.load(Ordering::Relaxed) {
                return Err(quit());
            }
            if spent > self.0.budget.load(Ordering::Relaxed) {
                return Err(EvalError::OutOfFuel);
            }
            Ok(())
        }

        fn log_diagnostic(&self, message: &str) {
            self.0.log.lock().unwrap().push(message.into());
        }

        fn load_kernel(&self, _: &Env<Self>, key: &str) -> Option<Vec<u8>> {
            self.0.asked.lock().unwrap().push(key.into());
            self.0.files.lock().unwrap().get(key).cloned()
        }

        fn save_kernel(&self, _: &Env<Self>, key: &str, bytes: &[u8]) {
            self.0.given.lock().unwrap().push(key.into());
            self.0
                .files
                .lock()
                .unwrap()
                .insert(key.into(), bytes.into());
        }

        fn push_call_frame(&self, frame: &str) {
            self.0.frames.lock().unwrap().push(frame.into());
        }

        fn pop_call_frame(&self) {
            self.0.frames.lock().unwrap().pop();
        }

        fn call_frame_depth(&self) -> usize {
            self.0.frames.lock().unwrap().len()
        }

        fn truncate_call_frames(&self, depth: usize) {
            self.0.frames.lock().unwrap().truncate(depth);
        }
    }

    fn quit() -> EvalError<Host> {
        EvalError::Signal {
            symbol: LispExp::symbol("quit".into()),
            data: LispExp::nil(),
        }
    }

    type Answer = Result<LispExp<Host>, EvalError<Host>>;

    /// A program with its host.
    struct Lisp {
        env: Arc<Env<Host>>,
        host: Host,
    }

    impl Lisp {
        /// With `kernel-compilation` set to MODE, after the forms of SOURCE.
        fn new(mode: &str, source: &str) -> Self {
            Self::with(&Files::default(), mode, source)
        }

        /// As another run of the program, with the FILES of those before.
        fn with(files: &Files, mode: &str, source: &str) -> Self {
            let env = Env::new_root();
            setup_base_env(env.clone());
            let lisp = Self {
                env,
                host: Host(Arc::new(Kept {
                    spent: AtomicU64::new(0),
                    budget: AtomicU64::new(u64::MAX),
                    interrupt_after: AtomicU64::new(u64::MAX),
                    log: Mutex::default(),
                    frames: Mutex::default(),
                    files: files.clone(),
                    asked: Mutex::default(),
                    given: Mutex::default(),
                })),
            };
            lisp.run(&format!("(setq kernel-compilation '{mode})"));
            // They have no notation.
            lisp.run("(setq inf (* 1e300 1e300) -inf (- inf) nan (- inf inf))");
            lisp.run(source);
            lisp
        }

        fn eval(&self, source: &str) -> Answer {
            let form = Parser::new(&format!("(progn {source})")).next().unwrap();
            eval(&form, self.env.clone(), &self.host)
        }

        /// The value of the last form of SOURCE, as text.
        fn run(&self, source: &str) -> String {
            match self.eval(source) {
                Ok(value) => lisp_display(&value),
                Err(error) => panic!("{source}: {error:?}"),
            }
        }

        /// What SOURCE comes to with so much fuel.
        fn eval_within(&self, fuel: u64, source: &str) -> Answer {
            self.host.0.spent.store(0, Ordering::Relaxed);
            self.host.0.budget.store(fuel, Ordering::Relaxed);
            let answer = self.eval(source);
            self.host.0.budget.store(u64::MAX, Ordering::Relaxed);
            answer
        }

        /// How much fuel SOURCE takes.
        fn cost(&self, source: &str) -> u64 {
            self.host.0.spent.store(0, Ordering::Relaxed);
            self.run(source);
            self.host.0.spent.load(Ordering::Relaxed)
        }

        fn status(&self, name: &str) -> String {
            self.run(&format!("(kernel-status '{name})"))
        }

        fn log(&self) -> Vec<String> {
            self.host.0.log.lock().unwrap().clone()
        }
    }

    /// An answer as text, where 0 is not -0, as `prin1` would have it.
    fn exactly(answer: &Answer) -> String {
        match answer {
            Ok(LispExp::Number(n)) => format!("{n:?}"),
            Ok(LispExp::Vector(items)) => items
                .iter()
                .map(|item| format!("{} ", exactly(&Ok(item.clone()))))
                .collect(),
            other => format!("{other:?}"),
        }
    }

    /// The number just below one half. On some systems it is rounded to 1: here
    /// too, the machine code has to do as the interpreter does.
    const NEAR_HALF: &str = "0.49999999999999994";

    /// Numbers by chance, but the same ones each time.
    struct Dice(u64);

    impl Dice {
        fn below(&mut self, limit: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 8) as usize % limit
        }

        fn one_of<'a>(&mut self, choices: &[&'a str]) -> &'a str {
            choices[self.below(choices.len())]
        }

        /// An argument of the type KIND, or almost.
        fn argument(&mut self, kind: &str) -> String {
            match kind {
                "number" => self.one_of(&[
                    "0", "1", "-1", "2", "3", "7", "12", NEAR_HALF, "0.5", "2.5", "-2.5", "-0.0",
                    "1e300", "1000000", "inf", "-inf", "nan",
                ]),
                "boolean" => self.one_of(&["t", "nil"]),
                "string" => self.one_of(&[
                    "\"\"",
                    "\"casa\"",
                    "\"cassa\"",
                    "\"perché\"",
                    "\"日本語 e 🎉\"",
                ]),
                _ => {
                    let mut items = String::new();
                    for _ in 0..self.below(6) {
                        let item = self.one_of(&["0", "-0.0", "1", "2", "-3", "4.25", "nan"]);
                        items += &format!(" {item}");
                    }
                    if self.below(20) == 0 {
                        items += " 'x";
                    }
                    return format!("(vector{items})");
                }
            }
            .into()
        }
    }

    /// The name of the kernel that FORM, a `defkernel`, defines, and the types
    /// of its parameters.
    fn signature(form: &LispExp<Host>) -> (String, Vec<String>) {
        let LispExp::Form(form) = form else {
            panic!("not a definition: {form:?}");
        };
        let params = match &form[2] {
            LispExp::Form(params) => params.iter().map(|param| match param {
                LispExp::Form(pair) => lisp_display(&pair[1]),
                _ => panic!("not a parameter: {param:?}"),
            }),
            other => panic!("not a list of parameters: {other:?}"),
        };
        (lisp_display(&form[1]), params.collect())
    }

    /// Call each kernel that SOURCE defines so many TIMES in all ways, and
    /// check that the answers are the same, errors included. All must compile,
    /// unless there are MISTAKES in the types.
    fn compare(source: &str, times: usize, dice: &mut Dice, mistakes: bool) {
        // With NaN, a loop may never end.
        const FUEL: u64 = 100_000;
        let files = Files::default();
        let interpreted = Lisp::new("nil", source);
        // The second has the machine code from the first.
        let compiled = ["first", "second"].map(|run| (run, Lisp::with(&files, "aot", source)));
        let mut parser = Parser::new(source);
        while let Ok(form) = parser.next::<Host>() {
            let (name, kinds) = signature(&form);
            for _ in 0..times {
                let args: Vec<_> = kinds.iter().map(|kind| dice.argument(kind)).collect();
                let call = format!("({name} {})", args.join(" "));
                let expected = interpreted.eval_within(FUEL, &call);
                for (run, compiled) in &compiled {
                    let answer = compiled.eval_within(FUEL, &call);
                    // The machine code spends less, so it can go on longer.
                    let unknown = matches!(
                        expected,
                        Err(EvalError::OutOfFuel | EvalError::EvalDepthExceeded)
                    );
                    assert!(
                        unknown || exactly(&answer) == exactly(&expected),
                        "{call}\nis {}\nand interpreted {}\nin the {run} run of {source}",
                        exactly(&answer),
                        exactly(&expected),
                    );
                }
            }
            assert_eq!(interpreted.status(&name), "(interpreted)");
            for (run, compiled) in &compiled {
                let status = compiled.status(&name);
                let refused =
                    mistakes && status.starts_with("(refused") && !status.contains("panic");
                // Two kernels that are the same have one file, even in one run.
                let is_good =
                    refused || status == "(loaded)" || status == "(compiled)" && *run == "first";
                assert!(is_good, "{name}: {status} in the {run} run of {source}");
            }
        }
    }

    /// One for each thing that is easy to translate wrong.
    const KERNELS: &str = "
      (defkernel sums ((a number) (b number) (c number)) number
        (+ (+ a) (+ a b) (+ a b c) (+ 1 a) (+ a 1) (+ -0.0 a) (+)))
      (defkernel doubled ((a number)) number (+ a a))
      (defkernel products ((a number) (b number)) number (+ (* a) (* a b) (* a b -1) (*)))
      (defkernel negative ((a number)) number (- a))
      (defkernel positive ((a number)) number (abs a))
      (defkernel differences ((a number) (b number)) number (- (- a b) (- b) (1- a) (1+ b)))
      (defkernel ratio ((a number) (b number) (c number)) number (/ a b c))
      (defkernel inverse ((a number)) number (/ a))
      (defkernel remainder ((a number) (b number)) number (mod a b))
      (defkernel percent ((a number) (b number)) number (% a b))
      (defkernel least ((a number) (b number) (c number)) number (min a b c))
      (defkernel most ((a number) (b number) (c number)) number (max a b c))
      (defkernel least-of-one ((a number)) number (- (min a) (max a)))
      (defkernel root ((a number)) number (sqrt a))
      (defkernel power ((a number) (b number)) number (expt a b))
      (defkernel down ((a number)) number (floor a))
      (defkernel up ((a number)) number (ceiling a))
      (defkernel near ((a number)) number (round a))
      (defkernel cut ((a number)) number (truncate a))
      (defkernel down-by ((a number) (b number)) number (floor a b))
      (defkernel up-by ((a number) (b number)) number (ceiling a b))
      (defkernel near-by ((a number) (b number)) number (round a b))
      (defkernel cut-by ((a number) (b number)) number (truncate a b))
      (defkernel first-error ((a number) (v vector)) number (/ (sqrt a) 0 (aref v 9)))
      (defkernel same ((a number) (b number) (c number)) boolean (= a b c))
      (defkernel rising ((a number) (b number) (c number)) boolean (< a b c))
      (defkernel falling ((a number) (b number) (c number)) boolean (> a b c))
      (defkernel not-falling ((a number) (b number) (c number)) boolean (<= a b c))
      (defkernel not-rising ((a number) (b number) (c number)) boolean (>= a b c))
      (defkernel alone ((a number)) boolean (and (= a) (< a) (> a) (<= a) (>= a)))
      (defkernel logic ((a number) (b number) (p boolean)) boolean
        (or (and p (< a b) (not (= a 0))) (unless (> a 1) (<= b a)) (null (when p (>= a b)))))
      (defkernel all ((p boolean) (q boolean) (r boolean)) boolean (and p q r))
      (defkernel any ((p boolean) (q boolean) (r boolean)) boolean (or p q r))
      (defkernel anything-is-true ((a number) (v vector) (s string)) boolean
        (and (if a t) (not (not v)) (cond (s t)) (if (or nil a) t) (if (and t v) t)))
      (defkernel pick ((a number)) number
        (cond ((< a -1) 10)
              ((< a 0) (let ((b (* a 2))) (- b)))
              ((and a (= a 0)) 7)
              (t (if (> a 5) (when (> a 6) nil) a) a)))
      (defkernel first-that-is ((p boolean) (q boolean)) boolean (cond (p) (q nil) ((not q))))
      (defkernel known ((a number)) number (cond (nil t) (1 (or a 5)) (t nil)))
      (defkernel turns ((n number)) number
        (let ((s 0)) (dotimes (i n s) (setq s (+ s i 1) i 100))))
      (defkernel last-index ((n number)) number (dotimes (i n i)))
      (defkernel index-after ((n number)) number (let ((s 0)) (dotimes (i n i) (setq i -1))))
      (defkernel halvings ((x number)) number
        (let ((count 0)) (while (> x 1) (setq x (/ x 2) count (1+ count))) count))
      (defkernel scopes ((x number)) number
        (let ((x 1) (y x) (z (let ((y 5)) (setq x (+ x y)) y)))
          (let* ((x (+ x y)) (x (* x 2)) (y 1)) (setq z (+ z x y)))
          (+ x y z)))
      (defkernel last-of-the-same ((x number)) number (let ((y 1) (y x)) y))
      (defkernel value-of-setq ((x number)) number (+ (setq x 2 x (+ x 1)) x))
      (defkernel swapped ((n number) (a number) (b number)) number
        (if (<= n 0) (- a b) (swapped (- (min n 9) 1) b a)))
      (defkernel strings-swapped ((n number) (a string) (b string)) number
        (if (<= n 0) (length a) (strings-swapped (- (min n 9) 1) b a)))
      (defkernel string-chosen ((p boolean) (a string) (b string)) number
        (let ((s (if p a b))) (setq a s) (+ (length a) (* 100 (length s)))))
      (defkernel even ((n number)) boolean (if (< n 1) t (odd (- (min n 50) 1))))
      (defkernel odd ((n number)) boolean (if (< n 1) nil (even (- (min n 50) 1))))
      (defkernel fibonacci ((n number)) number
        (let ((n (min n 9)))
          (if (< n 2) n (+ (fibonacci (- n 1)) (fibonacci (- n 2))))))
      (defkernel itself ((v vector)) vector v)
      (defkernel size ((v vector)) number (length v))
      (defkernel characters ((s string)) number (length s))
      (defkernel codes ((s string)) vector (string-to-vector s))
      (defkernel at ((v vector) (i number)) number (aref v i))
      (defkernel put ((v vector) (i number) (x number)) vector (vector-set v i x))
      (defkernel put-twice ((v vector) (x number)) vector
        (vector-set (vector-set v 0 x) 1 (aref v 0)))
      (defkernel put-in-place ((v vector) (i number) (x number)) vector
        (setq v (vector-set v i x)) (setq v (vector-set v 0 (aref v i))) v)
      (defkernel put-what-was ((v vector)) vector
        (setq v (vector-set v (progn (setq v (make-vector 3 8)) 0) (aref v 1))) v)
      (defkernel filled ((n number) (x number)) vector (make-vector (min n 9) x))
      (defkernel grown ((v vector) (x number)) vector
        (let* ((n (length v)) (w (make-vector (+ n 1) x)))
          (dotimes (i n) (setq w (vector-set w i (aref v i))))
          w))
      (defkernel exchanged ((v vector) (x number)) vector
        (let ((a (grown v x)))
          (setq v (grown a (+ x 1)))
          (setq a (vector-set v 0 99))
          (grown v (aref a 0))))
      (defkernel over-itself ((v vector) (x number)) vector
        (setq v (grown v x)) (setq v (itself v)) (setq v (grown v x)) v)
      (defkernel weighed ((v vector) (k number) (w vector)) number
        (let ((s (length w))) (dotimes (i (length v) s) (setq s (+ s (* k (aref v i)))))))
      (defkernel as-it-was ((v vector) (x number)) number
        (let ((w v))
          (+ (aref (vector-set w 0 x) 0)
             (* 10 (aref w 0))
             (weighed w (progn (setq w (vector-set w 0 -5)) 2) w)
             (aref w 0)
             (aref v 0))))
      (defkernel copies ((v vector)) number
        (let* ((a v) (b a) (c (progn (setq a (vector-set a 0 1)) a)))
          (setq c (vector-set c 0 2) b (vector-set b 0 4))
          (+ (aref v 0) (* 10 (aref a 0)) (* 100 (aref b 0)) (* 1000 (aref c 0)))))
      (defkernel chosen ((p boolean) (v vector) (w vector)) vector
        (cond (p v) ((= (length w) 2) (make-vector 1 1)) (t (let ((u w)) (vector-set u 0 7)))))
      (defkernel chosen-value ((p boolean) (v vector) (w vector)) number
        (let ((u (if p v w)))
          (setq u (vector-set u 0 9))
          (setq v (if p u v))
          (setq v (vector-set v 0 3))
          (+ (aref u 0) (* 10 (aref v 0)) (* 100 (length (or nil w))))))
      (defkernel made-in-a-loop ((n number)) number
        (let ((s 0))
          (dotimes (i (min n 9) s)
            (let ((v (make-vector (+ i 2) i)))
              (setq v (vector-set v 1 5) s (+ s (aref v 0) (aref v 1) (length v)))))))
      (defkernel exchanged-in-a-loop ((n number)) vector
        (let ((a (make-vector 2 1)) (b (make-vector 3 2)))
          (dotimes (i (min n 9) a) (let ((c a)) (setq a b b c a (vector-set a 0 i))))))
      (defkernel summed-while-it-changes ((v vector) (i number) (s number)) number
        (setq v (vector-set v 0 (+ s 1)))
        (if (>= i (length v))
            (+ s (aref v 0))
          (summed-while-it-changes v (+ (max i 0) 1) (+ s (aref v 0)))))
      (defkernel shrinking ((v vector) (n number)) vector
        (if (or (< (length v) 2) (not (> n 0)))
            v
          (shrinking (make-vector (- (length v) 1) (aref v 1)) (- (min n 9) 1))))
      (defkernel changed-by-an-argument ((v vector) (n number)) number
        (if (<= n 0)
            (aref v 0)
          (changed-by-an-argument v (progn (setq v (vector-set v 0 n)) (- (min n 9) 1)))))
      (defkernel edit-distance ((a string) (b string)) number
        (let* ((x (string-to-vector a)) (y (string-to-vector b)) (n (length y))
               (old (make-vector (+ n 1) 0)) (new (make-vector (+ n 1) 0)))
          (dotimes (j (+ n 1)) (setq old (vector-set old j j)))
          (dotimes (i (length x))
            (setq new (vector-set new 0 (+ i 1)))
            (dotimes (j n)
              (let ((cost (if (= (aref x i) (aref y j)) 0 1)))
                (setq new (vector-set new (+ j 1)
                                      (min (+ (aref new j) 1)
                                           (+ (aref old (+ j 1)) 1)
                                           (+ (aref old j) cost))))))
            (setq old new))
          (aref old n)))
      (defkernel smoothed ((v vector) (w number)) vector
        (let* ((n (length v)) (out (make-vector n 0)))
          (dotimes (i n)
            (let ((sum 0) (count 0) (j (max 0 (- i w))))
              (while (and (< j n) (<= j (+ i w)))
                (setq sum (+ sum (aref v j)) count (+ count 1) j (+ j 1)))
              (setq out (vector-set out i (/ sum count)))))
          out))";

    #[test]
    fn a_kernel_comes_to_the_same_in_both_ways() {
        compare(KERNELS, 60, &mut Dice(88_172_645_463_325_252), false);
    }

    const TYPES: [&str; 4] = ["number", "vector", "boolean", "string"];

    /// Writes by chance kernels that the compiler has to accept.
    struct Writer {
        dice: Dice,
        /// The variables where it is writing and their types, the innermost
        /// last.
        scope: Vec<(&'static str, &'static str)>,
        /// The types of the parameters of each kernel, and that of its result.
        written: Vec<(Vec<&'static str>, &'static str)>,
        loops: usize,
        /// Whether to get a type wrong now and then.
        mistakes: bool,
    }

    impl Writer {
        fn new(seed: u64, mistakes: bool) -> Self {
            Self {
                mistakes,
                dice: Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
                scope: Vec::new(),
                written: Vec::new(),
                loops: 0,
            }
        }

        /// So few that one often hides another, which can be of another type.
        fn name(&mut self) -> &'static str {
            self.dice.one_of(&["a", "b", "c", "d"])
        }

        /// A kernel, which can call those before it. It begins by calling
        /// itself last, as many times as its first argument says.
        fn kernel(&mut self) -> String {
            let me = format!("k{}", self.written.len());
            let mut params = vec![("n", "number"), ("s", "string")];
            for name in ["a", "b", "c"] {
                params.push((name, self.dice.one_of(&TYPES)));
            }
            let result = self.dice.one_of(&TYPES[..3]);
            self.scope.clone_from(&params);
            let body = self.body(result, 4);
            let mut again = String::new();
            for (name, kind) in &params[1..] {
                again += " ";
                again += &match self.dice.below(3) {
                    0 => self.expression(kind, 2),
                    _ => name.to_string(),
                };
            }
            let kinds = params.iter().map(|(_, kind)| *kind).collect();
            self.written.push((kinds, result));
            let params: Vec<_> = params
                .iter()
                .map(|(n, kind)| format!("({n} {kind})"))
                .collect();
            let params = params.join(" ");
            format!(
                "(defkernel {me} ({params}) {result}
                   (if (> n 0) ({me} (- (min n 4) 1){again}) {body}))\n"
            )
        }

        fn body(&mut self, kind: &str, depth: usize) -> String {
            let statements = self.statements(depth);
            let value = self.expression(kind, depth);
            format!("(progn {statements} {value})")
        }

        fn statements(&mut self, depth: usize) -> String {
            let count = 1 + self.dice.below(3);
            let statements: Vec<_> = (0..count).map(|_| self.statement(depth)).collect();
            statements.join(" ")
        }

        fn statement(&mut self, depth: usize) -> String {
            let choice = if depth == 0 { 0 } else { self.dice.below(8) };
            match choice {
                4 => {
                    let how = self.dice.one_of(&["when", "unless"]);
                    let test = self.test(depth - 1);
                    format!("({how} {test} {})", self.statements(depth - 1))
                }
                5 if self.loops < 2 => self.repeated("nil", depth - 1),
                6 if self.loops < 2 => {
                    // No statement can see the counter, or it may never end.
                    let counter = format!("round{}", self.loops);
                    self.loops += 1;
                    let test = self.test(depth - 1);
                    let body = self.statements(depth - 1);
                    self.loops -= 1;
                    format!(
                        "(let (({counter} 0))
                           (while (and (< {counter} 3) {test}) {body} (setq {counter} (1+ {counter}))))"
                    )
                }
                7 => {
                    let kind = self.dice.one_of(&TYPES);
                    self.expression(kind, depth - 1)
                }
                _ => {
                    let kind = self.dice.one_of(&TYPES);
                    self.assignment(kind, depth)
                }
            }
        }

        /// A `setq` of a variable of type KIND, or a value if there is none.
        fn assignment(&mut self, kind: &str, depth: usize) -> String {
            let value = self.expression(kind, depth.saturating_sub(1));
            match self.variable(kind) {
                Some(name) => format!("(setq {name} {value})"),
                None => value,
            }
        }

        /// A `dotimes` with a value of type KIND, or nil.
        fn repeated(&mut self, kind: &str, depth: usize) -> String {
            let count = self.expression("number", depth);
            let name = self.name();
            self.scope.push((name, "number"));
            self.loops += 1;
            let body = self.statements(depth);
            self.loops -= 1;
            let value = match kind {
                "nil" => String::new(),
                _ => self.expression(kind, depth),
            };
            self.scope.pop();
            format!("(dotimes ({name} (min 3 {count}) {value}) {body})")
        }

        /// A variable of type KIND that no other hides.
        fn variable(&mut self, kind: &str) -> Option<&'static str> {
            let hidden = |i: usize| self.scope[i + 1..].iter().any(|v| v.0 == self.scope[i].0);
            let seen: Vec<_> = (0..self.scope.len())
                .filter(|&i| self.scope[i].1 == kind && !hidden(i))
                .map(|i| self.scope[i].0)
                .collect();
            (!seen.is_empty()).then(|| self.dice.one_of(&seen))
        }

        fn test(&mut self, depth: usize) -> String {
            let kind = match self.dice.below(8) {
                0 => self.dice.one_of(&TYPES),
                _ => "boolean",
            };
            self.expression(kind, depth)
        }

        fn expression(&mut self, kind: &str, depth: usize) -> String {
            let kind = match self.mistakes && self.dice.below(150) == 0 {
                true => self.dice.one_of(&TYPES),
                false => kind,
            };
            if depth == 0 || self.dice.below(5) == 0 {
                return match (self.dice.below(4), self.variable(kind)) {
                    (1.., Some(name)) => name.into(),
                    (_, name) => match kind {
                        "number" => self
                            .dice
                            .one_of(&["0", "1", "-1", "2.5", "-0.0", "3"])
                            .into(),
                        "boolean" => self.dice.one_of(&["t", "nil"]).into(),
                        "vector" => "(make-vector 2 1)".into(),
                        _ => name.expect("there is always a string").into(),
                    },
                };
            }
            match self.dice.below(3) {
                0 => self.control(kind, depth - 1),
                _ => self.operation(kind, depth - 1),
            }
        }

        fn control(&mut self, kind: &str, depth: usize) -> String {
            match self.dice.below(9) {
                0 => {
                    let test = self.test(depth);
                    let yes = self.expression(kind, depth);
                    format!("(if {test} {yes} {})", self.body(kind, depth))
                }
                1 => {
                    let (first, second) = (self.test(depth), self.test(depth));
                    let (a, b) = (self.body(kind, depth), self.expression(kind, depth));
                    let last = self.expression(kind, depth);
                    format!("(cond ({first} {a}) ({second} {b}) (t {last}))")
                }
                2 => {
                    let (a, b) = (self.dice.one_of(&TYPES), self.dice.one_of(&TYPES));
                    let (first, second) = (self.expression(a, depth), self.expression(b, depth));
                    let names = [self.name(), self.name()];
                    self.scope.extend([(names[0], a), (names[1], b)]);
                    let body = self.body(kind, depth);
                    self.scope.truncate(self.scope.len() - 2);
                    format!(
                        "(let (({} {first}) ({} {second})) {body})",
                        names[0], names[1]
                    )
                }
                3 => {
                    let mut bindings = String::new();
                    let outside = self.scope.len();
                    for _ in 0..2 {
                        let kind = self.dice.one_of(&TYPES);
                        let value = self.expression(kind, depth);
                        let name = self.name();
                        bindings += &format!("({name} {value})");
                        self.scope.push((name, kind));
                    }
                    let body = self.body(kind, depth);
                    self.scope.truncate(outside);
                    format!("(let* ({bindings}) {body})")
                }
                4 => self.body(kind, depth),
                5 if self.loops < 2 => self.repeated(kind, depth),
                6 => {
                    let (a, b) = (self.expression(kind, depth), self.expression(kind, depth));
                    format!("(or {a} {b})")
                }
                7 => {
                    let fit = |i: &usize| self.written[*i].1 == kind;
                    let fit: Vec<_> = (0..self.written.len()).filter(fit).collect();
                    if fit.is_empty() {
                        return self.operation(kind, depth);
                    }
                    let callee = fit[self.dice.below(fit.len())];
                    let kinds = self.written[callee].0.clone();
                    let args: Vec<_> = kinds.iter().map(|k| self.expression(k, depth)).collect();
                    format!("(k{callee} {})", args.join(" "))
                }
                _ => self.assignment(kind, depth),
            }
        }

        /// Up to three expressions of type KIND.
        fn some(&mut self, kind: &str, depth: usize) -> String {
            let count = 1 + self.dice.below(3);
            let some: Vec<_> = (0..count).map(|_| self.expression(kind, depth)).collect();
            some.join(" ")
        }

        /// One that is in most vectors, or the program would soon end.
        fn index(&mut self, depth: usize) -> String {
            match self.dice.below(12) {
                0 => self.expression("number", depth),
                1 | 2 => "1".into(),
                3 => format!("(progn {} 0)", self.statement(depth)),
                _ => "0".into(),
            }
        }

        fn operation(&mut self, kind: &str, depth: usize) -> String {
            match (kind, self.dice.below(10)) {
                ("number", 0..=2) => {
                    let name = self.dice.one_of(&["+", "-", "*", "min", "max"]);
                    format!("({name} {})", self.some(kind, depth))
                }
                ("number", 3) => {
                    let name = self
                        .dice
                        .one_of(&["/", "mod", "%", "expt", "floor", "round"]);
                    let by = self.dice.one_of(&["2", "-3", "0.1", "1", "0"]);
                    format!("({name} {} {by})", self.expression(kind, depth))
                }
                ("number", 4) => {
                    let name = self.dice.one_of(&[
                        "1+", "1-", "abs", "floor", "ceiling", "truncate", "round", "-", "sqrt",
                    ]);
                    format!("({name} {})", self.expression(kind, depth))
                }
                ("number", 5) => {
                    let kind = self.dice.one_of(&["vector", "string"]);
                    format!("(length {})", self.expression(kind, depth))
                }
                ("number", _) => {
                    let vector = self.expression("vector", depth);
                    format!("(aref {vector} {})", self.index(depth))
                }
                ("vector", 0) => {
                    let count = self.dice.one_of(&["1", "2", "3", "2.9"]);
                    format!("(make-vector {count} {})", self.expression("number", depth))
                }
                ("vector", 1) => format!("(string-to-vector {})", self.expression("string", depth)),
                ("vector", _) => {
                    let vector = self.expression(kind, depth);
                    let index = self.index(depth);
                    format!(
                        "(vector-set {vector} {index} {})",
                        self.expression("number", depth)
                    )
                }
                ("boolean", 0..=4) => {
                    let name = self.dice.one_of(&["=", "<", ">", "<=", ">="]);
                    format!("({name} {})", self.some("number", depth))
                }
                ("boolean", 5 | 6) => {
                    let name = self.dice.one_of(&["not", "null"]);
                    format!("({name} {})", self.test(depth))
                }
                ("boolean", 7 | 8) => {
                    let name = self.dice.one_of(&["and", "or"]);
                    format!("({name} {})", self.some(kind, depth))
                }
                ("boolean", _) => {
                    let test = self.test(depth);
                    format!("(when {test} {})", self.expression(kind, depth))
                }
                // There are few things to do with strings.
                _ => self.expression(kind, 0),
            }
        }
    }

    fn compare_written_by_chance(seeds: std::ops::Range<u64>) {
        for seed in seeds {
            let mistakes = seed % 4 == 0;
            let mut writer = Writer::new(seed, mistakes);
            let source: String = (0..3).map(|_| writer.kernel()).collect();
            compare(&source, 6, &mut writer.dice, mistakes);
        }
    }

    #[test]
    fn kernels_written_by_chance_come_to_the_same_in_both_ways() {
        compare_written_by_chance(0..80);
    }

    /// After a change to the translation:
    /// `cargo test --release --features native-kernels -- --ignored written_by_chance`
    #[test]
    #[ignore = "takes minutes"]
    fn many_kernels_written_by_chance_come_to_the_same_in_both_ways() {
        std::thread::scope(|scope| {
            for part in 0..4 {
                scope.spawn(move || compare_written_by_chance(part * 5000..(part + 1) * 5000));
            }
        });
    }

    /// The closure of the kernel NAME.
    fn closure(lisp: &Lisp, name: &str) -> Arc<Lambda<Host>> {
        match lisp.env.get_function(name) {
            Some(LispExp::Lambda(lambda)) => lambda,
            other => panic!("{name} is {other:?}"),
        }
    }

    /// Definitions of `f`, and why it is not compiled.
    const REFUSED: &str = r#"
        (setq y 3) (defkernel f () number (+ 1 y)) => `y' is not a local variable
        (setq y 3) (defkernel f () number (setq y 4) 4) => `y' is not a local variable
        (defkernel f () number (setq 3 4)) => 3 is not a variable
        (defun g () 1) (defkernel f () number (g)) => `g' is not a kernel
        (defkernel f () number (nowhere)) => `nowhere' is not a kernel
        (defalias 'add '+) (defkernel f () number (add 1 2)) => `add' is not a kernel
        (defkernel f () number (car '(1))) => `quote' is not compiled
        (defkernel f ((s string)) number (length (concat s))) => `concat' is not compiled
        (defkernel f () number (dolist (x nil 1))) => `dolist' is not compiled
        (defkernel f () number (prog1 1 2)) => `prog1' is not compiled
        (defkernel f () number ((lambda () 1))) => ((lambda () 1)) is not compiled
        (defkernel f () number (length "four")) => "four" is not compiled
        (defkernel f () number (aref [1 2] 0)) => [1 2] is not compiled
        (defkernel f () boolean (while nil)) => the value of `while' is not compiled
        (defkernel f ((s string)) string s) => a kernel that returns a string is not compiled
        (defkernel f () number t) => t is a boolean, not a number
        (defkernel f () vector 1) => 1 is a number, not a vector
        (defkernel f ((x number)) number (when (> x 5) x)) => nil is a boolean, not a number
        (defkernel f ((x number)) number (setq x nil) 1) => nil is a boolean, not a number
        (defkernel f () number (let (x) (setq x 1) x)) => 1 is a number, not a boolean
        (defkernel f ((x number)) number (length (if t x))) => (if t x) is a number, not a vector
        (defkernel f ((x number)) number (aref x 0)) => x is a number, not a vector
        (defkernel f ((v vector)) number (+ 1 v)) => v is a vector, not a number
        (defkernel f ((v vector)) number (length (string-to-vector v))) => v is a vector, not a string
        (defkernel f () number (sqrt 1 2)) => malformed: (sqrt 1 2)
        (defkernel f () number (max)) => malformed: (max)
        (defkernel f () number (if)) => malformed: (if)
        (defkernel f () number (let ((x 1 2)) x)) => malformed: (let ((x 1 2)) x)
        (defkernel f () number (let ((t 1)) 2)) => malformed: (let ((t 1)) 2)
        (defkernel f () number (dotimes (i) 2)) => malformed: (dotimes (i) 2)
        (defkernel f () number (setq x)) => malformed: (setq x)
        (defkernel f () number (cond 1)) => malformed: (cond 1)
        (defkernel g ((x number)) number x) (defkernel f () number (g)) => malformed: (g)
        (defkernel g ((x number)) number (car x)) (defkernel f () number (g 1)) => in the kernel `g': `car' is not compiled
        (defmacro f-of (x) '(1 . 2)) (defkernel f () number (f-of 1)) => a macro made no form
        (defmacro deep (n) (if (> n 0) (list '1+ (list 'deep (- n 1))) 0)) (defkernel f () number (deep 300)) => it is too large, or too deep
    "#;

    #[test]
    fn what_cannot_be_compiled_says_why_and_is_interpreted() {
        for line in REFUSED
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
        {
            let (source, why) = line.split_once(" => ").unwrap();
            let compiled = Lisp::new("jit", source);
            let interpreted = Lisp::new("nil", source);
            let call = match closure(&compiled, "f")
                .params
                .first()
                .map(|name| name.as_str())
            {
                None => "(f)",
                Some("x") => "(f 1)",
                Some("v") => "(f [1 2])",
                Some(_) => "(f \"text\")",
            };
            assert_eq!(compiled.status("f"), "(pending)");
            for _ in 0..2 {
                let (result, expected) = (compiled.eval(call), interpreted.eval(call));
                assert_eq!(exactly(&result), exactly(&expected), "{source}");
            }
            assert_eq!(compiled.run("(car (kernel-status 'f))"), "refused");
            assert_eq!(compiled.run("(cadr (kernel-status 'f))"), why);
            // It is said once, not at each call.
            let log = compiled.log();
            let of_f: Vec<_> = log.iter().filter(|line| line.contains(" `f' ")).collect();
            assert_eq!(
                of_f,
                [&format!("[WARNING] The kernel `f' is interpreted: {why}")]
            );
        }
    }

    #[test]
    fn a_kernel_with_too_much_in_it_is_interpreted() {
        // It would take long to compile.
        let many = "(setq n (+ n 1))".repeat(1100);
        let lisp = Lisp::new(
            "jit",
            &format!("(defkernel f ((n number)) number {many} n)"),
        );
        assert_eq!(lisp.run("(f 1)"), "1101");
        let status = "(refused \"it is too large, or too deep\")";
        assert_eq!(lisp.status("f"), status);

        // The arguments go on the stack.
        let params: String = (0..9000).map(|i| format!("(p{i} number)")).collect();
        let args = "n ".repeat(9000);
        let lisp = Lisp::new(
            "jit",
            &format!(
                "(defkernel g ({params}) number p8999)
                 (defkernel f ((n number)) number (g {args}))"
            ),
        );
        assert_eq!(lisp.run("(f 7)"), "7");
        assert_eq!(lisp.status("f"), "(refused \"it needs too much stack\")");
    }

    /// Kernels whose cost says how they run.
    const LOOP: &str = "
        (defkernel turns ((n number)) number (let ((s 0)) (dotimes (i n s) (setq s (+ s 1)))))
        (defkernel make ((n number)) vector (make-vector n 1))
        (defkernel size ((v vector)) number (length v))
        (defkernel text-size ((s string)) number (length s))
        (defkernel endless () number (while t) 1)
        (defkernel further ((n number)) number (further (+ n 1)))
        (defkernel copies ((v vector) (n number)) number
          (let ((w (make-vector 1 0))) (dotimes (i n) (setq w v)) (length w)))";

    #[test]
    fn machine_code_is_paid_for_what_it_does() {
        let lisp = Lisp::new("jit", LOOP);
        lisp.run("(turns 1) (make 1) (size [1]) (text-size \"\") (copies [1] 1)");
        let about = |units: u64, source: &str| {
            let cost = lisp.cost(source);
            assert!((units..units + 20).contains(&cost), "{source} costs {cost}");
        };
        // A unit for sixteen rounds, whether they are many or few.
        about(0, "(turns 10)");
        about(10, "(turns 160)");
        about(10_000, "(turns 160000)");
        // One for each element that is made, and that goes to Lisp.
        about(2 * 5000, "(make 5000)");
        lisp.run(&format!(
            "(setq v (make-vector 6400 0) s \"{}\")",
            "x".repeat(1600)
        ));
        // And less for those that are only copied, or counted.
        about(100, "(size v)");
        about(100, "(text-size s)");
        // The first of these copies makes the elements, and the others do not.
        about(100 + 6400 + 10 * 100, "(copies v 10)");
    }

    #[test]
    fn a_kernel_without_end_runs_out_of_fuel_or_is_interrupted() {
        let lisp = Lisp::new("jit", LOOP);
        for call in ["(endless)", "(further 0)", "(turns 1e300)", "(make 1e12)"] {
            assert_eq!(
                lisp.eval_within(100_000, call),
                Err(EvalError::OutOfFuel),
                "{call}"
            );
        }
        for call in ["(endless)", "(further 0)", "(turns 1e300)"] {
            let kept = &lisp.host.0;
            kept.spent.store(0, Ordering::Relaxed);
            kept.interrupt_after.store(100_000, Ordering::Relaxed);
            assert_eq!(lisp.eval(call), Err(quit()), "{call}");
            // 1024 rounds cost 64: it is found out at the next ones.
            let spent = kept.spent.load(Ordering::Relaxed);
            assert!(spent <= 100_000 + 64, "{call} spent {spent}");
            kept.interrupt_after.store(u64::MAX, Ordering::Relaxed);
        }
        assert_eq!(lisp.status("endless"), "(compiled)");
    }

    #[test]
    fn the_example_of_the_readme_is_compiled() {
        let readme = include_str!("../../README.md");
        let example = &readme[readme.find("(defkernel").unwrap()..];
        let lisp = Lisp::new("jit", example.split("```").next().unwrap());
        assert_eq!(lisp.run("(norm [3 4])"), "5");
        assert_eq!(lisp.status("norm"), "(compiled)");
    }

    #[test]
    fn the_mode_is_read_at_each_call() {
        let lisp = Lisp::new("nil", LOOP);
        let as_machine_code = || lisp.cost("(turns 1000)") < 1000;
        assert!(!as_machine_code());
        assert_eq!(lisp.status("turns"), "(interpreted)");
        lisp.run("(setq kernel-compilation 'jit)");
        assert_eq!(lisp.status("turns"), "(pending)");
        assert!(as_machine_code());
        assert_eq!(lisp.status("turns"), "(compiled)");
        lisp.run("(setq kernel-compilation nil)");
        assert!(!as_machine_code());
        assert_eq!(lisp.status("turns"), "(interpreted)");
        // Any other value is that of a program that does not set it.
        for mode in ["aot", "whatever", "t", "0"] {
            lisp.run(&format!("(setq kernel-compilation '{mode})"));
            assert!(as_machine_code(), "{mode}");
        }
        // It is the global value that counts.
        assert_eq!(
            lisp.run("(let ((kernel-compilation nil)) (kernel-status 'turns))"),
            "(compiled)"
        );

        let env = Env::<()>::new_root();
        setup_base_env(env.clone());
        let source = "(progn (defkernel one () number 1) (one) (kernel-status 'one))";
        let status = eval(&Parser::new(source).next().unwrap(), env, &());
        assert_eq!(lisp_display(&status.unwrap()), "(compiled)");
    }

    #[test]
    fn machine_code_is_kept_for_the_next_run() {
        let files = Files::default();
        let first = Lisp::with(&files, "aot", LOOP);
        assert_eq!(first.run("(turns 1000)"), "1000");
        assert_eq!(first.status("turns"), "(compiled)");
        let keys: Vec<_> = files.lock().unwrap().keys().cloned().collect();
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].len(), 16);
        assert!(keys[0].bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(*first.host.0.asked.lock().unwrap(), keys);
        assert_eq!(*first.host.0.given.lock().unwrap(), keys);

        let second = Lisp::with(&files, "aot", LOOP);
        assert_eq!(second.status("turns"), "(pending)");
        assert_eq!(second.run("(turns 1000)"), "1000");
        assert_eq!(second.status("turns"), "(loaded)");
        assert!(second.cost("(turns 1000)") < 1000);
        assert_eq!(*second.host.0.asked.lock().unwrap(), keys);
        assert!(second.host.0.given.lock().unwrap().is_empty());
        // What it is made of can still change.
        second.run("(defkernel turns ((n number)) number (- n))");
        assert_eq!(second.run("(turns 1000)"), "-1000");
        assert_eq!(second.status("turns"), "(compiled)");
        assert_eq!(files.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_host_has_only_the_machine_code_to_be_saved() {
        let files = Files::default();
        for mode in ["jit", "nil"] {
            let lisp = Lisp::with(&files, mode, LOOP);
            lisp.run("(turns 1)");
            assert!(lisp.host.0.asked.lock().unwrap().is_empty());
            assert!(files.lock().unwrap().is_empty());
            // What is compiled by now is not compiled again to be saved.
            lisp.run("(setq kernel-compilation 'aot) (turns 1) (size [1])");
            let saved = files.lock().unwrap().split_off("").len();
            assert_eq!(saved, if mode == "jit" { 1 } else { 2 });
        }

        for source in [
            // Not compiled.
            "(defkernel f () number (car nil))",
            // With something that cannot be written.
            "(defmacro infinite () (* 1e300 1e300)) (defkernel f () number (- (infinite)))",
        ] {
            let lisp = Lisp::with(&files, "aot", source);
            let interpreted = Lisp::new("nil", source);
            assert_eq!(
                exactly(&lisp.eval("(f)")),
                exactly(&interpreted.eval("(f)"))
            );
            assert!(files.lock().unwrap().is_empty(), "{source}");
        }
    }

    #[test]
    fn a_kernel_has_always_the_same_file() {
        let kernels: String = (0..20)
            .map(|n| format!("(defkernel k{n} ((x number)) number (+ x {n})) "))
            .collect();
        let calls: String = (0..20).map(|n| format!("(k{n} x) ")).collect();
        let source = format!("{kernels} (defkernel f ((x number)) number (+ {calls}))");
        let [one, other] = [(); 2].map(|()| {
            let files = Files::default();
            Lisp::with(&files, "aot", &source).run("(f 1)");
            let files = files.lock().unwrap().clone();
            assert_eq!(files.len(), 1);
            files
        });
        assert_eq!(one, other);

        // The names that a macro makes up are different in each run.
        let source = "(defmacro twice (e) (let ((v (gensym))) `(let ((,v ,e)) (+ ,v ,v))))
                      (defkernel f ((x number)) number (twice (twice x)))";
        let files = Files::default();
        for status in ["(compiled)", "(loaded)"] {
            let lisp = Lisp::with(&files, "aot", source);
            assert_eq!(lisp.run("(f 1)"), "4");
            assert_eq!(lisp.status("f"), status);
        }
    }

    /// Definitions of `f` that are easily taken for each other.
    const ALIKE: [&str; 14] = [
        "(defkernel f ((a number) (b number)) number (- a b))",
        "(defkernel f ((b number) (a number)) number (- a b))",
        "(defkernel f ((a number) (a number)) number (- a a))",
        "(defkernel f ((a number) (b number)) number (- b))",
        "(defkernel f ((a number) (b number)) number (let ((abs -1.5)) (abs abs)))",
        "(defkernel f ((a number) (b number)) number (let ((floor -1.5)) (floor floor)))",
        "(defkernel f ((a number) (b number)) number (let ((x 1)) x))",
        "(defkernel f ((a number) (b number)) number (let ((x -0.0)) x))",
        "(defkernel f ((a number) (b number)) number (let ((x 0)) x))",
        "(defkernel f ((a number) (b number)) number (let ((:x 1)) :x))",
        "(defkernel f ((a number) (b number)) boolean (let ((x 1)) x))",
        // Two names of one kernel, and then of two.
        "(defkernel g ((a number) (b number)) number a) (defalias 'h 'g)
         (defkernel f ((a number) (b number)) number (if (< a 1) 0 (+ (g a b) (h (- a 1) b))))",
        "(defkernel g ((a number) (b number)) number a) (defalias 'h 'f)
         (defkernel f ((a number) (b number)) number (if (< a 1) 0 (+ (g a b) (h (- a 1) b))))",
        "(defkernel g ((a number) (b number)) number b) (defalias 'h 'f)
         (defkernel f ((a number) (b number)) number (if (< a 1) 0 (+ (g a b) (h (- a 1) b))))",
    ];

    #[test]
    fn a_kernel_does_not_take_the_machine_code_of_another() {
        let files = Files::default();
        for run in ["first", "second"] {
            for source in ALIKE {
                let lisp = Lisp::with(&files, "aot", source);
                let expected = exactly(&Lisp::new("nil", source).eval("(f 5 3)"));
                assert_eq!(exactly(&lisp.eval("(f 5 3)")), expected, "{run}: {source}");
            }
        }
    }

    /// CONTENT and its hash, FNV-1a, as a file has it at the end.
    fn with_hash(content: &[u8]) -> Vec<u8> {
        let hash = content.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3)
        });
        [content, &hash.to_le_bytes()].concat()
    }

    #[test]
    fn a_file_that_is_not_the_right_one_is_made_again() {
        let source = "(defkernel f ((x number)) number (+ x 1))
                      (defkernel g ((x number)) number (+ x 2))";
        let files = Files::default();
        let lisp = Lisp::with(&files, "aot", source);
        assert_eq!(lisp.run("(list (f 1) (g 1))"), "(2 3)");
        let keys = lisp.host.0.given.lock().unwrap().clone();
        let [good, of_another] = [0, 1].map(|n| files.lock().unwrap()[&keys[n]].clone());
        let check = |bytes: Vec<u8>, expected: &str, what: &str| {
            files.lock().unwrap().insert(keys[0].clone(), bytes);
            let lisp = Lisp::with(&files, "aot", source);
            assert_eq!(lisp.run("(f 1)"), "2", "{what}");
            assert_eq!(lisp.status("f"), expected, "{what}");
            assert!(files.lock().unwrap()[&keys[0]] == good, "{what}");
        };
        check(good.clone(), "(loaded)", "as it was");
        check(of_another, "(compiled)", "another kernel");

        let content = &good[..good.len() - 8];
        assert_eq!(with_hash(content), good);
        // "RISPKERN", the version, and the identity after its length.
        assert_eq!(content[..12], *b"RISPKERN\x01\0\0\0");
        let length = u64::from_le_bytes(content[12..20].try_into().unwrap());
        let parts = 20 + length as usize;
        let identity = str::from_utf8(&content[20..parts]).unwrap();
        assert!(identity.contains(std::env::consts::ARCH), "{identity}");
        // The kernel and the way in. Then the length of the first.
        assert_eq!(content[parts..parts + 4], 2_u32.to_le_bytes());

        // A debug build compiles slowly: it tries some of them.
        let step = if cfg!(debug_assertions) { 41 } else { 1 };
        for index in (0..good.len()).step_by(step) {
            check(
                good[..index].into(),
                "(compiled)",
                &format!("cut at {index}"),
            );
            let mut changed = good.clone();
            changed[index] ^= 1 << (index % 8);
            check(changed, "(compiled)", &format!("changed at {index}"));
        }
        // With the right hash too, up to the machine code, which nothing else
        // would tell from another.
        for index in (0..content.len()).step_by(step) {
            let cut = with_hash(&content[..index]);
            check(cut, "(compiled)", &format!("cut at {index} with its hash"));
        }
        for index in (0..parts).step_by(step).chain(parts..parts + 12) {
            let mut changed = content.to_vec();
            changed[index] ^= 0x80;
            let changed = with_hash(&changed);
            check(
                changed,
                "(compiled)",
                &format!("changed at {index} with its hash"),
            );
        }
        let longer = with_hash(&[content, &[0]].concat());
        check(longer, "(compiled)", "with something at the end");
    }

    #[test]
    fn a_kernel_is_machine_code_whoever_calls_it() {
        for call in [
            "(turns 1000)",
            "(funcall 'turns 1000)",
            "(funcall (symbol-function 'turns) 1000)",
            "(apply 'turns '(1000))",
            "(car (mapcar 'turns '(1000)))",
            "(let ((f (symbol-function 'turns))) (funcall f 1000))",
        ] {
            let lisp = Lisp::new("jit", LOOP);
            assert_eq!(lisp.run(call), "1000", "{call}");
            assert_eq!(lisp.status("turns"), "(compiled)", "{call}");
            assert!(lisp.cost(call) < 1000, "{call}");
        }
    }

    #[test]
    fn what_a_kernel_uses_can_be_defined_again() {
        let lisp = Lisp::new(
            "jit",
            "(defmacro plus-one (x) `(+ ,x 1))
             (defkernel inner ((x number)) number (* 2 x))
             (defkernel outer ((x number)) number (inner (plus-one x)))",
        );
        for (change, value, status) in [
            ("", "4", "(compiled)"),
            (
                "(defkernel inner ((x number)) number (* 10 x))",
                "20",
                "(compiled)",
            ),
            ("(defmacro plus-one (x) `(+ ,x 2))", "30", "(compiled)"),
            // Not a kernel, and then one again.
            (
                "(defun inner (x) (* 3 x))",
                "9",
                "(refused \"`inner' is not a kernel\")",
            ),
            (
                "(defkernel inner ((x number)) number (* 4 x))",
                "12",
                "(compiled)",
            ),
            // A macro comes before a function of the same name.
            ("(defmacro inner (x) 7)", "7", "(compiled)"),
        ] {
            lisp.run(&format!("(progn {change})"));
            if !change.is_empty() {
                assert_eq!(lisp.status("outer"), "(pending)", "after {change}");
            }
            assert_eq!(lisp.run("(outer 1)"), value, "after {change}");
            assert_eq!(lisp.status("outer"), status, "after {change}");
        }
    }

    #[test]
    fn a_kernel_is_compiled_when_the_one_it_wants_is_there() {
        let lisp = Lisp::new("jit", "(defkernel early ((x number)) number (late x))");
        assert_eq!(
            lisp.eval("(early 1)"),
            Err(EvalError::UndefinedFunction("late".into()))
        );
        assert_eq!(lisp.status("early"), "(refused \"`late' is not a kernel\")");
        lisp.run("(defkernel late ((x number)) number (+ x 1))");
        assert_eq!(lisp.run("(early 1)"), "2");
        assert_eq!(lisp.status("early"), "(compiled)");
    }

    #[test]
    fn a_kernel_can_be_called_by_another_name() {
        let lisp = Lisp::new(
            "jit",
            "(defkernel twice ((x number)) number (* 2 x))
             (defalias 'double 'twice)
             (defkernel four-times ((x number)) number (double (twice x)))",
        );
        assert_eq!(lisp.run("(list (double 2) (four-times 2))"), "(4 8)");
        for name in ["double", "twice", "four-times"] {
            assert_eq!(lisp.status(name), "(compiled)");
        }
        lisp.run("(defalias 'double '1+)");
        assert_eq!(lisp.run("(four-times 2)"), "5");
    }

    #[test]
    fn a_primitive_keeps_its_meaning_only_where_it_has_it() {
        let lisp = Lisp::new(
            "jit",
            "(defkernel mod ((a number) (b number)) number (+ a b))
             (defkernel not ((a boolean)) boolean a)
             (defkernel f ((a number)) number (if (not (> a 0)) (mod a 10) 0))",
        );
        assert_eq!(lisp.run("(list (f 1) (f -1))"), "(11 0)");
        assert_eq!(lisp.status("f"), "(compiled)");
    }

    #[test]
    fn many_threads_can_call_a_kernel_for_the_first_time() {
        let lisp = Lisp::new(
            "jit",
            "(defkernel fibonacci ((n number)) number
               (if (< n 2) n (+ (fibonacci (- n 1)) (fibonacci (- n 2)))))",
        );
        let all = Barrier::new(8);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    all.wait();
                    for _ in 0..20 {
                        assert_eq!(lisp.run("(fibonacci 10)"), "55");
                    }
                });
            }
        });
        assert_eq!(lisp.status("fibonacci"), "(compiled)");
    }

    #[test]
    fn a_macro_can_call_the_kernel_it_is_expanded_for() {
        let lisp = Lisp::new(
            "jit",
            "(defmacro ten-times (x) `(* ,x ,(same 10)))
             (defkernel same ((x number)) number (if (> x 0) x (ten-times x)))",
        );
        assert_eq!(lisp.run("(list (same 3) (same -3))"), "(3 -30)");
        assert_eq!(lisp.status("same"), "(compiled)");
    }

    #[test]
    fn a_macro_that_fails_leaves_the_kernel_as_it_was() {
        let lisp = Lisp::new(
            "jit",
            "(defun fail () (error \"no\"))
             (defmacro broken () (fail))
             (defkernel f ((x number)) number (if (> x 0) x (broken)))",
        );
        // The macro is not expanded by the interpreter, which goes elsewhere.
        assert_eq!(lisp.run("(f 1)"), "1");
        assert_eq!(lisp.status("f"), "(pending)");
        assert_eq!(*lisp.host.0.frames.lock().unwrap(), [""; 0]);
        assert_eq!(lisp.run("(condition-case e (f 0) (error (cadr e)))"), "no");
        assert_eq!(lisp.log(), [""; 0]);
        lisp.run("(defmacro broken () 5)");
        assert_eq!(lisp.run("(f 0)"), "5");
        assert_eq!(lisp.status("f"), "(compiled)");
    }

    #[test]
    fn a_compilation_without_fuel_is_for_another_time() {
        let lisp = Lisp::new("jit", LOOP);
        assert_eq!(
            lisp.eval_within(5, "(turns 100)"),
            Err(EvalError::OutOfFuel)
        );
        assert_eq!(lisp.status("turns"), "(pending)");
        assert_eq!(lisp.run("(turns 100)"), "100");
        assert_eq!(lisp.status("turns"), "(compiled)");
    }

    #[test]
    fn a_failure_has_the_backtrace_of_the_kernel_that_lisp_called() {
        let lisp = Lisp::new(
            "jit",
            "(defkernel inner ((v vector)) number (aref v 5))
             (defkernel outer ((v vector)) number (+ 1 (inner v)))",
        );
        let failed = lisp.eval("(car (list (outer [1 2])))");
        assert!(matches!(failed, Err(EvalError::Signal { .. })));
        assert_eq!(*lisp.host.0.frames.lock().unwrap(), ["outer"]);
    }

    #[test]
    fn a_recursion_is_as_deep_as_the_stack_allows() {
        const DEEP: &str = "
            (defkernel deep ((n number)) number (if (<= n 0) 0 (+ 1 (deep (- n 1)))))
            (defkernel with-vectors ((n number) (v vector)) number
              (let ((w (vector-set v 0 n)))
                (if (<= n 0) (aref v 0) (+ (aref w 0) (with-vectors (- n 1) w)))))";
        let lisp = Lisp::new("jit", DEEP);
        let interpreted = Lisp::new("nil", DEEP);
        for (shallow, value, endless) in [
            ("(deep 2000)", "2000", "(deep 1e7)"),
            (
                "(with-vectors 1000 [0])",
                "500501",
                "(with-vectors 1e7 [0])",
            ),
        ] {
            // Deeper than the interpreter goes; but there is an end, and there
            // the interpreter has the last word.
            for _ in 0..3 {
                assert_eq!(lisp.run(shallow), value);
                for call in [endless, &format!("(condition-case e {endless} (quit 0))")] {
                    assert_eq!(lisp.eval(call), Err(EvalError::EvalDepthExceeded));
                }
            }
            assert_eq!(interpreted.eval(shallow), Err(EvalError::EvalDepthExceeded));
        }
        assert_eq!(lisp.status("deep"), "(compiled)");
    }

    #[test]
    fn two_kernels_that_call_each_other_last_come_to_the_end_of_the_stack_once() {
        const TWO: &str = "
            (defkernel is-even ((n number)) boolean (if (= n 0) t (is-odd (- n 1))))
            (defkernel is-odd ((n number)) boolean (if (= n 0) nil (is-even (- n 1))))";
        let lisp = Lisp::new("jit", TWO);
        let interpreted = Lisp::new("nil", TWO);
        let call = "(is-even 100001)";
        assert_eq!(lisp.run(call), "nil");
        let (cost, expected) = (lisp.cost(call), interpreted.cost(call));
        assert!(cost < expected + expected / 10, "{cost} and not {expected}");
        // The calls that come after are again of machine code.
        assert!(lisp.cost(&format!("{call} (is-even 1000)")) < cost + 200);
    }

    #[test]
    fn a_kernel_can_have_more_arguments_than_there_are_registers() {
        let kinds = ["number", "vector", "boolean", "string", "number"];
        let params: Vec<_> = (0..40)
            .map(|i| format!("(p{i} {})", kinds[i % 5]))
            .collect();
        let names: Vec<_> = (0..40).map(|i| format!("p{i}")).collect();
        let digits: Vec<_> = (0..40)
            .map(|i| match i % 5 {
                1 => format!("(aref p{i} 0)"),
                2 => format!("(if p{i} 1 0)"),
                3 => format!("(length p{i})"),
                _ => format!("p{i}"),
            })
            .collect();
        let source = format!(
            "(defkernel all ({params}) vector
               (let ((v (make-vector 40 0)) (i 0)) {digits} v))
             (defkernel through ({params}) vector (all {names}))",
            params = params.join(" "),
            names = names.join(" "),
            digits = digits
                .iter()
                .map(|digit| format!("(setq v (vector-set v i {digit}) i (+ i 1))"))
                .collect::<String>(),
        );
        let args: Vec<_> = (0..40)
            .map(|i| match i % 5 {
                1 => format!("[{i}]"),
                2 => ["nil", "t"][i / 5 % 2].into(),
                3 => format!("\"{}\"", "x".repeat(i)),
                _ => format!("{i}.5"),
            })
            .collect();
        let compiled = Lisp::new("jit", &source);
        let interpreted = Lisp::new("nil", &source);
        for name in ["all", "through"] {
            let call = format!("({name} {})", args.join(" "));
            assert_eq!(compiled.eval(&call), interpreted.eval(&call));
            assert_eq!(compiled.status(name), "(compiled)");
        }
    }

    #[test]
    fn a_closure_that_a_host_changes_does_not_run_the_code_of_another() {
        let lisp = Lisp::new("jit", "(defkernel one () number 1)");
        assert_eq!(lisp.run("(one)"), "1");
        let mut two = Lambda::clone(&closure(&lisp, "one"));
        two.body = vec![LispExp::number(2.0)];
        lisp.env.set_function("two".into(), LispExp::lambda(two));
        for _ in 0..2 {
            assert_eq!(lisp.run("(list (one) (two))"), "(1 2)");
        }
    }

    #[test]
    fn a_kernel_that_calls_itself_does_not_live_for_ever() {
        const SOURCE: &str = "(defkernel f ((n number)) number (if (< n 1) 0 (+ 1 (f (- n 1)))))";
        let lisp = Lisp::new("jit", SOURCE);
        assert_eq!(lisp.run("(f 3)"), "3");
        assert_eq!(lisp.status("f"), "(compiled)");
        let old: Weak<_> = Arc::downgrade(&closure(&lisp, "f"));
        lisp.run(SOURCE);
        assert!(old.upgrade().is_none());
    }

    /// A panic cannot go through machine code: the process would end.
    #[test]
    fn a_host_that_panics_is_an_error_of_the_kernel() {
        #[derive(Clone, Debug, PartialEq)]
        struct Fragile;
        impl LispContext for Fragile {
            fn consume_fuel(&self, amount: u32) -> Result<(), EvalError<Self>> {
                // What 1024 rounds cost, and nothing else here.
                assert_ne!(amount, 64, "as it should");
                Ok(())
            }
        }
        let env = Env::<Fragile>::new_root();
        setup_base_env(env.clone());
        let source = format!("(progn {LOOP} (turns 5000))");
        let form = Parser::new(&source).next().unwrap();
        assert_eq!(
            eval(&form, env, &Fragile),
            Err(EvalError::RuntimeMessage(
                "risp panicked while a kernel was calling it".into()
            ))
        );
    }
}
