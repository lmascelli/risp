//! Shared libraries, opened and closed with the functions of the system.
use std::ffi::{CStr, c_void};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// The libraries that are open, by the address of their handle. A library has
/// one copy of its variables in the process, so one module can use it: a second
/// one would find them as the first left them, and closed when that closes.
static OPEN: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// A library that is open, and stays so until [`Library::close`]: when nothing
/// can run in it any more is not for this type to know.
pub(super) struct Library(*mut c_void);

// SAFETY: the system knows the library by this pointer on every thread.
unsafe impl Send for Library {}
// SAFETY: as above.
unsafe impl Sync for Library {}

impl Library {
    /// Open the library in the file `path`.
    ///
    /// # Errors
    ///
    /// Returns why it cannot be opened: the reasons of the system, a file that
    /// anybody could have written, or a library that is open already.
    ///
    /// # Safety
    ///
    /// Opening a library runs what it has to run then, which must be sound.
    pub(super) unsafe fn open(path: &Path) -> Result<Self, String> {
        let failed = |why: std::io::Error| format!("{}: {why}", path.display());
        // With a relative path, or a name alone, the system could look for the
        // library in other places than this one.
        let path = std::path::absolute(path).map_err(failed)?;
        if let Some(place) = open_to_all(&path).map_err(failed)? {
            return Err(format!("{} can be written by anybody", place.display()));
        }
        let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        // SAFETY: the caller vouches for what runs.
        let handle = unsafe { system::open(&path) }?;
        if open.contains(&handle.addr()) {
            // SAFETY: it only takes back the opening above.
            unsafe { system::close(handle) };
            return Err(format!("{} is loaded already", path.display()));
        }
        open.push(handle.addr());
        Ok(Self(handle))
    }

    /// The address of what the library exports as `name`, or null.
    pub(super) fn symbol(&self, name: &CStr) -> *mut c_void {
        // SAFETY: the library is open.
        unsafe { system::symbol(self.0, name) }
    }

    /// Close the library.
    ///
    /// # Safety
    ///
    /// Nothing may run in it, or use what it exports, from now on; and this is
    /// called once.
    pub(super) unsafe fn close(&self) {
        let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        // SAFETY: the caller's to grant.
        unsafe { system::close(self.0) };
        open.retain(|&handle| handle != self.0.addr());
    }
}

/// The place that lets every user of the system choose the code of the library
/// `path`, if there is one: the file, or a directory that leads to it or to the
/// link that it is.
#[cfg(unix)]
fn open_to_all(path: &Path) -> std::io::Result<Option<PathBuf>> {
    use std::os::unix::fs::PermissionsExt;
    const ANYBODY_WRITES: u32 = 0o002;
    const STICKY: u32 = 0o1000;
    let file = path.canonicalize()?;
    for path in [&*file, path] {
        for (above, place) in path.ancestors().enumerate() {
            let mode = place.metadata()?.permissions().mode();
            // Whoever can write a directory can replace the ones in it. With
            // the sticky bit, as in /tmp, only their owners can; but in the
            // directory of the library anybody could still have put it.
            let kept = above > 1 && mode & STICKY != 0;
            if mode & ANYBODY_WRITES != 0 && !kept {
                return Ok(Some(place.into()));
            }
        }
    }
    Ok(None)
}

/// The standard library does not tell who may write a file of Windows: this
/// only fails when there is none.
#[cfg(not(unix))]
fn open_to_all(path: &Path) -> std::io::Result<Option<PathBuf>> {
    path.metadata().map(|_| None)
}

#[cfg(unix)]
mod system {
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    unsafe extern "C" {
        fn dlopen(file: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(library: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlclose(library: *mut c_void) -> c_int;
        fn dlerror() -> *const c_char;
    }

    /// Look for every function the library needs now, so that one that is
    /// missing is an error here and not the end of the process later.
    const RTLD_NOW: c_int = 2;

    /// Keep what the library exports from the libraries loaded after it.
    const RTLD_LOCAL: c_int = if cfg!(target_vendor = "apple") { 4 } else { 0 };

    pub(super) unsafe fn open(path: &Path) -> Result<*mut c_void, String> {
        let file = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| format!("{} is not a path", path.display()))?;
        // SAFETY: a C string, and the caller vouches for what runs.
        let library = unsafe { dlopen(file.as_ptr(), RTLD_NOW | RTLD_LOCAL) };
        if !library.is_null() {
            return Ok(library);
        }
        // SAFETY: the text lasts until the next of these calls on this thread.
        let why = unsafe { dlerror() };
        if why.is_null() {
            return Err(format!("{} cannot be opened", path.display()));
        }
        // SAFETY: not NULL, and so a C string. It names the file by itself.
        Err(unsafe { CStr::from_ptr(why) }.to_string_lossy().into())
    }

    pub(super) unsafe fn symbol(library: *mut c_void, name: &CStr) -> *mut c_void {
        // SAFETY: the caller gives a library that is open.
        unsafe { dlsym(library, name.as_ptr()) }
    }

    pub(super) unsafe fn close(library: *mut c_void) {
        // A library that the system keeps does no harm: nothing calls it.
        // SAFETY: the caller's to grant.
        unsafe { dlclose(library) };
    }
}

#[cfg(windows)]
mod system {
    use std::ffi::{CStr, c_char, c_int, c_void};
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryExW(file: *const u16, none: *mut c_void, flags: u32) -> *mut c_void;
        fn GetProcAddress(library: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn FreeLibrary(library: *mut c_void) -> c_int;
    }

    /// Look for the libraries it needs in its own directory and in those of
    /// the system, and not in the current one, which a user's files are in.
    const LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR: u32 = 0x100;
    const LOAD_LIBRARY_SEARCH_DEFAULT_DIRS: u32 = 0x1000;

    pub(super) unsafe fn open(path: &Path) -> Result<*mut c_void, String> {
        let file: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS;
        // SAFETY: a text with a NUL, and the caller vouches for what runs.
        let library = unsafe { LoadLibraryExW(file.as_ptr(), std::ptr::null_mut(), flags) };
        if library.is_null() {
            let why = std::io::Error::last_os_error();
            return Err(format!("{}: {why}", path.display()));
        }
        Ok(library)
    }

    pub(super) unsafe fn symbol(library: *mut c_void, name: &CStr) -> *mut c_void {
        // SAFETY: the caller gives a library that is open.
        unsafe { GetProcAddress(library, name.as_ptr()) }
    }

    pub(super) unsafe fn close(library: *mut c_void) {
        // A library that the system keeps does no harm: nothing calls it.
        // SAFETY: the caller's to grant.
        unsafe { FreeLibrary(library) };
    }
}

#[cfg(not(any(unix, windows)))]
mod system {
    use std::ffi::{CStr, c_void};
    use std::path::Path;

    pub(super) unsafe fn open(_path: &Path) -> Result<*mut c_void, String> {
        Err("this system has no shared libraries".into())
    }

    pub(super) unsafe fn symbol(_library: *mut c_void, _name: &CStr) -> *mut c_void {
        std::ptr::null_mut()
    }

    pub(super) unsafe fn close(_library: *mut c_void) {}
}
