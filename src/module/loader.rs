//! Loading a module and unloading it, from Rust and from Lisp.
use super::{CEnv, INIT_SYMBOL, Init, NIL, enter_c, refused, start, would_replace};
use super::{library::Library, loaded::Loaded};
use crate::environment::Name;
use crate::native::expect_string;
use crate::{Env, EvalError, LispContext, LispExp, exact_arity};
use std::env::consts::DLL_SUFFIX;
use std::ffi::{CStr, c_void};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread::{self, ThreadId};

/// What a module may export to be told that it is unloaded.
const CLOSE_SYMBOL: &CStr = c"risp_module_close";

/// The type of the function that a module exports as [`CLOSE_SYMBOL`].
type Close = unsafe extern "C" fn(*mut CEnv);

/// A module that was loaded from its library, until [`Self::unload`].
///
/// To drop it unloads nothing: its functions, and the library, stay as long as
/// the process.
pub struct Module<T: LispContext> {
    path: PathBuf,
    library: Library,
    loaded: Arc<Loaded<T>>,
    close: Option<Close>,
    /// The scope its first function ran in: what is defined in Lisp by a
    /// module is a closure over it.
    scope: Weak<Env<T>>,
    /// The names that it gave then to what is not its own, or not a function
    /// but the symbol of one.
    aliases: Vec<(Name, LispExp<T>)>,
    owner: ThreadId,
}

impl<T: LispContext> Module<T> {
    /// Load the module in the library `path`, and define its functions where a
    /// `defun` evaluated in `env` would.
    ///
    /// The functions run only on the calling thread, unless the module says
    /// otherwise of one, and only that thread can unload it.
    ///
    /// # Errors
    ///
    /// Returns the exit that the module left pending, or a
    /// [`EvalError::RuntimeMessage`] that says what is wrong:
    ///
    /// - the system cannot open the library, or it exports no
    ///   [`INIT_SYMBOL`];
    /// - on Unix, every user can write the file, or a directory that leads to
    ///   it;
    /// - the library is loaded already, here or in another interpreter of the
    ///   process: they would share its variables;
    /// - it was built for a newer Risp, whose table has functions that this
    ///   one lacks;
    /// - it defines a function with the name of one that `env` has, or of a
    ///   macro.
    ///
    /// Then nothing is defined, and the library is closed.
    ///
    /// # Safety
    ///
    /// `path` must be a library written with a version of
    /// [`HEADER`](super::HEADER), that keeps to the rules it gives.
    pub unsafe fn load(path: &Path, env: &Arc<Env<T>>, ctx: &T) -> Result<Self, EvalError<T>> {
        // SAFETY: the caller vouches for the library.
        let library = unsafe { Library::open(path) }.map_err(|why| refused(&why))?;
        let init = library.symbol(INIT_SYMBOL);
        let close = library.symbol(CLOSE_SYMBOL);
        let scope = Env::new_child(env);
        let mut module = Self {
            path: path.into(),
            library,
            loaded: Loaded::new(),
            // SAFETY: the header declares it so, and null is `None`.
            close: unsafe { std::mem::transmute::<*mut c_void, Option<Close>>(close) },
            scope: Arc::downgrade(&scope),
            aliases: Vec::new(),
            owner: thread::current().id(),
        };
        // SAFETY: as above.
        let init = unsafe { std::mem::transmute::<*mut c_void, Option<Init>>(init) };
        let started = match init {
            // SAFETY: the function of this library, which `detach` alone closes.
            Some(init) => unsafe { start(&module.name(), init, &module.loaded, &scope, ctx) },
            None => Err(module.refuses("is no module: RISP_MODULE is missing")),
        };
        if let Err(why) = started {
            // What else it did before it failed, it has undone itself.
            let _ = module.detach(env, || Ok(()));
            return Err(why);
        }
        let mut defined = scope.publish(env).map_err(|names| {
            let _ = module.unload(env, ctx);
            would_replace(&module.name(), &names)
        })?;
        let own = module.own();
        defined.retain(|(_, definition)| !own(definition));
        drop(own);
        module.aliases = defined;
        Ok(module)
    }

    /// Take the module out of `env`, the environment it was loaded in, and
    /// close its library.
    ///
    /// Its functions lose their names, except where another definition has
    /// taken them; the data that they keep is freed; and `RISP_MODULE_CLOSE`
    /// runs, if the module has it. A function that is still held somewhere is
    /// from then on an error to call.
    ///
    /// # Errors
    ///
    /// Returns a [`EvalError::RuntimeMessage`], with the module still loaded,
    /// when one of its functions is running, on whatever thread, and when the
    /// calling thread is not the one that loaded it.
    ///
    /// Returns the exit that `RISP_MODULE_CLOSE` left pending, with the module
    /// taken away; but its library stays in memory, for what it could not stop.
    pub fn unload(&self, env: &Arc<Env<T>>, ctx: &T) -> Result<(), EvalError<T>> {
        if self.owner != thread::current().id() {
            return Err(self.refuses("is unloaded only by the thread that loaded it"));
        }
        self.detach(env, || {
            let Some(close) = self.close else {
                return Ok(());
            };
            // A cleanup, with the fuel that the host reserves for those.
            ctx.with_unwind(|| {
                enter_c(&self.loaded, &[], env.clone(), ctx, |env, _| {
                    // SAFETY: the library is open, and the header declares it so.
                    unsafe { close(env) };
                    NIL
                })
            })
            .map(drop)
        })
    }

