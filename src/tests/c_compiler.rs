//! Builds with the C compiler of the system the modules that the tests load.
use std::ffi::{CStr, c_void};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

/// The library of a module, in a directory of its own, which goes with this.
/// Windows keeps it when the library is still loaded.
pub(crate) struct Built {
    pub(crate) directory: PathBuf,
    name: String,
}

impl Built {
    pub(crate) fn path(&self) -> PathBuf {
        let name = format!("{}{}", self.name, std::env::consts::DLL_SUFFIX);
        self.directory.join(name)
    }
}

impl Drop for Built {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

/// Builds the C program SOURCE, which includes HEADER as `risp_module.h`, into
/// the library of the module NAME. Fails with what the compiler says when it
/// refuses the source; returns `None` when there is no compiler, `$CC` or the
/// one that the system names, which only in CI is a failure.
pub(crate) fn build(name: &str, source: &str, header: &str, options: &[&str]) -> Option<Built> {
    let usual = if cfg!(windows) { "clang" } else { "cc" };
    let compiler = std::env::var("CC").unwrap_or(usual.into());
    let built = Built {
        directory: new_directory(),
        name: name.into(),
    };
    let file = built.directory.join(format!("{name}.c"));
    std::fs::write(&file, source).expect("a source");
    std::fs::write(built.directory.join("risp_module.h"), header).expect("a header");
    let mut command = Command::new(&compiler);
    command.args(["-std=c99", "-O1", "-Wall", "-Wextra", "-Wpedantic"]);
    command.args(["-Werror", "-Wno-unused-parameter", "-shared"]);
    if cfg!(unix) {
        command.arg("-fPIC");
    }
    command.args(options).arg(file).arg("-o").arg(built.path());
    match command.output() {
        Ok(output) => {
            let said = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{command:?}\n{said}");
            Some(built)
        }
        Err(why) if std::env::var_os("CI").is_none() => {
            eprintln!("skipped: no C compiler `{compiler}`: {why}");
            None
        }
        Err(why) => panic!("no C compiler `{compiler}`: {why}"),
    }
}

/// A new directory next to the executable of the tests.
fn new_directory() -> PathBuf {
    static MADE: AtomicU32 = AtomicU32::new(0);
    let made = MADE.fetch_add(1, Ordering::Relaxed);
    let tests = std::env::current_exe().expect("the tests have a path");
    let directory = tests.with_file_name(format!("risp-c-{}-{made}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("a directory");
    directory
}

/// The address of SYMBOL in LIBRARY, or null. The library is opened without
/// risp, and never closed: what it had when risp closed it can still be seen.
#[cfg(unix)]
pub(crate) fn symbol(library: &Path, symbol: &CStr) -> *mut c_void {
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

/// The address of SYMBOL in LIBRARY, or null. The library is opened without
/// risp, and never closed: what it had when risp closed it can still be seen.
#[cfg(windows)]
pub(crate) fn symbol(library: &Path, symbol: &CStr) -> *mut c_void {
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
