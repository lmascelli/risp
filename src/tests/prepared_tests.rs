//! Prepared closures against the interpreter: each program runs in both ways,
//! and gives the same values, errors, call frames, order of effects and fuel.
#[cfg(test)]
mod tests {
    use crate::{
        Env, EvalError, Lambda, LispContext, LispExp, Parser, call_callable, eval, setup_base_env,
    };
    use std::fmt::Write;
    use std::sync::{Arc, Mutex};

    /// A host that writes down what the interpreter asks of it.
    #[derive(Clone, Debug)]
    struct Host {
        prepares: bool,
        caches: bool,
        fuel: u32,
        seen: Arc<Mutex<Seen>>,
    }

    #[derive(Debug, Default)]
    struct Seen {
        spent: u32,
        frames: Vec<String>,
        /// How many frames there ever were.
        pushed: usize,
        logged: Vec<String>,
        /// Set by `(interrupt)`: every charge fails from then on.
        interrupted: bool,
    }

    impl PartialEq for Host {
        fn eq(&self, other: &Self) -> bool {
            Arc::ptr_eq(&self.seen, &other.seen)
        }
    }

    impl Host {
        fn new(prepares: bool, caches: bool) -> Self {
            Self {
                prepares,
                caches,
                fuel: 10_000_000,
                seen: Arc::default(),
            }
        }

        fn interpreting(&self) -> Self {
            Self {
                prepares: false,
                fuel: self.fuel,
                ..Self::new(false, self.caches)
            }
        }
    }

    impl LispContext for Host {
        fn consume_fuel(&self, amount: u32) -> Result<(), EvalError<Self>> {
            let mut seen = self.seen.lock().unwrap();
            if seen.interrupted {
                return Err(EvalError::Signal {
                    symbol: LispExp::symbol("quit".into()),
                    data: LispExp::nil(),
                });
            }
            if self.fuel - seen.spent < amount {
                return Err(EvalError::OutOfFuel);
            }
            seen.spent += amount;
            Ok(())
        }

        fn cache_macro_expansions(&self) -> bool {
            self.caches
        }

        fn prepares_closures(&self) -> bool {
            self.prepares
        }

        fn log_diagnostic(&self, message: &str) {
            self.seen.lock().unwrap().logged.push(message.into());
        }

        fn push_call_frame(&self, frame: &str) {
            let mut seen = self.seen.lock().unwrap();
            seen.frames.push(frame.into());
            seen.pushed += 1;
        }

        fn pop_call_frame(&self) {
            self.seen.lock().unwrap().frames.pop();
        }

        fn call_frame_depth(&self) -> usize {
            self.seen.lock().unwrap().frames.len()
        }

        fn truncate_call_frames(&self, depth: usize) {
            self.seen.lock().unwrap().frames.truncate(depth);
        }
    }

    type Answer = Result<LispExp<Host>, EvalError<Host>>;

    /// A primitive that reads a setting of whoever calls it, by name.
    fn setting(args: &[LispExp<Host>], env: Arc<Env<Host>>, _: &Host) -> Answer {
        let LispExp::Symbol(name) = &args[0] else {
            return Err(EvalError::SetqSymbolRequired);
        };
        Ok(env.get_variable(name).unwrap_or_else(LispExp::nil))
    }

    /// One that binds a variable in the scope of whoever calls it.
    fn bind_here(args: &[LispExp<Host>], env: Arc<Env<Host>>, _: &Host) -> Answer {
        let LispExp::Symbol(name) = &args[0] else {
            return Err(EvalError::SetqSymbolRequired);
        };
        env.set_variable(name.to_string(), args[1].clone());
        Ok(args[1].clone())
    }

    /// One that lists the variables it can see, but those of the root.
    fn visible(_: &[LispExp<Host>], env: Arc<Env<Host>>, _: &Host) -> Answer {
        let mut root = env.clone();
        while let Some(parent) = root.parent().cloned() {
            root = parent;
        }
        let global = root.variable_names();
        let names = env.variable_names().into_iter();
        let names = names.filter(|name| !global.contains(name));
        Ok(LispExp::proper_list(names.map(LispExp::symbol).collect()))
    }

    /// One that defines a function for everybody.
    fn fset(args: &[LispExp<Host>], env: Arc<Env<Host>>, _: &Host) -> Answer {
        let LispExp::Symbol(name) = &args[0] else {
            return Err(EvalError::SetqSymbolRequired);
        };
        let mut root = env;
        while let Some(parent) = root.parent().cloned() {
            root = parent;
        }
        root.set_function(name.to_string(), args[1].clone());
        Ok(LispExp::nil())
    }

    fn interrupt(_: &[LispExp<Host>], _: Arc<Env<Host>>, ctx: &Host) -> Answer {
        ctx.seen.lock().unwrap().interrupted = true;
        Ok(LispExp::nil())
    }

    fn environment() -> Arc<Env<Host>> {
        let env = Env::new_root();
        setup_base_env(env.clone());
        for (name, pointer) in [
            ("setting", setting as crate::LispPrimitive<Host>),
            ("bind-here", bind_here),
            ("fset", fset),
            ("visible", visible),
            ("interrupt", interrupt),
        ] {
            env.set_function(name.into(), LispExp::primitive(pointer, None));
        }
        env
    }

    /// What SOURCE does, form by form, for HOST: a line for each.
    fn trace(source: &str, host: &Host, with_fuel: bool) -> String {
        let env = environment();
        let mut parser = Parser::new(source);
        let mut lines = String::new();
        loop {
            let form = match parser.next::<Host>() {
                Ok(form) => form,
                Err(crate::ParserError::VoidExp) => return lines,
                Err(error) => panic!("{source}: {error:?}"),
            };
            host.seen.lock().unwrap().spent = 0;
            let value = eval(&form, env.clone(), host);
            let mut seen = host.seen.lock().unwrap();
            let spent = seen.spent;
            let frames = std::mem::take(&mut seen.frames);
            let logged = std::mem::take(&mut seen.logged);
            seen.interrupted = false;
            drop(seen);
            write!(lines, "{value:?} {frames:?} {logged:?}").unwrap();
            if with_fuel {
                write!(lines, " {spent}").unwrap();
            }
            lines.push('\n');
        }
    }

    /// Run SOURCE in both ways, with and without a cache of expansions, and
    /// return what it did.
    fn twins(source: &str) -> String {
        let mut last = String::new();
        for caches in [true, false] {
            let host = Host::new(true, caches);
            let prepared = trace(source, &host, true);
            let interpreted = trace(source, &host.interpreting(), true);
            assert_eq!(
                prepared, interpreted,
                "{source}\n(expansions kept: {caches})"
            );
            last = prepared;
        }
        last
    }

    /// Run the call `call` after `definitions` several times, so that what it
    /// calls is interpreted, then prepared, then prepared again if a macro was
    /// expanded meanwhile. Returns the last line.
    fn again(definitions: &str, call: &str) -> String {
        let source = format!("{definitions}\n{}", format!("{call}\n").repeat(12));
        let lines = twins(&source);
        lines.lines().last().unwrap().to_string()
    }

    /// The value of `call`, which is the same in both ways.
    fn value(definitions: &str, call: &str) -> String {
        let line = again(definitions, call);
        let value = line.strip_prefix("Ok(").expect(&line);
        value.split(") [] [] ").next().unwrap().to_string()
    }

    fn prepared(env: &Arc<Env<Host>>, name: &str) -> bool {
        match env.get_function(name) {
            Some(LispExp::Lambda(lambda)) => lambda.prepared.is_ready(),
            other => panic!("{name}: {other:?}"),
        }
    }