    /// Whether [`Self::unload`] has not taken the module away.
    pub fn is_loaded(&self) -> bool {
        !self.loaded.is_closed()
    }

    /// Let no call in any more, take the functions out of `env`, free their
    /// data, and then do `last`: when it goes well the library is closed.
    fn detach(
        &self,
        env: &Env<T>,
        last: impl FnOnce() -> Result<(), EvalError<T>>,
    ) -> Result<(), EvalError<T>> {
        self.loaded.close().map_err(|why| self.refuses(why))?;
        let own = self.own();
        let aliases = |name: &Name, definition: &LispExp<T>| {
            let mut aliases = self.aliases.iter();
            aliases.any(|(alias, named)| alias == name && named == definition)
        };
        drop(env.withdraw(|name, definition| own(definition) || aliases(name, definition)));
        self.loaded.free();
        last()?;
        // SAFETY: `close` lets one caller in, once nobody is in the library,
        // and nobody after. Whatever the module left running, `last` stopped.
        unsafe { self.library.close() };
        Ok(())
    }

    /// What errors call the module: a name would not say which file it is.
    fn name(&self) -> String {
        self.path.display().to_string()
    }

    fn refuses(&self, why: &str) -> EvalError<T> {
        refused(&format!("{} {why}", self.name()))
    }

    /// What tells the definitions of the module from others: those that it made
    /// in C, and those that it had from the Lisp it evaluated as it was loaded.
    fn own(&self) -> impl Fn(&LispExp<T>) -> bool {
        let made_in_c = self.loaded.functions();
        move |definition| match definition {
            LispExp::Lambda(lambda) => std::iter::successors(Some(&lambda.env), |env| env.parent())
                .any(|env| std::ptr::eq(Arc::as_ptr(env), self.scope.as_ptr())),
            other => made_in_c(other),
        }
    }
}

/// The modules that Lisp has loaded in an environment.
struct Modules<T: LispContext> {
    directories: Box<Directories<T>>,
    /// Not held: the environment has the functions that hold this.
    env: Weak<Env<T>>,
    owner: ThreadId,
    /// By name, the last one loaded first.
    loaded: Mutex<Vec<(String, Arc<Module<T>>)>>,
}

/// The directories where a host lets a module be, given its name.
type Directories<T> = dyn Fn(&str, &T) -> Vec<PathBuf> + Send + Sync;

/// Install `module-load`, `module-unload` and `module-list` in `env`, whose
/// functions the modules define. [`MANUAL`](super::MANUAL) documents them.
///
/// Lisp gives the name of a module, never its path. `directories` answers with
/// the absolute paths of the directories where a module of that name may be,
/// and is asked every time: with no directory the module is refused. The
/// library is the first file there with that name and the extension of the
/// system: `NAME.so`, `NAME.dylib` or `NAME.dll`.
///
/// The modules belong to the calling thread: no other can load one, or unload
/// it.
///
/// # Safety
///
/// Any Lisp code evaluated in `env` can load the libraries of those
/// directories, now and later. Each has to be what [`Module::load`] asks for,
/// so nobody else may write there.
///
/// # Example
///
/// ```
/// use risp::{Env, LispContext, Parser, eval, module, setup_base_env};
///
/// #[derive(Clone, Debug, PartialEq)]
/// struct Host;
/// impl LispContext for Host {}
///
/// let env = Env::new_root();
/// setup_base_env(env.clone());
/// // SAFETY: only the installer of this program writes in that directory.
/// unsafe { module::install(&env, |_, _| vec!["/usr/lib/this-host/modules".into()]) };
///
/// let form = Parser::new("(module-load \"my-add\")").next::<Host>().unwrap();
/// let error = format!("{:?}", eval(&form, env, &Host).unwrap_err());
/// assert!(error.contains("/usr/lib/this-host/modules"), "{error}");
/// ```
pub unsafe fn install<T: LispContext>(
    env: &Arc<Env<T>>,
    directories: impl Fn(&str, &T) -> Vec<PathBuf> + Send + Sync + 'static,
) {
    let modules = Arc::new(Modules {
        directories: Box::new(directories),
        env: Arc::downgrade(env),
        owner: thread::current().id(),
        loaded: Mutex::default(),
    });
    let define = |name: &str, run: Command<T>, doc: &'static str| {
        let modules = modules.clone();
        let native = move |args: &[LispExp<T>], _: Arc<Env<T>>, ctx: &T| run(&modules, args, ctx);
        env.set_function(name.into(), LispExp::native(native, Some(doc.into())));
    };
    define("module-load", Modules::load, LOAD_DOC);
    define("module-unload", Modules::unload, UNLOAD_DOC);
    define("module-list", Modules::list, LIST_DOC);
}

