//! Modules in C: `module_tests.c` is built with the C compiler of the system
//! and nothing of risp but its header, loaded, called from Lisp, and unloaded.
#[cfg(test)]
mod tests {
    use crate::module::{HEADER, INIT_SYMBOL, Init, Module, init, install};
    use crate::tests::c_compiler::{Built, build, symbol};
    use crate::{Env, EvalError, LispContext, LispExp, Parser, eval, setup_base_env};
    use std::ffi::{CStr, c_int, c_void};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    /// A host with a budget of fuel, and a log.
    #[derive(Clone, Debug)]
    struct Host(Arc<(AtomicU32, Mutex<Vec<String>>)>);

    impl PartialEq for Host {
        fn eq(&self, other: &Self) -> bool {
            Arc::ptr_eq(&self.0, &other.0)
        }
    }

    impl LispContext for Host {
        fn consume_fuel(&self, amount: u32) -> Result<(), EvalError<Self>> {
            let left = self.0.0.load(Ordering::Relaxed);
            let rest = left.checked_sub(amount).ok_or(EvalError::OutOfFuel)?;
            self.0.0.store(rest, Ordering::Relaxed);
            Ok(())
        }

        fn log_diagnostic(&self, message: &str) {
            self.0.1.lock().unwrap().push(message.to_string());
        }
    }

    const SOURCE: &str = include_str!("module_tests.c");

    /// `module_tests.c`, built with OPTIONS into the library of a module that
    /// is called `c-module`. `None` without a C compiler.
    fn module(options: &[&str]) -> Option<Built> {
        build("c-module", SOURCE, HEADER, options)
    }

    struct Lisp {
        env: Arc<Env<Host>>,
        host: Host,
    }

    impl Lisp {
        fn new() -> Self {
            let env = Env::new_root();
            setup_base_env(env.clone());
            let host = Host(Arc::new((AtomicU32::new(1_000_000), Mutex::default())));
            Self { env, host }
        }

        /// An interpreter with the module loaded, or `None` without a C
        /// compiler.
        fn with_module() -> Option<Self> {
            let lisp = Self::new();
            lisp.load(&module(&[])?.path()).expect("the module loads");
            Some(lisp)
        }

        fn load(&self, library: &Path) -> Result<Module<Host>, EvalError<Host>> {
            // SAFETY: `build` made it with the header.
            unsafe { Module::load(library, &self.env, &self.host) }
        }

        fn unload(&self, module: &Module<Host>) -> Result<(), EvalError<Host>> {
            module.unload(&self.env, &self.host)
        }

        /// Lets Lisp load the modules in DIRECTORIES.
        fn install(&self, directories: &[&Path]) {
            let directories: Vec<PathBuf> = directories.iter().map(PathBuf::from).collect();
            // SAFETY: only the tests write there, with `build`.
            unsafe { install(&self.env, move |_, _| directories.clone()) }
        }

        fn run(&self, source: &str) -> Result<LispExp<Host>, EvalError<Host>> {
            let form = Parser::new(&format!("(progn {source})"))
                .next()
                .expect("the source reads");
            eval(&form, self.env.clone(), &self.host)
        }

        /// What SOURCE evaluates to, as Lisp prints it.
        fn value(&self, source: &str) -> String {
            match self.run(source) {
                Ok(value) => format!("{value:?}"),
                Err(why) => panic!("{source}: {why:?}"),
            }
        }

        /// The message of the error that SOURCE ends with.
        fn failure(&self, source: &str) -> String {
            message(self.run(source))
        }
    }

    /// The message of the error that RESULT is.
    fn message<R>(result: Result<R, EvalError<Host>>) -> String {
        match result {
            Err(EvalError::RuntimeMessage(message)) => message,
            Err(other) => panic!("{other:?}"),
            Ok(_) => panic!("it went well"),
        }
    }