    fn run_in(env: &Arc<Env<Host>>, host: &Host, source: &str) -> Answer {
        let mut last = Ok(LispExp::nil());
        let mut parser = Parser::new(source);
        while let Ok(form) = parser.next::<Host>() {
            last = Ok(eval(&form, env.clone(), host)?);
        }
        last
    }

    #[test]
    fn a_value_takes_two_words_and_so_does_an_answer() {
        let two = 2 * size_of::<u64>();
        assert_eq!(size_of::<LispExp<Host>>(), two);
        assert_eq!(size_of::<Option<LispExp<Host>>>(), two);
        assert_eq!(
            size_of::<Result<LispExp<Host>, Box<EvalError<Host>>>>(),
            two
        );
    }

    #[test]
    fn a_closure_is_prepared_once_it_is_called_often() {
        let (env, host) = (environment(), Host::new(true, true));
        run_in(&env, &host, "(defun f (x) (+ x 1)) (f 1) (f 1)").unwrap();
        assert!(!prepared(&env, "f"));
        run_in(&env, &host, "(f 1)").unwrap();
        assert!(prepared(&env, "f"));
        let host = host.interpreting();
        let env = environment();
        run_in(&env, &host, "(defun f (x) (+ x 1)) (f 1) (f 1) (f 1) (f 1)").unwrap();
        assert!(!prepared(&env, "f"));
    }

    #[test]
    fn a_closure_with_a_loop_is_prepared_at_once() {
        for (body, at_once) in [
            ("(while x (setq x nil))", true),
            ("(if x (list 1 (let ((l (dotimes (i 3) i))) l)))", true),
            ("(cond (x 1) ((dolist (y nil) y)))", true),
            ("(car '(while x))", false),
            ("(funcall (lambda () (while nil)))", false),
            ("(fiber (while t (yield)))", false),
        ] {
            let (env, host) = (environment(), Host::new(true, true));
            run_in(&env, &host, &format!("(defun f (x) {body}) (f nil)")).unwrap();
            assert_eq!(prepared(&env, "f"), at_once, "{body}");
        }
    }

    #[test]
    fn every_special_form_is_the_same() {
        for (body, call) in [
            ("(if x 1)", "(list (f nil) (f t))"),
            ("(if x 1 2 3)", "(list (f nil) (f t))"),
            ("(list (if x 1 2 3))", "(list (f nil) (f t))"),
            ("(when x (setq g x) (list g))", "(list (f nil) (f 1))"),
            ("(list (when x (setq g x) g))", "(list (f nil) (f 1))"),
            ("(unless x (setq g 5) g)", "(list (f nil) (f 1))"),
            (
                "(cond ((= x 1) 'one 'uno) ((> x 5)) (t (list x)))",
                "(list (f 1) (f 6) (f 2))",
            ),
            (
                "(list (cond ((= x 1) 'one) ((> x 5)) (nil 1)))",
                "(list (f 1) (f 6) (f 2))",
            ),
            ("(and x (setq g x) (list x g))", "(list (f nil) (f 1))"),
            ("(list (and x 1 (or nil x)))", "(list (f nil) (f 1))"),
            ("(or x (setq g 3) 4)", "(list (f nil) (f 1))"),
            ("(list (or x nil) (and) (or))", "(list (f nil) (f 1))"),
            ("(progn) (progn 1 (setq g x) g)", "(f 1)"),
            ("(list (progn) (progn 1 (setq g x) g))", "(f 1)"),
            ("(prog1 x (setq x 2) (setq g x))", "(list (f 1) g)"),
            ("(prog2 (setq g x) (+ g 1) (setq g 9))", "(list (f 1) g)"),
            (
                "(let ((i 0) (r nil)) (while (< i x) (setq r (cons i r) i (1+ i))) r)",
                "(f 5)",
            ),
            (
                "(let ((i 0)) (while (< i x) (setq i (1+ i)) (* i 2)))",
                "(f 100)",
            ),
            (
                "(let ((s 0)) (dolist (i x s) (setq s (+ s i))))",
                "(f '(1 2 3))",
            ),
            (
                "(let ((s 0)) (dolist (i x) (setq s (+ s i))) s)",
                "(f '(1 2 3))",
            ),
            (
                "(let ((s nil)) (dotimes (i x (cons i s)) (setq s (cons i s))))",
                "(f 4)",
            ),
            (
                "(let ((s nil)) (dotimes (i x) (setq i 7) (setq s (cons i s))) s)",
                "(f 4)",
            ),
            ("(let ((x (+ x 1)) (y x)) (list x y))", "(f 1)"),
            ("(let* ((x (+ x 1)) (y x) z) (list x y z))", "(f 1)"),
            ("(let ((y 1) (y 2)) y)", "(f 1)"),
            ("(let* ((y 1) (y (+ y 2))) y)", "(f 1)"),
            ("(let () x) (let nil x)", "(f 1)"),
            ("[x (+ x 1) \"a\"]", "(f 1)"),
            ("(list 'a :key t nil () \"s\" 1.5 '(a . b))", "(f 1)"),
            ("(function x)", "(f 1)"),
            (
                "(list #'car #'(a b) (function (lambda (y) (+ x y))))",
                "(length (f 1))",
            ),
            ("(funcall #'(lambda (y) (+ x y)) 2)", "(f 1)"),
            ("`(a ,x ,@(list 1 x) [,x] (b . ,x))", "(f 1)"),
            ("{a (+ x 1)}", "(f 1)"),
            ("((lambda (y) (* y x)) 3)", "(f 2)"),
            ("(catch 'k (when x (throw 'k 5)) 6)", "(list (f nil) (f 1))"),
            (
                "(catch 'k (catch 'j (throw 'k x)) 6)",
                "(list (f nil) (f 1))",
            ),
            ("(catch 'k)", "(f 1)"),
            (
                "(condition-case e (car x) (error (list 'bad e)))",
                "(list (f nil) (f 5))",
            ),
            (
                "(list (condition-case e (car x) (error)))",
                "(list (f nil) (f 5))",
            ),
            (
                "(condition-case nil (error \"no %s\" x) ((quit error) (setq g 1) 'hm))",
                "(f 5)",
            ),
            (
                "(condition-case x (car x) (error (setq x (cdr x)) x))",
                "(f 5)",
            ),
            (
                "(let ((y 1)) (unwind-protect (setq y 2) (setq g y)))",
                "(list (f 5) g)",
            ),
            ("(list (unwind-protect x))", "(f 5)"),
            ("(defvar h1 x) (setq g h1)", "(progn (f 5) g)"),
            (
                "(length x)",
                "(list (f nil) (f \"abc\") (f [1 2]) (f '(1)))",
            ),
            ("(setq g x g (+ g 1))", "(list (f 5) g)"),
            ("(list (setq g x h 3 g 4))", "(list (f 5) g h)"),
            ("(fiber-done-p (fiber x))", "(f 5)"),
            ("(resume (fiber (yield x) 2))", "(f 5)"),
            (
                "(let ((v (vector 1 2 x))) (aset v 0 (aset v 1 'y)) v)",
                "(f 5)",
            ),
            (
                "(let ((v [1 2])) (dotimes (i 2 v) (aset v i (+ x i))))",
                "(f 5)",
            ),
            (
                "(let ((m [[1] [2]])) (aset (aref m (- x 4)) 0 x) m)",
                "(f 5)",
            ),
            (
                "(setq g [1 2]) (aset g 0 x) (list (aset g 1 x) g)",
                "(list (f 5) g)",
            ),
            (
                "(let ((v x)) (funcall (lambda () (aset v 0 9))) (list v x))",
                "(f [1 2])",
            ),
            (
                "(list (aref x 1) (length x) (elt x 1) (substring x 1 2))",
                "(f \"né🎉\")",
            ),
        ] {
            again(&format!("(defun f (x) {body})"), call);
        }
    }