type Command<T> = fn(&Modules<T>, &[LispExp<T>], &T) -> Result<LispExp<T>, EvalError<T>>;

const LOAD_DOC: &str = "(module-load NAME): Load the module NAME, a library of functions \
     written in C, and return t; or nil, having done nothing, when it is loaded already.\n\n\
     NAME is a string of letters, digits, - and _. The library is the file with that name and \
     the extension .so, on macOS .dylib and on Windows .dll, in one of the directories that \
     the program allows.\n\n\
     When it fails, nothing of the module is left. It fails also when the module defines a \
     function that exists already.\n\n\
     Example:\n\
     (module-load \"my-add\") => t\n\
     (my-add 40 2)          => 42";

const UNLOAD_DOC: &str = "(module-unload NAME): Take away the module NAME, and return t; or nil, \
     when no module of that name is loaded.\n\n\
     Its functions lose their names, and one that is still held somewhere signals an error when \
     it is called. The module frees what it had, and its library is closed: it can then be \
     compiled again, and loaded.\n\n\
     Signals an error, and leaves the module as it is, while one of its functions is running.\n\n\
     Example:\n\
     (module-unload \"my-add\") => t\n\
     (functionp 'my-add)      => nil";

const LIST_DOC: &str = "(module-list): Return the names of the modules that `module-load' has \
     loaded, the last one first.\n\n\
     Example:\n\
     (module-list) => (\"my-add\")";

impl<T: LispContext> Modules<T> {
    fn load(&self, args: &[LispExp<T>], ctx: &T) -> Result<LispExp<T>, EvalError<T>> {
        let (name, env) = self.named(args)?;
        if self.find(name).is_some() {
            return Ok(LispExp::nil());
        }
        let file = format!("{name}{DLL_SUFFIX}");
        let directories = (self.directories)(name, ctx);
        // It would be in the current directory, whoever made that one.
        if let Some(place) = directories.iter().find(|place| !place.is_absolute()) {
            let why = format!("{} is not an absolute path", place.display());
            return Err(refused(&why));
        }
        let paths = directories.iter().map(|directory| directory.join(&file));
        let Some(path) = paths.into_iter().find(|path| path.exists()) else {
            let places: Vec<_> = directories.iter().map(|place| place.display()).collect();
            return Err(refused(&match &places[..] {
                [] => format!("{name} is not allowed here"),
                places => format!("there is no {file} in {places:?}"),
            }));
        };
        // SAFETY: the caller of `install` vouches for what is in there.
        let module = unsafe { Module::load(&path, &env, ctx) }?;
        self.loaded().insert(0, (name.into(), Arc::new(module)));
        Ok(LispExp::t())
    }

    fn unload(&self, args: &[LispExp<T>], ctx: &T) -> Result<LispExp<T>, EvalError<T>> {
        let (name, env) = self.named(args)?;
        let Some(module) = self.find(name) else {
            return Ok(LispExp::nil());
        };
        let done = module.unload(&env, ctx);
        // Also when it is gone with an error.
        self.loaded().retain(|(_, module)| module.is_loaded());
        done.map(|()| LispExp::t())
    }

    fn list(&self, args: &[LispExp<T>], _ctx: &T) -> Result<LispExp<T>, EvalError<T>> {
        exact_arity(args, 0)?;
        let loaded = self.loaded();
        let names = loaded.iter().map(|(name, _)| LispExp::string(name.clone()));
        Ok(LispExp::proper_list(names.collect()))
    }

    /// The name of a module, the one argument of a command, and the
    /// environment of the modules.
    fn named<'a>(&self, args: &'a [LispExp<T>]) -> Result<(&'a str, Arc<Env<T>>), EvalError<T>> {
        exact_arity(args, 1)?;
        let name = expect_string(&args[0])?;
        // Nothing else, so that it cannot be a path to another directory.
        let letter = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_';
        if name.is_empty() || !name.bytes().all(letter) {
            return Err(refused(&format!("{name:?} cannot be the name of a module")));
        }
        if self.owner != thread::current().id() {
            let why = "modules are loaded and unloaded only by the thread of the host";
            return Err(refused(why));
        }
        let env = self.env.upgrade();
        let env = env.ok_or_else(|| refused("the environment of the modules is gone"))?;
        Ok((name, env))
    }

    fn find(&self, name: &str) -> Option<Arc<Module<T>>> {
        let loaded = self.loaded();
        let (_, module) = loaded.iter().find(|(loaded, _)| loaded == name)?;
        Some(module.clone())
    }

    fn loaded(&self) -> MutexGuard<'_, Vec<(String, Arc<Module<T>>)>> {
        self.loaded.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