    /// Calls the function NAME of LIBRARY, which risp knows nothing of.
    fn call_directly(library: &Path, name: &CStr) -> c_int {
        let function = symbol(library, name);
        assert!(!function.is_null(), "{name:?} is exported");
        type Function = unsafe extern "C" fn() -> c_int;
        // SAFETY: `module_tests.c` declares so those that the tests call.
        let function = unsafe { std::mem::transmute::<*mut c_void, Function>(function) };
        // SAFETY: as above.
        unsafe { function() }
    }

    #[test]
    fn a_function_of_a_module_is_a_lisp_function() {
        let Some(lisp) = Lisp::with_module() else {
            return;
        };
        assert_eq!(lisp.value("(c-add 40 2)"), "42");
        assert_eq!(
            lisp.value("(mapcar (lambda (n) (c-add n 1)) '(1 2))"),
            "(2 3)"
        );
        assert_eq!(lisp.value("(apply 'c-add '(1 2))"), "3");
        assert_eq!(
            lisp.value("(function-doc 'c-add)"),
            "\"(c-add A B): Return A plus B.\""
        );
        assert_eq!(lisp.value("(function-arglist 'c-add)"), "(\"A\" \"B\")");
        assert_eq!(
            lisp.run("(c-add 1)"),
            Err(EvalError::WrongNumberOfArguments {
                expected: 2,
                got: 1
            })
        );
    }

    #[test]
    fn numbers_cross_exactly_or_not_at_all() {
        let Some(lisp) = Lisp::with_module() else {
            return;
        };
        assert_eq!(
            lisp.value("(c-add -9007199254740992 1)"),
            "-9007199254740991"
        );
        assert_eq!(lisp.value("(c-half 5)"), "2.5");
        assert!(lisp.failure("(c-huge)").contains("9223372036854775807"));
        assert!(lisp.failure("(c-add 1e300 1)").contains("int64_t"));
        assert_eq!(
            lisp.value("(condition-case e (c-add 1.5 1) (wrong-type-argument (cdr e)))"),
            "(integerp 1.5)"
        );
        assert_eq!(
            lisp.value("(condition-case e (c-half \"x\") (wrong-type-argument (cdr e)))"),
            "(\"Number\" \"x\")"
        );
    }

    #[test]
    fn a_string_reaches_c_whole_and_ended_by_a_nul() {
        let Some(lisp) = Lisp::with_module() else {
            return;
        };
        assert_eq!(lisp.value("(c-bytes \"perché\")"), "(7 7)");
        assert_eq!(lisp.value("(c-bytes \"\")"), "(0 0)");
        assert_eq!(lisp.value("(c-bytes (c-with-nul))"), "(1 3)");
        assert_eq!(
            lisp.value("(equal (c-copy (c-with-nul)) (c-with-nul))"),
            "t"
        );
        assert!(lisp.failure("(c-latin1)").contains("not UTF-8"));
        // C that asks for no length does not take a part for the whole.
        assert_eq!(lisp.value("(c-unmeasured \"perché\")"), "7");
        let cut = lisp.failure("(c-unmeasured (c-with-nul))");
        assert!(cut.contains("needs its length"), "{cut}");
    }

    #[test]
    fn nil_is_null_in_c() {
        let Some(lisp) = Lisp::with_module() else {
            return;
        };
        assert_eq!(lisp.value("(c-nothing 1 2 3)"), "nil");
        assert_eq!(lisp.value("(list (c-truth nil) (c-truth 0))"), "(0 1)");
        assert_eq!(lisp.value("(c-truth (c-symbol \"nil\"))"), "0");
        assert_eq!(lisp.value("(eq (c-symbol \"t\") t)"), "t");
    }

