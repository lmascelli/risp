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
            self.seen.lock().unwrap().frames.push(frame.into());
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
        }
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