    #[test]
    fn what_fails_fails_in_the_same_way() {
        for body in [
            "(car x)",
            "(list (car x))",
            "(+ 1 x)",
            "(< 1 x)",
            "(if (< 1 x) 1)",
            "(aref [1 2] 7)",
            "(nth 1 x)",
            "(undefined x)",
            "(list 1 (undefined x))",
            "undefined-variable",
            "(list undefined-variable)",
            "(setq undefined-variable-2)",
            "(setq nil 1)",
            "(let ((a)) a)",
            "(let (5) a)",
            "(let* ((a 1) (t 2)) a)",
            "(let)",
            "(cond x)",
            "(cond ())",
            "(quote)",
            "(quote a b)",
            "(if)",
            "(if x)",
            "(while)",
            "(prog1)",
            "(prog2 1)",
            "(when)",
            "(unless)",
            "(dolist)",
            "(dolist (a 5) a)",
            "(dolist (a) a)",
            "(dotimes (a 'b) a)",
            "(dotimes (nil 3) a)",
            "(catch)",
            "(catch 'a (throw 'b x))",
            "(throw 'b x)",
            "(unwind-protect)",
            "(unwind-protect (car x) (setq g 1) (car 6) (car 7))",
            "(list (unwind-protect 1 (car 6)))",
            "(condition-case)",
            "(condition-case 5 x)",
            "(condition-case e (car x) 7)",
            "(condition-case e (car x) (arith-error 1))",
            "(condition-case e (car x) (error (car 9)))",
            "(condition-case e (throw 'z 1) (error (car 9)))",
            "(lambda)",
            "(lambda (nil) 1)",
            "(function)",
            "(function (lambda))",
            "((lambda (a) a))",
            "(5 6)",
            "(\"a\")",
            "(yield 1)",
            "(funcall 'g2 x)",
            "(funcall (lambda (a) a))",
            "(mapcar (lambda (a) (car a)) (list x))",
            "(signal 'mine (list x))",
            "(progn (car x) 1)",
            "(let ((y (car x))) y)",
            "(or nil (car x))",
            "(and 1 (car x))",
            "(equal x)",
            "(not)",
            "(1+ 1 2)",
            "(aset)",
            "(aset x 0 1)",
            "(aset 5 0 1)",
            "(aset x 0 1)",
            "(let ((v [1 2])) (aset v 2 (setq g 1)))",
            "(let ((v [1 2])) (aset v (car x) 1))",
            "(let ((v [1 2])) (aset v 0 (car x)))",
            "(aref \"abc\" 7)",
            "(aset undefined-variable-3 0 1)",
            "`(,(car x))",
            "(f)",
            "(f 1 2 3)",
        ] {
            let line = again(
                &format!("(defun f (x) {body}) (defun k (x) (list 1 (f x)) 2)"),
                "(k 'b)",
            );
            assert!(line.starts_with("Err("), "{body}: {line}");
        }
    }

