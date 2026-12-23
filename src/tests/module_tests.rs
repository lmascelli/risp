//! Modules in C: `module_tests.c` is built with the C compiler of the system
//! and nothing of risp but its header, loaded, and called from Lisp.
#[cfg(test)]
mod tests {
    use crate::module::{HEADER, INIT_SYMBOL, Init, init};
    use crate::{Env, EvalError, LispContext, LispExp, Parser, eval, setup_base_env};
    use std::ffi::{CStr, c_void};
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, Mutex, OnceLock};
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

    /// Where a library built by the tests goes: next to their executable.
    fn library(name: &str) -> PathBuf {
        let tests = std::env::current_exe().expect("the tests have a path");
        let file = format!("risp-{name}-{}", std::process::id());
        tests
            .with_file_name(file)
            .with_extension(std::env::consts::DLL_EXTENSION)
    }

    /// Runs the C compiler, `$CC` or the one the system names, and fails with
    /// what it says when it refuses the source. Returns `false`, having done
    /// nothing, when there is none: only in CI is that a failure.
    fn compile(arguments: &[&str]) -> bool {
        let usual = if cfg!(windows) { "clang" } else { "cc" };
        let compiler = std::env::var("CC").unwrap_or(usual.into());
        let output = match Command::new(&compiler).args(arguments).output() {
            Ok(output) => output,
            Err(why) if std::env::var_os("CI").is_none() => {
                eprintln!("skipped: no C compiler `{compiler}`: {why}");
                return false;
            }
            Err(why) => panic!("no C compiler `{compiler}`: {why}"),
        };
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{compiler} {arguments:?}\n{said}");
        true
    }

    /// Builds `module_tests.c` against the header in the directory INCLUDE,
    /// and loads it. `None` without a C compiler.
    fn build(name: &str, include: &Path, options: &[&str]) -> Option<Init> {
        let source = concat!(env!("CARGO_MANIFEST_DIR"), "/src/tests/module_tests.c");
        let library = library(name);
        let include = format!("-I{}", include.display());
        let output = library.display().to_string();
        let mut arguments = vec!["-std=c99", "-O1", "-Wall", "-Wextra", "-Wpedantic"];
        arguments.extend(["-Werror", "-Wno-unused-parameter", "-shared", &include]);
        if cfg!(unix) {
            arguments.push("-fPIC");
        }
        arguments.extend(options);
        arguments.extend([source, "-o", &output]);
        if !compile(&arguments) {
            return None;
        }
        let symbol = load(&library, INIT_SYMBOL);
        assert!(!symbol.is_null(), "{output} exports no {INIT_SYMBOL:?}");
        // What is loaded no longer needs its file; Windows keeps it anyway.
        let _ = std::fs::remove_file(&library);
        // SAFETY: the header declares what it exports with this type.
        Some(unsafe { std::mem::transmute::<*mut c_void, Init>(symbol) })
    }

    /// The address of SYMBOL in LIBRARY, which is never unloaded, or null.
    #[cfg(unix)]
    fn load(library: &Path, symbol: &CStr) -> *mut c_void {
        use std::ffi::{CString, c_char, c_int};
        use std::os::unix::ffi::OsStrExt;
        unsafe extern "C" {
            fn dlopen(file: *const c_char, flags: c_int) -> *mut c_void;
            fn dlsym(library: *mut c_void, symbol: *const c_char) -> *mut c_void;
        }
        const RTLD_NOW: c_int = 2;
        let file = CString::new(library.as_os_str().as_bytes()).expect("a path");
        // SAFETY: two C strings, and a library whose loading runs nothing.
        unsafe {
            let library = dlopen(file.as_ptr(), RTLD_NOW);
            assert!(!library.is_null(), "{file:?} is loaded");
            dlsym(library, symbol.as_ptr())
        }
    }

    /// The address of SYMBOL in LIBRARY, which is never unloaded, or null.
    #[cfg(windows)]
    fn load(library: &Path, symbol: &CStr) -> *mut c_void {
        use std::ffi::c_char;
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn LoadLibraryW(file: *const u16) -> *mut c_void;
            fn GetProcAddress(library: *mut c_void, symbol: *const c_char) -> *mut c_void;
        }
        let file: Vec<u16> = library.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: two strings with a NUL, and a library whose loading runs nothing.
        unsafe {
            let handle = LoadLibraryW(file.as_ptr());
            assert!(!handle.is_null(), "{} is loaded", library.display());
            GetProcAddress(handle, symbol.as_ptr())
        }
    }

    /// The directory of the header the crate carries.
    fn include() -> &'static Path {
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/include"))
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
        /// compiler. The library is one for all the tests of the process.
        fn with_module() -> Option<Self> {
            static MODULE: OnceLock<Option<Init>> = OnceLock::new();
            let module = (*MODULE.get_or_init(|| build("module", include(), &[])))?;
            let lisp = Self::new();
            lisp.load(module).expect("the module loads");
            Some(lisp)
        }

        fn load(&self, module: Init) -> Result<(), EvalError<Host>> {
            // SAFETY: `build` made it, and `load` never unloads it.
            unsafe { init(module, self.env.clone(), &self.host) }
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
            match self.run(source) {
                Err(EvalError::RuntimeMessage(message)) => message,
                other => panic!("{source}: {other:?}"),
            }
        }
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
        lisp.value("(setq a (c-make-finalized) b a) (setq a nil)");
        assert_eq!(lisp.value("(c-count-finalized)"), "0");
        lisp.value("(setq b nil)");
        assert_eq!(lisp.value("(c-count-finalized)"), "1");
        // And at once when the function could not be made.
        assert!(lisp.failure("(c-make-refused)").contains("NULL"));
        assert_eq!(lisp.value("(c-count-finalized)"), "101");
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
    fn an_error_while_loading_is_the_error_of_the_load() {
        let Some(module) = build("fails", include(), &["-DFAILS_TO_LOAD"]) else {
            return;
        };
        let lisp = Lisp::new();
        let failed = format!("{:?}", lisp.load(module));
        assert!(failed.contains("no dictionary"), "{failed}");
        assert_eq!(lisp.value("(functionp 'c-add)"), "nil");
    }

    #[test]
    fn a_module_built_for_a_newer_risp_is_refused() {
        // The header as it will be when the table has one function more.
        let newer = HEADER.replace("} risp_api;", "    void (*later)(void);\n} risp_api;");
        assert_ne!(newer, HEADER);
        let include = library("newer-include").with_extension("");
        std::fs::create_dir_all(&include).expect("a directory");
        std::fs::write(include.join("risp_module.h"), newer).expect("a header");
        let module = build("newer", &include, &[]);
        std::fs::remove_dir_all(&include).expect("it is removed");
        let Some(module) = module else {
            return;
        };
        let lisp = Lisp::new();
        let failed = format!("{:?}", lisp.load(module));
        assert!(failed.contains("newer version of risp"), "{failed}");
        assert_eq!(lisp.value("(functionp 'c-add)"), "nil");
    }
}