    #[test]
    fn lisp_exits_go_through_c() {
        let Some(lisp) = Lisp::with_module() else {
            return;
        };
        assert_eq!(
            lisp.value("(catch 'out (c-call (lambda () (throw 'out 42))) 1)"),
            "42"
        );
        assert_eq!(
            lisp.value("(condition-case e (c-call 'signal 'mine '(1 2)) (mine (cdr e)))"),
            "(1 2)"
        );
        assert_eq!(
            lisp.value("(c-call (lambda (n) (c-call 'c-add n 2)) 40)"),
            "42"
        );
        assert_eq!(
            lisp.value("(condition-case e (c-fail) (error (cdr e)))"),
            "(\"100% of C\")"
        );
        assert_eq!(
            lisp.run("(c-call (lambda () (yield 1) 2))"),
            Err(EvalError::YieldNotAllowed)
        );
    }

    #[test]
    fn nothing_runs_after_an_exit_that_c_did_not_look_at() {
        let Some(lisp) = Lisp::with_module() else {
            return;
        };
        let source = "(setq ran nil)
                      (list (condition-case nil
                                (c-call-both (lambda () (car 1)) (lambda () (setq ran t)))
                              (error 'failed))
                            ran
                            (c-call-both (lambda () 1) (lambda () (setq ran t)))
                            ran)";
        assert_eq!(lisp.value(source), "(failed nil done t)");
    }

    #[test]
    fn a_value_is_good_only_in_its_call() {
        let Some(lisp) = Lisp::with_module() else {
            return;
        };
        assert_eq!(lisp.value("(c-keep 'one (lambda () nil))"), "one");
        assert!(
            lisp.failure("(c-use-kept 'two)")
                .contains("outside the call")
        );
        // Nor in a call made before its own ends.
        let source = "(c-keep 'one (lambda () (c-use-kept 'two)))";
        assert!(lisp.failure(source).contains("outside the call"));
        // What is to last is left to Lisp.
        lisp.value("(c-remember (list 1 \"two\"))");
        assert_eq!(lisp.value("(c-recall)"), "(1 \"two\")");
    }

    #[test]
    fn a_function_that_calls_itself_ends_with_an_error() {
        let Some(lisp) = Lisp::with_module() else {
            return;
        };
        assert_eq!(lisp.run("(c-itself)"), Err(EvalError::EvalDepthExceeded));
        assert_eq!(
            lisp.run("(defun down () (c-call 'down) nil) (down)"),
            Err(EvalError::EvalDepthExceeded)
        );
        assert_eq!(lisp.value("(c-add 1 2)"), "3");
    }

    #[test]
    fn c_pays_for_its_work_and_stops_when_it_cannot() {
        let Some(lisp) = Lisp::with_module() else {
            return;
        };
        let left = || lisp.host.0.0.load(Ordering::Relaxed);
        let before = left();
        assert_eq!(lisp.value("(c-pay 0)"), "0");
        let free = before - left();
        assert_eq!(lisp.value("(c-pay 5000)"), "0");
        assert_eq!(before - left(), 2 * free + 5000);
        // A text costs by its length, once for each copy of it.
        let cost = |bytes: usize| {
            let text = LispExp::string("a".repeat(bytes));
            lisp.env.set_variable("text".into(), text);
            let before = left();
            lisp.value("(c-copy text)");
            before - left()
        };
        assert_eq!(cost(16_000) - cost(0), 2 * 1000);
        assert_eq!(lisp.run("(c-compute)"), Err(EvalError::OutOfFuel));
        assert_eq!(left(), 0);
    }

    #[test]
    fn a_panic_of_the_host_does_not_unwind_through_c() {
        let Some(lisp) = Lisp::with_module() else {
            return;
        };
        let panics = LispExp::native(|_, _, _| panic!("on purpose"), None);
        lisp.env.set_function("panics".into(), panics);
        assert!(lisp.failure("(c-call 'panics)").contains("panicked"));
        assert_eq!(lisp.value("(c-add 1 2)"), "3");
    }

    #[test]
    fn a_function_keeps_its_data_as_long_as_it_lives() {
        let Some(lisp) = Lisp::with_module() else {
            return;
        };
        let source = "(setq a (c-make-counter) b (c-make-counter))
                      (list (funcall a) (funcall a) (funcall b) (funcall a))";
        assert_eq!(lisp.value(source), "(1 2 1 3)");
        // Finalized when the last name of it goes, and not before.
        lisp.value("(setq a (c-make-finalized 1) b a) (setq a nil)");
        assert_eq!(lisp.value("(c-finalized)"), "0");
        lisp.value("(setq b nil)");
        assert_eq!(lisp.value("(c-finalized)"), "1");
        // And at once when the function could not be made.
        assert!(lisp.failure("(c-make-refused 2)").contains("NULL"));
        assert_eq!(lisp.value("(c-finalized)"), "12");
    }

    #[test]
    fn a_function_stays_on_the_thread_that_loaded_it_unless_it_says() {
        let Some(lisp) = Lisp::with_module() else {
            return;
        };
        let log = || lisp.host.0.1.lock().unwrap().clone();
        lisp.value("(setq sum (make-atom nil))");
        lisp.value("(spawn (lambda () (reset sum (c-add-anywhere 40 2)) (c-add 1 2)))");
        let start = Instant::now();
        while log().is_empty() && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(lisp.value("(deref sum)"), "42");
        let [refused] = &log()[..] else {
            panic!("one error, not {:?}", log());
        };
        assert!(refused.contains("(c-add A B) runs only on"), "{refused}");
    }

    #[test]
    fn a_kept_risp_env_is_that_of_the_call_that_runs_or_of_none() {
        let Some(built) = module(&[]) else {
            return;
        };
        let lisp = Lisp::new();
        lisp.load(&built.path()).expect("the module loads");
        lisp.value("(c-keep-env)");
        assert_eq!(
            lisp.value("(c-use-kept-env)"),
            "\"of the call that is running\""
        );
        // Out of any call, on this thread and on one that risp did not start.
        let refused = || call_directly(&built.path(), c"c_is_refused");
        assert_eq!(refused(), 1);
        let elsewhere = std::thread::scope(|threads| threads.spawn(refused).join());
        assert_eq!(elsewhere.expect("the thread ends"), 1);
        // Nor in a finalizer, though it runs in the middle of a call.
        lisp.value("(setq a (c-make-finalized-with-risp))");
        lisp.value("(c-call (lambda () (setq a nil)))");
        assert_eq!(lisp.value("(c-was-refused-in-finalizer)"), "1");
    }

    #[test]
    fn a_load_that_fails_leaves_nothing() {
        let Some(built) = module(&["-DFAILS_TO_LOAD"]) else {
            return;
        };
        let lisp = Lisp::new();
        // Twice, for the library was not kept as one that is loaded.
        for _ in 0..2 {
            let failed = format!("{:?}", lisp.load(&built.path()).err());
            assert!(failed.contains("no dictionary"), "{failed}");
            assert_eq!(lisp.value("(functionp 'c-early)"), "nil");
            assert_eq!(lisp.value("(functionp 'c-add)"), "nil");
        }
        // The data of its function was finalized: to see it, the library is
        // kept open here, with its variables, through one load more.
        assert_eq!(call_directly(&built.path(), c"c_finalized"), 0);
        assert!(lisp.load(&built.path()).is_err());
        assert_eq!(call_directly(&built.path(), c"c_finalized"), 7);
        // What closes a module that was loaded did not run.
        assert_eq!(lisp.value("(boundp 'finalized-before-closing)"), "nil");
    }

    #[test]
    fn a_module_built_for_a_newer_risp_is_refused() {
        // The header as it will be when the table has one function more.
        let newer = HEADER.replace("} risp_api;", "    void (*later)(void);\n} risp_api;");
        assert_ne!(newer, HEADER);
        let Some(built) = build("newer", SOURCE, &newer, &[]) else {
            return;
        };
        let lisp = Lisp::new();
        let failed = message(lisp.load(&built.path()));
        assert!(failed.contains("newer version of risp"), "{failed}");
        assert_eq!(lisp.value("(functionp 'c-add)"), "nil");
    }

    #[test]
    fn what_is_no_module_is_refused() {
        let lisp = Lisp::new();
        let missing = message(lisp.load(Path::new("no-such-library.so")));
        assert!(missing.contains("no-such-library.so"), "{missing}");
        let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
        let text = message(lisp.load(Path::new(manifest)));
        assert!(text.contains("Cargo.toml"), "{text}");
        // A library, but one that exports no function for risp.
        let Some(built) = module(&["-Drisp_module_init=other"]) else {
            return;
        };
        let other = message(lisp.load(&built.path()));
        assert!(other.contains("RISP_MODULE is missing"), "{other}");
    }

    #[test]
    fn a_module_cannot_take_the_name_of_a_function() {
        let Some(built) = module(&[]) else {
            return;
        };
        let lisp = Lisp::new();
        lisp.value("(defun c-half (n) 'mine) (defmacro c-add (a b) ''mine)");
        let failed = message(lisp.load(&built.path()));
        assert!(failed.contains("would replace c-add, c-half"), "{failed}");
        assert_eq!(lisp.value("(list (c-half 4) (c-add 1 2))"), "(mine mine)");
        assert_eq!(lisp.value("(functionp 'c-huge)"), "nil");
        // It had started: so it was closed.
        assert_eq!(lisp.value("finalized-before-closing"), "0");
    }

    #[test]
    fn an_unloaded_module_is_gone_and_can_be_loaded_again() {
        let Some(built) = module(&[]) else {
            return;
        };
        let lisp = Lisp::new();
        let module = lisp.load(&built.path()).expect("the module loads");
        let names = lisp.env.function_names();
        lisp.value("(defun c-half (n) 'mine)");
        lisp.value("(setq a (c-make-finalized 1) b (c-make-finalized 2) c (c-make-finalized 3))");
        lisp.value("(setq b nil)");
        lisp.unload(&module).expect("the module unloads");
        assert!(!module.is_loaded());
        // Its names are free, but for the one that has another function.
        assert!(matches!(
            lisp.run("(c-add 1 2)"),
            Err(EvalError::UndefinedFunction(_))
        ));
        assert_eq!(lisp.value("(c-half 4)"), "mine");
        let left = lisp.env.function_names();
        assert!(
            left.iter()
                .all(|name| name == "c-half" || !name.starts_with("c-"))
        );
        // Every data was finalized once, the last made first, and then the
        // module was closed.
        assert_eq!(lisp.value("finalized-before-closing"), "231");
        // A function that Lisp still has does not go where the library was,
        // and to forget it finalizes nothing.
        assert!(
            lisp.failure("(funcall a)")
                .contains("(finalized) was unloaded")
        );
        lisp.value("(setq a nil c nil)");
        let again = message(lisp.unload(&module));
        assert!(again.contains("unloaded already"), "{again}");
        // Another copy of the same library, as after building it again.
        lisp.value("(defalias 'mine 'c-half)");
        let taken = message(lisp.load(&built.path()));
        assert!(taken.contains("would replace c-half"), "{taken}");
        let lisp = Lisp::new();
        lisp.load(&built.path()).expect("the module loads again");
        assert_eq!(lisp.env.function_names(), names);
        assert_eq!(lisp.value("(list (c-add 1 2) (c-finalized))"), "(3 0)");
    }

    #[test]
    fn a_module_takes_with_it_what_it_defined_in_lisp() {
        let Some(built) = module(&["-DDEFINES_IN_LISP"]) else {
            return;
        };
        let lisp = Lisp::new();
        let names = || (lisp.env.function_names(), lisp.env.macro_names());
        let before = names();
        for _ in 0..2 {
            let module = lisp.load(&built.path()).expect("the module loads");
            assert_eq!(
                lisp.value("(list (c-lisp 1) (c-inner 4) (c-plus 1 2) (c-try (car 1)))"),
                "(2 8 3 nil)"
            );
            assert_eq!(lisp.value("(c-twice (setq c-option (1+ c-option)))"), "5");
            lisp.unload(&module).expect("the module unloads");
            assert_eq!(names(), before);
            // The variables are the user's.
            assert_eq!(lisp.value("(prog1 c-option (setq c-option 3))"), "5");
        }
        // As is a name that has another definition by then.
        let module = lisp.load(&built.path()).expect("the module loads");
        lisp.value("(defalias 'c-plus '+) (defalias 'mine 'c-plus)");
        lisp.unload(&module).expect("the module unloads");
        assert_eq!(lisp.value("(list (c-plus 1 2) (mine 3 4))"), "(3 7)");
    }

    #[test]
    fn a_module_is_not_unloaded_while_it_runs() {
        let Some(built) = module(&[]) else {
            return;
        };
        let lisp = Lisp::new();
        let module = Arc::new(lisp.load(&built.path()).expect("the module loads"));
        // By a function that it called itself.
        let unloading = {
            let module = module.clone();
            move |_: &[LispExp<Host>], env: Arc<Env<Host>>, host: &Host| {
                module.unload(&env, host).map(|()| LispExp::t())
            }
        };
        let env = &lisp.env;
        env.set_function("unload".into(), LispExp::native(unloading, None));
        let failed = lisp.failure("(c-call 'unload)");
        assert!(
            failed.contains("while one of its functions is running"),
            "{failed}"
        );
        // While another thread is in it, where its end is waited for.
        let (enter, entered) = std::sync::mpsc::channel();
        let (leave, left) = std::sync::mpsc::channel::<()>();
        let left = Mutex::new(left);
        let stay = move |_: &[LispExp<Host>], _: Arc<Env<Host>>, _: &Host| {
            enter.send(()).expect("the test waits for it");
            let _ = left.lock().unwrap().recv();
            Ok(LispExp::nil())
        };
        env.set_function("stay".into(), LispExp::native(stay, None));
        lisp.value("(setq out (make-atom nil))");
        lisp.value("(spawn (lambda () (c-call-anywhere 'stay) (reset out t)))");
        entered.recv().expect("the thread gets there");
        assert!(lisp.failure("(unload)").contains("is running"));
        assert!(module.is_loaded());
        assert_eq!(lisp.value("(c-add 1 2)"), "3");
        leave.send(()).expect("the thread is still there");
        let start = Instant::now();
        while lisp.value("(deref out)") == "nil" && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(lisp.value("(unload)"), "t");
        assert!(!module.is_loaded());
    }

    #[test]
    fn a_module_is_unloaded_by_the_thread_that_loaded_it() {
        let Some(built) = module(&[]) else {
            return;
        };
        let lisp = Lisp::new();
        let module = lisp.load(&built.path()).expect("the module loads");
        let elsewhere = std::thread::scope(|threads| {
            let unloading = threads.spawn(|| message(lisp.unload(&module)));
            unloading.join().expect("the thread ends")
        });
        assert!(elsewhere.contains("only by the thread that loaded it"));
        assert_eq!(lisp.value("(c-add 1 2)"), "3");
        lisp.unload(&module).expect("the module unloads");
    }

    #[test]
    fn a_module_that_fails_to_close_is_gone_but_its_library_stays() {
        let Some(built) = module(&["-DFAILS_TO_CLOSE"]) else {
            return;
        };
        let lisp = Lisp::new();
        let module = lisp.load(&built.path()).expect("the module loads");
        lisp.value("(setq a (c-make-finalized 1))");
        // It tries to make a function, which nobody could free.
        let failed = message(lisp.unload(&module));
        assert!(failed.contains("cannot make a function"), "{failed}");
        assert!(!module.is_loaded());
        assert_eq!(lisp.value("(functionp 'c-add)"), "nil");
        assert_eq!(call_directly(&built.path(), c"c_finalized"), 19);
        // So it cannot come back as it was left.
        let failed = message(lisp.load(&built.path()));
        assert!(failed.contains("loaded already"), "{failed}");
    }

    #[test]
    fn a_library_is_loaded_once_in_the_process() {
        let Some(built) = module(&[]) else {
            return;
        };
        let (one, other) = (Lisp::new(), Lisp::new());
        let module = one.load(&built.path()).expect("the module loads");
        let failed = message(other.load(&built.path()));
        assert!(failed.contains("loaded already"), "{failed}");
        assert_eq!(other.value("(functionp 'c-add)"), "nil");
        assert_eq!(one.value("(c-add 1 2)"), "3");
        one.unload(&module).expect("the module unloads");
        other.load(&built.path()).expect("the module loads");
        assert_eq!(other.value("(c-add 1 2)"), "3");
    }

    #[test]
    fn a_module_that_the_host_is_linked_with_is_only_initialized() {
        let Some(built) = module(&[]) else {
            return;
        };
        let start = symbol(&built.path(), INIT_SYMBOL);
        assert!(!start.is_null(), "it exports {INIT_SYMBOL:?}");
        // SAFETY: the header declares what it exports with this type.
        let start = unsafe { std::mem::transmute::<*mut c_void, Init>(start) };
        let lisp = Lisp::new();
        // SAFETY: `symbol` never closes the library.
        let again = || unsafe { init(start, lisp.env.clone(), &lisp.host) };
        again().expect("the module starts");
        assert_eq!(lisp.value("(c-add 1 2)"), "3");
        assert!(message(again()).contains("the module would replace c-add, "));
        assert_eq!(lisp.value("(c-add 1 2)"), "3");
    }

    #[test]
    fn lisp_loads_and_unloads_the_modules_of_the_hosts_directories() {
        let Some(built) = module(&[]) else {
            return;
        };
        let lisp = Lisp::new();
        assert_eq!(lisp.value("(functionp 'module-load)"), "nil");
        lisp.install(&[&built.directory.join("missing"), &built.directory]);
        assert_eq!(lisp.value("(module-list)"), "nil");
        assert_eq!(lisp.value("(module-unload \"c-module\")"), "nil");
        assert_eq!(lisp.value("(module-load \"c-module\")"), "t");
        assert_eq!(lisp.value("(module-load \"c-module\")"), "nil");
        assert_eq!(lisp.value("(module-list)"), "(\"c-module\")");
        // A function calls for its own end, and does not have it.
        let failed = lisp.failure("(c-call 'module-unload \"c-module\")");
        assert!(failed.contains("is running"), "{failed}");
        assert_eq!(lisp.value("(module-list)"), "(\"c-module\")");
        assert_eq!(lisp.value("(module-unload \"c-module\")"), "t");
        assert_eq!(
            lisp.value("(list (module-list) (functionp 'c-add))"),
            "(nil nil)"
        );
        // Loaded inside a function, it is defined where the modules are.
        assert_eq!(
            lisp.value("(let ((n 40)) (module-load \"c-module\") (c-add n 2))"),
            "42"
        );
        assert_eq!(lisp.value("(c-add 1 2)"), "3");
        // No other thread, for the functions would be its own.
        lisp.value("(spawn (lambda () (module-unload \"c-module\")))");
        let log = || lisp.host.0.1.lock().unwrap().join("\n");
        let start = Instant::now();
        while log().is_empty() && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            log().contains("only by the thread of the host"),
            "{}",
            log()
        );
        lisp.value("(mapc 'module-unload (module-list))");
        assert_eq!(lisp.value("(module-list)"), "nil");
    }

    #[test]
    fn lisp_loads_nothing_from_elsewhere() {
        let Some(built) = module(&[]) else {
            return;
        };
        let lisp = Lisp::new();
        lisp.install(&[&built.directory.join("inner")]);
        let missing = lisp.failure("(module-load \"c-module\")");
        assert!(
            missing.contains("there is no c-module.") && missing.contains("inner"),
            "{missing}"
        );
        std::fs::create_dir(built.directory.join("inner")).expect("a directory");
        let absolute = built.directory.join("c-module");
        let paths = [
            "",
            ".",
            "..",
            "../c-module",
            "..\\c-module",
            "c-module ",
            "c.module",
        ];
        for path in paths.into_iter().map(Path::new).chain([&*absolute]) {
            let refused = lisp.failure(&format!("(module-load {path:?})"));
            assert!(
                refused.contains("cannot be the name"),
                "{path:?}: {refused}"
            );
        }
        assert!(matches!(
            lisp.run("(module-load 'c-module)"),
            Err(EvalError::WrongArgumentType { .. })
        ));
        // A host that has no directory for it, and one that would find it where
        // the program happens to run.
        lisp.install(&[]);
        let refused = lisp.failure("(module-load \"c-module\")");
        assert!(
            refused.contains("c-module is not allowed here"),
            "{refused}"
        );
        lisp.install(&[&built.directory, Path::new("modules")]);
        let refused = lisp.failure("(module-load \"c-module\")");
        assert!(
            refused.contains("modules is not an absolute path"),
            "{refused}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_library_that_anybody_can_write_is_refused() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let Some(built) = module(&[]) else {
            return;
        };
        let lisp = Lisp::new();
        let outer = built.directory.join("outer");
        let inner = outer.join("inner");
        std::fs::create_dir_all(&inner).expect("the directories");
        let link = inner.join("a-link.so");
        symlink(built.path(), &link).expect("a link");
        let allow = |place: &Path, mode| {
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(place, mode).expect("it is the test's");
        };
        let refused_for = |place: &Path| {
            let refused = message(lisp.load(&link));
            let name = place.file_name().expect("a name").display();
            let why = format!("/{name} can be written by anybody");
            assert!(refused.ends_with(&why), "{refused}");
        };
        let places = [&built.path(), &built.directory, &outer, &inner];
        for place in places {
            allow(place, 0o755);
        }
        for place in places {
            allow(place, 0o777);
            refused_for(place);
            allow(place, 0o755);
        }
        // As /tmp: nobody can put another directory in the place of `inner`,
        // but in `inner` itself anybody could have put the library.
        allow(&inner, 0o1777);
        refused_for(&inner);
        allow(&inner, 0o755);
        allow(&outer, 0o1777);
        lisp.load(&link).expect("the module loads");
    }

    #[test]
    fn the_functions_for_modules_are_documented_as_the_base_ones_are() {
        let lisp = Lisp::new();
        let base = lisp.env.function_names();
        lisp.install(&[]);
        let mut names = lisp.env.function_names();
        names.retain(|name| !base.contains(name));
        assert_eq!(names, ["module-list", "module-load", "module-unload"]);
        for (name, arguments) in names.iter().zip([0, 1, 1]) {
            let doc = lisp.value(&format!("(function-doc '{name})"));
            assert!(doc.starts_with(&format!("\"({name}")), "{doc}");
            let documented = lisp.value(&format!("(length (function-arglist '{name}))"));
            assert_eq!(documented, arguments.to_string(), "{name}");
            for wrong in (0..3).filter(|&count| count != arguments) {
                let called = lisp.run(&format!("({name}{})", " nil".repeat(wrong)));
                assert!(
                    matches!(called, Err(EvalError::WrongNumberOfArguments { .. })),
                    "{name} with {wrong}"
                );
            }
        }
    }
}