    /// What a run knows without evaluating anything, it looks at where it is.
    /// Each program is one where that could come to something else.
    #[test]
    fn operands_that_are_at_hand_are_the_same() {
        // By every number that a list can be asked for, in each of the ways to
        // a node.
        for index in ["0", "1", "2", "3", "70", "-1", "-0.0", "1.5", "(/ 0.0 0.0)"] {
            for list in ["'(1 nil 3)", "'(1 nil . 3)", "nil", "'(1 . 2)"] {
                again(
                    "(defun f (n l) (nth n l) (list (nth n l) (if (nth n l) 1 2) (cons n (nth n l))
                       (car (list (nth n l))) (null (nth n l)) (let ((m (nth n l))) m)))",
                    &format!("(f {index} {list})"),
                );
            }
            // Something that is no list, or no number.
            again(
                "(defun f (n l) (list (nth n l)))",
                &format!("(f {index} 5)"),
            );
            again(
                "(defun f (n l) (if (nth l n) 1 2))",
                &format!("(f {index} 'a)"),
            );
        }
        for body in [
            // Parts of parts, and what they are compared with.
            "(list (car (cdr x)) (cdr (car x)) (car (nth 1 x)) (nth 1 (nth 1 x)))",
            "(list (eq (car x) (nth 0 x)) (equal (nth 0 x) (car x)) (not (cdr (cdr (cdr x)))))",
            "(if (car (car x)) (if (cdr (nth 1 x)) (if (car (nth 9 x)) 1 2) 3) 4)",
            "(list (+ (car (car x)) (nth 1 (nth 1 x))) (< (car (car x)) (nth 0 (cdr (nth 0 x)))))",
            // Numbers of numbers, and one of them that is none.
            "(let ((a 7) (b 2)) (list (+ (* a b) (- a b)) (/ (1+ a) b) (max a (1- b)) (min a -0.0)))",
            "(let ((a 7)) (list (floor (/ a 2)) (floor (- 0 0.5)) (/ (+ 1 -0.0) a) (- 0.0 0.0)))",
            "(let ((a 7) (b 0)) (condition-case e (list (/ (* a a) (* b a))) (error e)))",
            "(let ((a 7) (b x)) (condition-case e (+ 1 (* 2 (+ a b))) (error e)))",
            "(let ((a 7) (b x)) (condition-case e (if (< 1 (* 2 (+ a b))) 1 2) (error e)))",
            "(let ((a 7) (b x)) (condition-case e (progn (setq a (+ a b)) a) (error (list a e))))",
            "(let ((a 7)) (list (setq a (1+ a)) (setq a (+ a a) a (* 2 a)) a))",
            // Elements.
            "(let ((v [1 [2 3] nil]) (i 0)) (list (aref v i) (aref (aref v (1+ i)) i) (aref v 2)))",
            "(let ((v [1 2]) (i 1)) (list (+ (aref v 0) (aref v (- i 0))) (< (aref v -0.0) 5)))",
            "(let ((v [1 2])) (condition-case e (+ 1 (aref v 2)) (error e)))",
            "(let ((v [1 2])) (condition-case e (+ 1 (aref v 0.5)) (error e)))",
            "(let ((v \"ab\")) (condition-case e (list (aref v 1) (+ 1 (aref v 0))) (error e)))",
            "(let ((v [a 2])) (condition-case e (if (< 1 (aref v 0)) 1) (error e)))",
            // Texts.
            "(let ((a \"ab\") (b \"né\")) (list (string= a a) (string= a b) (if (string= a \"ab\") b)))",
            "(let ((a \"ab\")) (condition-case e (string= a 'ab) (error e)))",
            // From left to right, each with the value that it has then.
            "(let ((a 1)) (list (+ a (setq a 5)) (+ (setq a 3) a) (- a (progn (setq a 1) 1)) a))",
            "(let ((a 1)) (list (< a (setq a 0)) (eq a (setq a 5)) (equal (setq a 6) a)))",
            "(let ((l (list 1 2))) (list (car l) (cons (car l) (setq l (cdr l))) (car l)))",
            // Variables that a closure has, and those of the root.
            "(let* ((a 1) (up (lambda () (setq a (1+ a))))) (list (+ a (funcall up) a) (< a 2) (1+ a)))",
            "(let* ((l x) (cut (lambda () (setq l (cdr l))))) (funcall cut) (list (car l) (nth 0 l)))",
            "(setq g 5) (list (+ g 1) (* g (+ g g)) (progn (setq g (1+ g)) g) (< g 7) (1- g))",
            "(setq g 'a) (condition-case e (+ 1 g) (error e))",
            "(condition-case e (+ 1 nowhere) (error e))",
            "(condition-case e (if (< 1 nowhere) 1) (error e))",
        ] {
            again(&format!("(defun f (x) {body})"), "(f '((1 2) (3 4)))");
            again(
                &format!("(defun f (x) (list {body}))"),
                "(f '((nil 2) (3)))",
            );
        }
    }

    #[test]
    fn arguments_are_bound_in_the_same_way() {
        for (definition, call) in [
            (
                "(defun f (a &optional b c) (list a b c))",
                "(list (f 1) (f 1 2) (f 1 2 3))",
            ),
            (
                "(defun f (a &rest r) (list a r))",
                "(list (f 1) (f 1 2) (f 1 2 3))",
            ),
            (
                "(defun f (a &optional b &rest r) (list a b r))",
                "(list (f 1) (f 1 2) (f 1 2 3))",
            ),
            ("(defun f (&rest r) r)", "(list (f) (f 1 2))"),
            ("(defun f (a a) a)", "(f 1 2)"),
            ("(defun f ())", "(f)"),
            ("(defun f () \"doc\")", "(f)"),
            ("(defun f (&rest r) r)", "(apply 'f 1 '(2 3))"),
            (
                "(defun f (a &optional b) (list a b))",
                "(mapcar 'f '(1 2 3 4))",
            ),
        ] {
            again(definition, call);
        }
        assert!(again("(defun f (a) a)", "(f)").contains("expected: 1, got: 0"));
        assert!(again("(defun f (a) a)", "(f 1 2)").contains("expected: 1, got: 2"));
    }

    #[test]
    fn closures_share_the_variables_that_they_see() {
        assert_eq!(
            value(
                "(defun f () (let ((n 0)) (list (lambda () (setq n (1+ n))) (lambda () n))))",
                "(let ((c (f))) (funcall (car c)) (funcall (car c)) (funcall (cadr c)))"
            ),
            "2"
        );
        // Each turn has a variable of its own, but the one of the loop.
        assert_eq!(
            value(
                "(defun f () (let (r) (dotimes (i 3) (let ((j (* 2 i))) \
                 (setq r (cons (lambda () (list i j)) r)))) r))",
                "(mapcar 'funcall (f))"
            ),
            "((2 4) (2 2) (2 0))"
        );
        assert_eq!(
            value(
                "(defun f (n) (let ((g (lambda () n))) (setq n (+ n 1)) \
                 (list (funcall g) n (progn (funcall (lambda () (setq n 9))) n) (funcall g))))",
                "(f 1)"
            ),
            "(2 2 9 9)"
        );
        // A variable that is bound again is another.
        assert_eq!(
            value(
                "(defun f () (let (gs) (let ((a 1)) (setq gs (cons (lambda () (setq a (1+ a))) \
                 gs))) (let ((b 10)) (setq gs (cons (lambda () (setq b (1+ b))) gs)) (setq b 20)) \
                 (append (mapcar 'funcall gs) (mapcar 'funcall gs))))",
                "(f)"
            ),
            "(21 2 22 3)"
        );
        // In the values of a `let*`, a closure sees what is bound later.
        assert_eq!(
            value(
                "(defun f (n) (let* ((walk (lambda (n) (if (= n 0) (list end) \
                 (cons n (funcall walk (1- n)))))) (end 'stop)) (funcall walk n)))",
                "(f 3)"
            ),
            "(3 2 1 stop)"
        );
        assert_eq!(
            value(
                "(setq y 'global) (defun f () (let* ((a (setting 'y)) (y 1) (b (setting 'y))) \
                 (list a b)))",
                "(f)"
            ),
            "(global 1)"
        );
        // A counter made by a function that is long gone.
        assert_eq!(
            value(
                "(defun counter (n) (lambda (&optional by) (setq n (+ n (or by 1))))) \
                 (setq c (counter 5))",
                "(progn (funcall c) (funcall c 2) (- (funcall c) (funcall c)))"
            ),
            "-1"
        );
    }

    #[test]
    fn primitives_see_and_change_the_variables_of_their_caller() {
        assert_eq!(
            value(
                "(setq tab 8) (defun f (x) (let ((tab x)) (list (setting 'tab) \
                 (let ((tab (* 2 x))) (setting 'tab)) (setting 'x))))",
                "(list (f 4) (setting 'tab))"
            ),
            "((4 8 4) 8)"
        );
        assert_eq!(
            value(
                "(defun f (x) (let ((l '(1))) (set 'x 7) (add-to-list 'l 2) (list x l \
                 (symbol-value 'l) (boundp 'l) (boundp 'nowhere))))",
                "(f 1)"
            ),
            "(7 (2 1) (2 1) t nil)"
        );
        // Through closures and callbacks, and where a closure keeps them.
        assert_eq!(
            value(
                "(defun f (x) (let ((k (lambda () (setting 'x)))) (mapcar (lambda (y) \
                 (set 'x (+ x y)) (list y x (setting 'x) (funcall k))) '(1 2))))",
                "(f 1)"
            ),
            "((1 2 2 2) (2 4 4 4))"
        );
        assert_eq!(
            value(
                "(defun f (x &rest more) (let ((y 1)) (let* ((z 1) (w (visible))) \
                 (list w (visible)))))",
                "(f 1)"
            ),
            "((more x y z) (more w x y z))"
        );
        assert_eq!(
            value(
                "(defun f (x) (eval '(let ((y 5)) (setq x (+ x y)))) (list x (eval 'x) \
                 (eval-string \"(* 2 x)\")))",
                "(f 1)"
            ),
            "(6 6 12)"
        );
    }

    #[test]
    fn what_is_bound_by_name_lasts_as_long_as_the_scope() {
        // The same as in the interpreter, but not every host binds here.
        assert_eq!(
            value(
                "(setq w 'global) (defun f () (list (let () (bind-here 'w 1) (list w \
                 (let ((q 2)) (bind-here 'z 3) (list w q z)) (setting 'z))) w))",
                "(f)"
            ),
            "((1 (1 2 3) nil) global)"
        );
        assert_eq!(
            value(
                "(defun f (n) (let () (defun local-one (x) (* x n)) (list (local-one 3) \
                 (mapcar 'local-one '(1 2)))))",
                "(append (f 2) (f 5))"
            ),
            "(6 (2 4) 15 (5 10))"
        );
        assert_eq!(
            value(
                "(setq w 1) (defun f (x) (bind-here 'w x) (dotimes (i 2) (bind-here 'v i)) \
                 (condition-case e (progn (bind-here 'u 1) (car 5)) (error (list w u))))",
                "(list (f 7) w)"
            ),
            "((7 1) 1)"
        );
        // Closures that were there before see it, if they are in that scope.
        assert_eq!(
            value(
                "(defun f () (let (k) (setq k (lambda () (list (helper) v))) (defun helper () 1) \
                 (defvar v 2) (list (funcall k) (progn (setq v 3) (funcall k)) \
                 (progn (defun helper () 9) (funcall k)))))",
                "(f)"
            ),
            "((1 2) (1 3) (9 3))"
        );
        assert_eq!(
            value(
                "(setq w 0) (defun f () (let* ((k nil) (before (lambda () w))) (list \
                 (let ((x 1)) (setq k (lambda () w)) (bind-here 'w 1) (list w (funcall k) \
                 (funcall before))) w (funcall k) (funcall before) (progn (bind-here 'w 2) \
                 (list w (funcall k) (funcall before))))))",
                "(f)"
            ),
            "((1 1 0) 0 1 0 (2 1 2))"
        );
        assert_eq!(
            value(
                "(defun f () (let ((ks nil)) (dotimes (i 3) (defun g () i) \
                 (let ((j i)) (defun h () (list (g) j)) (setq ks (cons (lambda () (h)) ks)))) \
                 (mapcar 'funcall ks)))",
                "(f)"
            ),
            "((2 2) (2 1) (2 0))"
        );
        assert!(
            again("(defun f () (let () (bind-here 'v 1) v) (list v))", "(f)")
                .starts_with("Err(UnboundVariable")
        );
    }

    #[test]
    fn redefinitions_are_noticed_at_once() {
        assert_eq!(
            value(
                "(defun g () 1) (defun f () (list (g) (progn (eval '(defun g () 2)) \
                 (fset 'g (lambda () 3)) (g)) (g)))",
                "(progn (fset 'g (lambda () 1)) (f))"
            ),
            "(1 2 2)"
        );
        twins(
            "(defun g (x) (+ x 1)) (defun f (x) (list (g x) (car (list x)) (not x)))
             (f 1) (f 1) (f 1) (f 1)
             (defun g (x) (* x 10))
             (f 2) (f 2) (f 2) (f 2) (f 2) (f 2)
             (defmacro g (x) (list 'quote x))
             (f 3) (f 3) (f 3) (f 3) (f 3) (f 3) (f 3)
             (defmacro g (x) (list '1+ x))
             (f 3) (f 3) (f 3) (f 3) (f 3) (f 3) (f 3)
             (fset 'real-car (symbol-function 'car))
             (defun car (x) (list 'mine (real-car x)))
             (f 4) (f 4) (f 4) (f 4) (f 4)
             (defun not (x) 'never)
             (f 4) (f 4) (f 4) (f 4) (f 4) (if (not nil) 1 2)
             (defun h () (if (not nil) 1 2))
             (h) (h) (h) (h) (h)",
        );
        // While it runs, and for operands that do it.
        for body in [
            "(list (car (progn (fset 'car (lambda (x) 'new)) '(1))) (car '(2)))",
            "(list (+ 1 (progn (fset '+ (lambda (a b) 'new)) 2)) (+ 1 2))",
            "(if (not (progn (fset 'not (lambda (x) nil)) nil)) 1 2)",
            "(if (< 1 (progn (fset '< (lambda (a b) nil)) 5)) 1 2)",
            "(vectorp (progn (fset 'vectorp (lambda (x) 'new)) [1]))",
            "(g (progn (fset 'g (lambda (x) (list 'new x))) 1))",
            "(list (g (progn (fset 'g (lambda (x) (list 'new x))) 1)))",
            "(progn (g 1) (eval '(defmacro g (x) ''macro)) (g (car 5)))",
            "(progn (eval '(defun later () 'now)) (later))",
            "(progn (fset '+ (lambda (a b) 'new)) (list (+ 1 2) (let ((a 1)) (setq a (+ a a)) a)))",
            "(progn (fset 'nth (lambda (a b) 'new)) (list (nth 0 '(1)) (if (nth 0 nil) 1 2)))",
            "(progn (fset 'car (lambda (a) 5)) (list (+ 1 (car '(1))) (< (car '(1)) 3)))",
        ] {
            let source = format!(
                "(defun g (x) x) (defun f () {body}) (defun k () (f))
                 (k) (k) (k) (k) (k) (k)"
            );
            twins(&source);
            // Prepared before anything is redefined.
            let source = format!(
                "(defun g (x) x) (setq redefine nil) (defun f () (when redefine {body}))
                 (f) (f) (f) (f) (setq redefine t) (f) (f) (f)"
            );
            twins(&source);
        }
    }

    /// What it alone kept goes with it: the vector is then of `w` only, and to
    /// change that takes no copy, which would have its price.
    #[test]
    fn a_closure_is_released_when_it_is_redefined() {
        for redefine in [
            "(progn (g) (fset 'g (lambda () 1)))",
            "(progn (g) (g) (h) (fset 'g (lambda () 1)))",
            "(progn (g) (h))",
            "(progn (h) (g) (fset 'g (lambda () 1)) (g))",
            "(progn (g) (funcall (lambda () (fset 'g (lambda () 1)) (aset w 1 1))))",
        ] {
            twins(&format!(
                "(setq w (make-vector 50 0) last nil)
                 (defun h () (when last (fset 'g (lambda () 1))))
                 (fset 'g (let ((u w)) (lambda () (length u))))
                 (defun f (redefine) (if redefine (progn {redefine} (aset w 0 1)) (g) (h)) 2)
                 (f nil) (f nil) (f nil) (f nil) (f nil) (setq last t) (f t)"
            ));
        }
    }

    #[test]
    fn a_macro_can_be_redefined_between_two_calls() {
        assert_eq!(
            value(
                "(defmacro m (x) (list '1+ x)) (defun f () (list (m 5) (progn \
                 (eval '(defmacro m (x) (list '1- x))) (m 5)) (m 5)))",
                "(f)"
            ),
            "(6 4 4)"
        );
    }

    #[test]
    fn functions_can_be_defined_after_their_callers() {
        twins(
            "(defun f (x) (if x (later 1) 0)) (f nil) (f nil) (f nil) (f nil) (f 1) (f 1)
             (defun later (y) (list y)) (f 1) (f 1) (f 1) (f nil)
             (defalias 'other 'later) (defun g (x) (other x)) (g 1) (g 1) (g 1) (g 1)
             (defun later (y) (vector y)) (g 1) (g 1) (g 1)
             (fset 'loop-a 'loop-b) (fset 'loop-b 'loop-a) (defun h () (loop-a))
             (h) (h) (h) (h)
             (fset 'five 5) (defun i () (five 6)) (i) (i) (i) (i) (i)",
        );
    }

    #[test]
    fn macros_are_expanded_when_the_interpreter_would() {
        let line = again(
            "(setq expanded nil)
             (defmacro noted (x) (setq expanded (cons x expanded)) `(list ,x))
             (defmacro nested (x) `(noted (noted ,x)))
             (defun f (x) (cond ((= x 1) (noted 1)) ((= x 2) (noted (+ x 1))) (t (nested x))))
             (setq turn 0)",
            "(progn (setq turn (1+ turn)) (list (f (if (< turn 8) 1 turn)) expanded))",
        );
        assert!(line.starts_with("Ok("), "{line}");
        assert_eq!(
            value(
                "(defmacro my-while (test &rest body) `(let ((again t)) (while (and again ,test) \
                 ,@body))) (defun f (n) (let ((s 0)) (my-while (> n 0) (setq s (+ s n) n (1- n))) \
                 s))",
                "(f 10)"
            ),
            "55"
        );
        // One that makes closures out of the caller's variables.
        assert_eq!(
            value(
                "(defmacro later (&rest body) `(lambda () ,@body))
                 (defun f (n) (let ((g (later (setq n (1+ n)))) (h (later n))) \
                 (funcall g) (setq n (* n 10)) (funcall g) (list n (funcall h))))",
                "(f 1)"
            ),
            "(21 21)"
        );
        // One that fails.
        again("(defmacro bad () (car 5)) (defun f () (list (bad)))", "(f)");
        again(
            "(setq tries 0) (defmacro bad () (setq tries (1+ tries)) (if (< tries 9) (car 1) 7)) \
             (defun f () (list (bad)))",
            "(condition-case e (f) (error (list e tries)))",
        );
        // What the base environment has.
        assert_eq!(
            value(
                "(defun f (l) (let ((r nil)) (dolist (x l) (push (1+ x) r)) (pop r) \
                 (when-let ((a (car r))) (push a r)) (if-let ((b nil)) 1 r)))",
                "(f '(1 2 3))"
            ),
            "(3 3 2)"
        );
    }

    /// The first call finds macros without an expansion, or changes what it
    /// calls: a loop does not go on like that.
    #[test]
    fn a_loop_goes_on_with_better_code() {
        for body in [
            "(let ((i 0) (l nil)) (while (< i 1000) (push i l) (incf i)) (length l))",
            "(let ((i 0)) (while (progn (incf i) (< i 1000))) i)",
            "(let ((s 0)) (dolist (x (number-sequence 1 1000)) (incf s x)) s)",
            "(let ((s 0)) (dotimes (i 1000) (when-let ((x (* i 2))) (incf s x))) s)",
            // A macro for each of some turns, and loops in one another.
            "(let ((s 0)) (dotimes (i 1000) (cond ((= i 7) (incf s)) ((= i 70) (decf s)))) s)",
            "(let ((s 0)) (dotimes (i 30) (dotimes (j 30) (if (> i 10) (incf s) (decf s)))) s)",
            // Redefined after the first turn, and in all the first ones.
            "(dotimes (i 1000) (if (= i 1) (fset 'g (lambda (x) x))) (if (< i 3) (g i)))",
            "(dotimes (i 1000) (if (< i 9) (fset 'g (lambda (x) x))) (if (< i 9) (g i)))",
            // Called after the loop, by the code that was there before.
            "(let ((i 0)) (while (< i 1000) (incf i) (if (= i 500) (fset 'g 'car))) (g '(new)))",
        ] {
            let source = format!("(fset 'g (setq old (lambda (x) x))) (defun f () {body}) (f)");
            twins(&source);
            // The interpreter has a frame for each call, a run only for some.
            let host = Host::new(true, true);
            trace(&source, &host, false);
            let pushed = host.seen.lock().unwrap().pushed;
            assert!(pushed < 100, "{body}: {pushed}");
        }
    }

    #[test]
    fn a_loop_that_goes_on_has_the_same_variables() {
        for (body, expected) in [
            ("(let ((i 0)) (while (< i 1) (incf i) (* 10 i)))", "10"),
            (
                "(let (l) (dotimes (i 4 l) (incf i 5) (push i l)))",
                "(8 7 6 5)",
            ),
            // Closures made before, and slots that only the expansion has.
            (
                "(let ((s 0) (fs nil)) (dotimes (i 4) (keep (+ s i))) (incf s 100) \
                 (append (mapcar 'funcall fs) (mapcar 'funcall fs)))",
                "(4 3 2 1 5 4 3 2)",
            ),
            (
                "(let ((s 0) (fs nil)) (dolist (i '(1 2 3)) (push (lambda () (incf s i)) fs) \
                 (keep s) (incf s 10)) (list s (mapcar 'funcall fs) s))",
                "(30 (21 33 11 36 1 39) 39)",
            ),
            // A name that a `let*` binds after the loop.
            (
                "(let* ((a (let ((s 0)) (dotimes (i 3) (incf s y)) s)) (y 1)) (list a y))",
                "(300 1)",
            ),
            // What a scope binds by name, and what is left in the middle.
            (
                "(let (l) (dotimes (i 3) (defun near (x) (+ x i)) (defvar once i) \
                 (push (list (near 10) once) l)) l)",
                "((12 0) (11 0) (10 0))",
            ),
            (
                "(let* ((i 0) (get (lambda () late))) (while (< i 4) (incf i) \
                 (if (= i 3) (defvar late i))) (list late (funcall get)))",
                "(3 3)",
            ),
            (
                "(let ((i 0) (fs nil)) (while (< i 4) (incf i) (push (lambda () after) fs)) \
                 (defvar after y) (mapcar 'funcall fs))",
                "(100 100 100 100)",
            ),
            (
                "(let ((s 0)) (list (catch 'out (dotimes (i 9) (incf s) (if (= i 5) \
                 (throw 'out i)))) (condition-case nil (dolist (i '(1 2 b)) (incf s i)) \
                 (error s)) s))",
                "(5 9 9)",
            ),
            (
                "(if (= n 0) 1 (let ((s 1)) (dotimes (i n) (incf s (f i))) s))",
                "16",
            ),
        ] {
            let definitions = format!(
                "(setq y 100) (defmacro keep (x) `(let ((v ,x)) (push (lambda () (incf v)) fs)))
                 (defun f (n) {body})"
            );
            assert_eq!(value(&definitions, "(f 4)"), expected, "{body}");
        }
    }

    /// Loops at the top of a program, and in a closure that is never prepared.
    #[test]
    fn a_loop_is_resolved_where_it_is() {
        for program in [
            "(dotimes (i 1000) (null i))",
            "(dolist (i (number-sequence 1 1000)) (null i))",
            "(setq i 0) (while (< i 1000) (setq i (1+ i)))",
            "(let ((i 0)) (while (< i 1000) (setq i (1+ i))) i)",
            "(let* ((i 0) (j i)) (if j (while (< i 1000) (setq i (+ i j 1)))) i)",
            "(let ((i 0) (l nil)) (while (< i 1000) (push i l) (incf i)) (length l))",
            "(eval '(dotimes (i 1000) (null i)))",
            "(defun g () (repeat 1000 (null 1))) (g)",
            "(funcall (let () (defun h () 1) (lambda () (dotimes (i 1000) (null i)))))",
            "(funcall (let () (defun h () 1) (lambda (i) (while (< i 1000) (incf i)))) 0)",
        ] {
            let source = format!(
                "(defmacro repeat (n &rest body)
                   `(let ((left ,n)) (while (> left 0) (setq left (1- left)) ,@body)))
                 {program}"
            );
            twins(&source);
            let pushed = |prepares| {
                let host = Host::new(prepares, true);
                trace(&source, &host, false);
                host.seen.lock().unwrap().pushed
            };
            assert!(pushed(true) < 100, "{program}: {}", pushed(true));
            assert!(pushed(false) >= 1000, "{program}: {}", pushed(false));
        }
    }

    #[test]
    fn a_loop_at_the_top_can_suspend_if_the_host_lets_it() {
        for source in [
            "(let ((i 0)) (while (< i 9) (setq i (1+ i)) (yield i)))",
            "(let* ((i 0)) (while (< i 9) (setq i (1+ i)) (yield i)))",
        ] {
            let form = Parser::new(source).next().unwrap();
            crate::eval::grant_yield_permission();
            let answer = eval(&form, environment(), &Host::new(true, true));
            assert!(matches!(answer, Err(EvalError::Yielded { .. })));
        }
    }

    #[test]
    fn a_loop_out_of_closures_does_the_same() {
        for (program, expected) in [
            // `while` binds where it is, and the others in their own scope.
            (
                "(setq i 0) (while (< i 5) (incf i) (defvar once i) (defun late () i))
                 (list once (late))",
                "(1 5)",
            ),
            (
                "(dotimes (i 5) (defvar once i) (defun late () i))
                 (list (boundp 'once) (fboundp 'late))",
                "(nil nil)",
            ),
            (
                "(let () (defvar once 7) (dotimes (i 5) (defun late () once)) (boundp 'late))
                 (list (boundp 'once) (fboundp 'late))",
                "(nil nil)",
            ),
            (
                "(let ((a (defvar once 7)) (b 1)) (while (< b once) (incf b)) (setq a b))
                 (list once (boundp 'b))",
                "(7 nil)",
            ),
            // One variable for all the turns, and who made a closure sees it.
            (
                "(setq fs nil) (dotimes (i 5) (push (lambda () (incf i)) fs)) (mapcar 'funcall fs)",
                "(5 6 7 8 9)",
            ),
            (
                "(setq i 0 fs nil) (while (< i 5) (push (lambda () (list i)) fs) (incf i))
                 (setq i 'x) (funcall (car fs))",
                "(x)",
            ),
            // No turns, or not all of them.
            ("(dotimes (i 0 i) (car i))", "0"),
            ("(dolist (i nil (list i)) (car i))", "(nil)"),
            ("(while nil (car 1))", "nil"),
            ("(let ((i 3)) (while nil) i)", "3"),
            ("(setq i 0) (while (< i 9) (setq i (1+ i)) (* i 10))", "90"),
            (
                "(catch 'out (dotimes (i 9) (if (= i 5) (throw 'out i))))",
                "5",
            ),
            (
                "(setq s 0) (condition-case nil (dolist (i '(1 2 3 4 5 b 7)) (incf s i)) (error s))",
                "15",
            ),
            // A value that the loop changes, and what it calls.
            (
                "(setq v (make-vector 6 0)) (dotimes (i 6) (aset v i (* i i)) v) v",
                "[0 1 4 9 16 25]",
            ),
            (
                "(defun g (x) (list x)) (setq l nil) (dotimes (i 6)
                   (if (= i 3) (defalias 'g 'car)) (push (g '(1)) l)) l",
                "(1 1 1 ((1)) ((1)) ((1)))",
            ),
            (
                "(fset 'g (setq old (lambda (x) x))) (setq i 0 l nil) (while (< i 6)
                   (setq i (1+ i)) (if (= i 4) (fset 'g 'car)) (setq l (cons (g '(1)) l))) l",
                "(1 1 1 (1) (1) (1))",
            ),
        ] {
            let lines = twins(program);
            let last = lines.lines().last().unwrap();
            let value = last.strip_prefix("Ok(").expect(last);
            assert_eq!(value.split(") [] [] ").next(), Some(expected), "{program}");
        }
        for failing in [
            "(dotimes (i 9) (list (car i)))",
            "(dolist (i '(1 2 3 4 5 6)) (if (> i 4) (throw 'out i)))",
            "(let ((i 0)) (while (< i 9) (setq i (1+ i)) (undefined i)))",
            "(dolist (i '(1 2 . 3)) (undefined))",
            "(dolist (i '(1 2 3 4 5 6)) (yield i))",
            "(let ((i 0)) (while t (yield i)))",
        ] {
            assert!(twins(failing).starts_with("Err"), "{failing}");
        }
    }

    #[test]
    fn a_loop_of_calls_takes_no_stack() {
        for (definitions, call) in [
            ("(defun f (n) (if (> n 0) (f (1- n)) 'done))", "(f 100000)"),
            (
                "(defun f (n) (cond ((> n 0) (let ((m (1- n))) (let* ((k m)) (g k)))) (t 'done))) \
                 (defun g (n) (and t (or nil (progn 1 (when t (f n))))))",
                "(f 50000)",
            ),
            (
                "(defun f (n) (condition-case nil (if (> n 0) (car 5) 'done) (error (f (1- n)))))",
                "(f 20000)",
            ),
            (
                "(defmacro my-when (test then) (list 'if test then ''done)) \
                 (defun f (n) (my-when (> n 0) (f (1- n))))",
                "(f 20000)",
            ),
        ] {
            assert_eq!(value(definitions, call), "done");
        }
    }

    /// How deep a recursion goes before it takes all the stack it can have.
    fn deepest(definition: &str, prepares: bool) -> f64 {
        let (env, host) = (environment(), Host::new(prepares, true));
        let source = format!(
            "(setq deepest 0) {definition} (dotimes (i 5) (condition-case nil (f 1) (error nil)))
             deepest"
        );
        match run_in(&env, &host, &source) {
            Ok(LispExp::Number(depth)) => depth,
            other => panic!("{definition}: {other:?}"),
        }
    }

    #[test]
    fn prepared_closures_recurse_as_deep_as_the_interpreter() {
        let mut short = Vec::new();
        for definition in [
            "(defun f (n) (setq deepest (max n deepest)) (+ 1 (f (1+ n))))",
            "(defun f (n) (setq deepest (max n deepest)) (let ((m (f (1+ n)))) m))",
            "(defun f (n) (setq deepest (max n deepest)) (list (if (> n 0) (car (f (1+ n))))))",
            "(defun f (n) (setq deepest (max n deepest)) (dolist (m '(1)) (f (1+ n))))",
            "(defun f (n) (setq deepest (max n deepest)) (funcall 'f (1+ n)))",
            "(defun f (n) (setq deepest (max n deepest)) (mapcar (lambda (m) (f m)) (list (1+ n))))",
            "(defun f (n) (setq deepest (max n deepest)) (list (condition-case nil (f (1+ n)) (void 1))))",
        ] {
            let (prepared, interpreted) = (deepest(definition, true), deepest(definition, false));
            // About as deep: how much stack a function takes is up to the
            // compiler.
            if prepared < interpreted * 0.75 {
                short.push(format!("{definition}: {prepared}, not {interpreted}"));
            }
        }
        assert!(short.is_empty(), "{short:#?}");
    }

    #[test]
    fn deep_expressions_are_the_same() {
        let deep = |n: usize| format!("{}x{}", "(1+ ".repeat(n), ")".repeat(n));
        // Without optimizations the interpreter stops at about 40.
        let depths: &[usize] = if cfg!(debug_assertions) {
            &[5, 25]
        } else {
            &[60, 150]
        };
        for &depth in depths {
            let answer = value(&format!("(defun f (x) {})", deep(depth)), "(f 1)");
            assert_eq!(answer, (depth + 1).to_string());
        }
    }

    #[test]
    fn fuel_ends_what_does_not_end() {
        for program in [
            "(defun f () (f))",
            "(defun f () (while t))",
            "(defun f () (while t 1 2 3))",
            "(defun f () (dotimes (i 1000000000) i))",
            "(defun f () (while t (condition-case nil (car 1) (error nil))))",
            "(defun f () (condition-case nil (while t) (error (f))))",
            "(defun g () (h)) (defun h () (g)) (defun f () (list (g)))",
        ] {
            let mut host = Host::new(true, true);
            host.fuel = 30_000;
            let source = format!("{program} (f) (f) (f) (f) (f)");
            let prepared = trace(&source, &host, false);
            assert_eq!(prepared, trace(&source, &host.interpreting(), false));
            assert!(prepared.ends_with("[] []\n") || prepared.contains("OutOfFuel"));
            assert_eq!(host.seen.lock().unwrap().spent, host.fuel, "{program}");
        }
        for form in [
            "(while t)",
            "(while t (condition-case nil (car 1) (error nil)))",
            "(let ((i 0)) (while t (setq i (1+ i))))",
            "(dotimes (i 1000000000) i)",
        ] {
            let mut host = Host::new(true, true);
            host.fuel = 30_000;
            assert_eq!(trace(form, &host, false), "Err(OutOfFuel) [] []\n");
            assert_eq!(host.seen.lock().unwrap().spent, host.fuel, "{form}");
        }
    }

    /// Prepared code can find out a few steps later, but nothing comes of them.
    #[test]
    fn with_too_little_fuel_both_spend_it_all_and_fail_alike() {
        for program in [
            "(let ((i 0)) (while (< i 9) (setq i (1+ i))) i)",
            "(dolist (i '(1 2 3 4 5 6)) (list i))",
            "(defun f (n) (let ((l nil)) (dotimes (i n) (push i l)) l)) (f 9)",
            "(defun f (n) (unwind-protect (car n) (dotimes (i n) i) (1+ n))) (f 9)",
            "(defun f (n) (unwind-protect n (dotimes (i n) i) (car n))) (f 9)",
            "(defun f (n) (catch 'k (unwind-protect (throw 'k n) (dotimes (i n) i)))) (f 9)",
            "(defun f (n) (condition-case nil (while t (list n)) (error (list n)))) (f 9)",
        ] {
            let outcomes = |prepares, fuel| {
                let mut host = Host::new(prepares, true);
                host.fuel = fuel;
                let env = environment();
                let mut parser = Parser::new(program);
                let mut outcomes = Vec::new();
                while let Ok(form) = parser.next() {
                    host.seen.lock().unwrap().spent = 0;
                    let value = eval(&form, env.clone(), &host);
                    outcomes.push((format!("{value:?}"), host.seen.lock().unwrap().spent));
                }
                outcomes
            };
            for fuel in 1..150 {
                let interpreted = outcomes(false, fuel);
                assert_eq!(outcomes(true, fuel), interpreted, "{program}: {fuel}");
            }
        }
    }

    /// All the bytes of two texts are paid for at once. When there is too little
    /// for that, what there is remains, for whoever handles the failure.
    #[test]
    fn texts_too_dear_to_compare_leave_the_fuel_there_is() {
        let text = "x".repeat(1000);
        let calls = "(k 'f) (k 'g) (k 'h) ".repeat(6);
        let source = format!(
            "(setq a \"{text}\" b \"{text}\")
             (defun f (a b) (string= a b))
             (defun g (a b) (if (string= a b) 1 2))
             (defun h (a b) (list (string= a (progn b))))
             (defun k (f) (condition-case nil (funcall f a b) (error (list 'dear f))))
             {calls}"
        );
        let mut host = Host::new(true, true);
        host.fuel = 1_500;
        let prepared = trace(&source, &host, true);
        assert_eq!(prepared, trace(&source, &host.interpreting(), true));
        assert_eq!(prepared.matches("Ok((dear ").count(), 18, "{prepared}");
    }

    #[test]
    fn an_interrupt_stops_a_prepared_closure() {
        twins(
            "(defun f (stop) (let ((n 0)) (while (< n 10000) (setq n (1+ n)) \
             (when (and stop (= n 500)) (interrupt))) n))
             (f nil) (f nil) (f nil) (f nil)",
        );
        let host = Host::new(true, true);
        let source = "(defun f (stop) (let ((n 0)) (while (< n 10000) (setq n (1+ n)) \
             (when (and stop (= n 500)) (interrupt))) n))
             (defun last () (interrupt))
             (f nil) (f nil) (f nil) (f nil) (f t) (last) (last) (last) (last)";
        let lines = trace(source, &host, false);
        assert_eq!(lines, trace(source, &host.interpreting(), false));
        assert_eq!(lines.matches("quit").count(), 1, "{lines}");
    }

    #[test]
    fn what_a_fiber_calls_can_suspend() {
        twins(
            "(defun f (n) (dotimes (i n) i) (while (> n 0) (setq n (1- n)) (yield n)) 'end)
             (defun plain (n) (* n 2))
             (setq fb (fiber (f 3) (plain 4)))
             (resume fb) (resume fb) (resume fb) (resume fb) (fiber-done-p fb)
             (plain 1) (plain 1) (plain 1) (plain 1)
             (setq fb (fiber (yield (plain 5)) (plain 6)))
             (resume fb) (resume fb)",
        );
    }

    #[test]
    fn a_closure_in_a_scope_with_functions_calls_those() {
        // The two closures have one text, and `g` is another in each.
        twins(
            "(defun make (n) (let () (defun g () n) (lambda () (g))))
             (setq a (make 1) b (make 2))
             (funcall a) (funcall b) (funcall a) (funcall b) (funcall a) (funcall b)
             (funcall a) (funcall b)",
        );
    }

    #[test]
    fn a_changed_clone_of_a_closure_has_its_own_code() {
        let (env, host) = (environment(), Host::new(true, true));
        run_in(&env, &host, "(defun f (x) (+ x 1)) (f 1) (f 1) (f 1) (f 1)").unwrap();
        let Some(LispExp::Lambda(f)) = env.get_function("f") else {
            panic!("f is a closure");
        };
        let mut other: Lambda<Host> = (*f).clone();
        other.body = vec![Parser::new("(* x 10)").next().unwrap()];
        let other = LispExp::lambda(other);
        for _ in 0..5 {
            let args = [LispExp::number(4.0)];
            let value = call_callable(&other, &args, env.clone(), &host).unwrap();
            assert_eq!(value, LispExp::number(40.0));
        }
    }

    #[test]
    fn code_goes_away_with_its_closure() {
        let (env, host) = (environment(), Host::new(true, true));
        run_in(&env, &host, "(defun f (n) (if (> n 0) (f (1- n)) n)) (f 5)").unwrap();
        assert!(prepared(&env, "f"));
        let Some(LispExp::Lambda(f)) = env.get_function("f") else {
            panic!("f is a closure");
        };
        let old = Arc::downgrade(&f);
        drop(f);
        run_in(&env, &host, "(defun f (n) n) (f 1)").unwrap();
        // It called itself, which keeps nothing alive.
        assert!(old.upgrade().is_none());
    }

    #[test]
    fn values_are_released_at_the_end_of_their_scope() {
        let (env, host) = (environment(), Host::new(true, true));
        let source = "(setq kept (make-vector 3 0))
             (defun f (check) (let ((v kept)) (length v)) (dolist (v (list kept)) v)
               (funcall check))";
        run_in(&env, &host, source).unwrap();
        let kept = env.get_variable("kept").unwrap();
        let LispExp::Vector(kept) = kept else {
            panic!("it is a vector");
        };
        let counted = kept.clone();
        let count = move |_: &[LispExp<Host>], _: Arc<Env<Host>>, _: &Host| {
            Ok(LispExp::number(Arc::strong_count(&counted) as f64))
        };
        let check = LispExp::native(count, None);
        let f = env.get_function("f").unwrap();
        for _ in 0..5 {
            let count =
                call_callable(&f, std::slice::from_ref(&check), env.clone(), &host).unwrap();
            // `kept` here and in Lisp, and the one that the check has.
            assert_eq!(count, LispExp::number(3.0));
        }
        assert!(prepared(&env, "f"));
    }

    /// Scopes that refer to each other by the variables that they keep, or by
    /// what was defined later, are released without recursion too.
    #[test]
    fn a_long_chain_of_scopes_is_released() {
        for wrap in [
            "(defun wrap (k) (let ((r (list (lambda () k)))) (setq r nil) (let ((y 1)) \
             (lambda () (list k y)))))",
            "(defun wrap (k) (let ((r (lambda () v))) (defvar v k) r))",
        ] {
            let (env, host) = (environment(), Host::new(true, true));
            run_in(&env, &host, wrap).unwrap();
            run_in(&env, &host, "(setq c nil)").unwrap();
            run_in(&env, &host, "(dotimes (i 100000) (setq c (wrap c)))").unwrap();
            run_in(&env, &host, "(setq c nil)").unwrap();
            assert!(prepared(&env, "wrap"));
        }
    }
}
