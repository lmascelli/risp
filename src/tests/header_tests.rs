//! `include/risp_module.h` is written here, from the table that
//! `src/module.rs` declares: the name, the types and the documentation of a
//! function are what the compiler has of it, never typed again in C.
//!
//! `RISP_WRITE_HEADER=1 cargo test header` writes the file.
#[cfg(test)]
mod tests {
    use crate::module::{ANY_THREAD, HEADER, ROWS, Row};

    const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/include/risp_module.h");

    /// What comes before the table.
    const GUIDE: &str = r#"/*
 * risp_module.h - for modules of risp written in C or C++.
 *
 * Written from src/module.rs by the tests of risp: do not edit it.
 *
 * A module is a shared library whose functions become Lisp functions. This
 * file is all that it needs of risp. There is no library to link against:
 * risp gives the module its functions when it loads it.
 *
 *     #include "risp_module.h"
 *
 *     static risp_value add(risp_env *env, size_t count,
 *                           const risp_value *arguments, void *data)
 *     {
 *         int64_t a = risp_get_integer(env, arguments[0]);
 *         int64_t b = risp_get_integer(env, arguments[1]);
 *         return risp_make_integer(env, a + b);
 *     }
 *
 *     RISP_MODULE(env)
 *     {
 *         risp_define(env, "my-add", 2, 2, add,
 *                     "(my-add A B): Return A plus B.");
 *     }
 *
 * `cc -shared -fPIC` builds it on Linux and macOS, and `cl /LD` on Windows.
 *
 * VALUES
 *   A risp_value stands for a Lisp value in the call that gave it, and is an
 *   error in any other. NULL stands for nil. To keep a value from one call to
 *   the next, leave it to Lisp: `put' hangs it on a symbol, and `get' gives it
 *   back. The risp_env ends with its call too, and risp cannot tell when it is
 *   used after that.
 *
 * ERRORS
 *   A function that fails leaves an exit pending: an error, a throw, or the
 *   user's interruption. Until the C function returns, every function here
 *   then does nothing and returns NULL or 0; risp_exit_pending returns 1,
 *   and so does risp_charge. When the C function returns, the exit goes on
 *   in Lisp, whatever was returned. So C needs no check after each call, but
 *   it does before something that only makes sense if the calls went well.
 *   Neither longjmp nor a C++ exception may leave a C function.
 *
 * MEMORY
 *   What risp returns is risp's, and lasts until the C function returns. What
 *   a module allocates, the module frees.
 *
 * TIME
 *   Each function here costs a unit of fuel, and a long text costs more, so a
 *   loop that calls one can be interrupted, if it ends when an exit is
 *   pending. A long computation has to call risp_exit_pending now and then.
 *
 * THREADS
 *   A function runs only on the thread that loaded it, unless it was made
 *   with RISP_ANY_THREAD: then any thread may call it, and several at once.
 *   A thread that the module starts cannot call risp.
 */
#ifndef RISP_MODULE_H
#define RISP_MODULE_H

#include <stddef.h>
#include <stdint.h>
#include <string.h>

#ifdef __cplusplus
#define RISP_EXTERN extern "C"
extern "C" {
#else
#define RISP_EXTERN extern
#endif

#ifdef _WIN32
#define RISP_EXPORT RISP_EXTERN __declspec(dllexport)
#else
#define RISP_EXPORT RISP_EXTERN __attribute__((visibility("default")))
#endif

/* One call of a C function: it ends when the function returns. */
typedef struct risp_env risp_env;

/* A Lisp value, in the call that gave it. */
typedef struct risp_object *risp_value;

/* A C function that Lisp can call, with COUNT values at ARGUMENTS. */
typedef risp_value (*risp_function)(risp_env *env, size_t count,
                                    const risp_value *arguments, void *data);

/* What frees the DATA that a function was made with. */
typedef void (*risp_finalizer)(void *data);

/* For the MAX of a function that takes any number of arguments. */
#define RISP_MANY ((size_t)-1)
"#;

    /// What comes after the functions of the table: C written with them.
    const HELPERS: &str = r#"
/* Return 1 when an exit is pending, and 0 when none is. */
static inline int risp_exit_pending(risp_env *env)
{
    return risp_charge(env, 1);
}

/* Return the string TEXT, which ends with a NUL. */
static inline risp_value risp_text(risp_env *env, const char *text)
{
    return risp_make_string(env, text, strlen(text));
}

/* Call the Lisp function NAME as risp_funcall does. */
static inline risp_value risp_call(risp_env *env, const char *name,
                                   size_t count, const risp_value *arguments)
{
    return risp_funcall(env, risp_intern(env, name), count, arguments);
}

/* Leave pending the condition `error' with MESSAGE, and return NULL. */
static inline risp_value risp_error(risp_env *env, const char *message)
{
    risp_value arguments[2];
    arguments[0] = risp_text(env, "%s");
    arguments[1] = risp_text(env, message);
    return risp_call(env, "error", 2, arguments);
}

/* Give the Lisp function FUNCTION a NAME. */
static inline void risp_defalias(risp_env *env, const char *name,
                                 risp_value function)
{
    risp_value arguments[2];
    arguments[0] = risp_intern(env, name);
    arguments[1] = function;
    risp_call(env, "defalias", 2, arguments);
}

/* Define the Lisp function NAME: see risp_make_function for the others. */
static inline void risp_define(risp_env *env, const char *name, size_t min,
                               size_t max, risp_function function,
                               const char *doc)
{
    risp_defalias(env, name, risp_make_function(env, min, max, function, doc,
                                                NULL, NULL, 0));
}

/* What a module exports, for risp to call. */
RISP_EXPORT size_t risp_module_init(risp_env *env);

/*
 * RISP_MODULE(env) { ... } is the function that runs when risp loads the
 * module, to define its Lisp functions. In a risp older than this header it
 * does not run, and loading the module is an error.
 */
#define RISP_MODULE(env)                                                      \
    static void risp_module_load(risp_env *env);                              \
    RISP_EXPORT size_t risp_module_init(risp_env *env)                        \
    {                                                                         \
        if (env->api->size >= sizeof(risp_api))                               \
            risp_module_load(env);                                            \
        return sizeof(risp_api);                                              \
    }                                                                         \
    static void risp_module_load(risp_env *env)

#ifdef __cplusplus
}
#endif

#endif
"#;

    /// NAME declared with a type, whose star goes next to the name.
    fn declared(kind: &str, name: &str) -> String {
        let space = if kind.ends_with('*') { "" } else { " " };
        format!("{kind}{space}{name}")
    }

    /// START, ITEMS in a parenthesis, and END, in lines of less than 80 columns
    /// that go on under the first item.
    fn filled(start: &str, items: &[String], end: &str) -> String {
        let mut text = format!("{start}(");
        let indent = text.len();
        let mut column = indent;
        for (at, item) in items.iter().enumerate() {
            let after = if at + 1 == items.len() {
                format!("){end}")
            } else {
                ",".to_string()
            };
            let width = item.len() + after.len();
            if at > 0 && column + 1 + width < 80 {
                text.push(' ');
                column += 1;
            } else if at > 0 {
                text.push('\n');
                text += &" ".repeat(indent);
                column = indent;
            }
            text += item;
            text += &after;
            column += width;
        }
        text + "\n"
    }

    fn header() -> String {
        let parameters = |row: &Row| -> Vec<String> {
            let others = row.arguments.iter();
            let others = others.map(|(name, kind)| declared(kind, name));
            std::iter::once("risp_env *env".to_string())
                .chain(others)
                .collect()
        };
        let mut text = GUIDE.to_string();
        text += "\n/* A flag of risp_make_function: any thread may call the function. */\n";
        text += &format!("#define RISP_ANY_THREAD {ANY_THREAD}u\n");
        text +=
            "\n/* The functions that risp gives a module, which calls them by those below. */\n";
        text += "typedef struct risp_api {\n    size_t size;\n";
        for row in ROWS {
            let field = declared(row.answer, &format!("(*{})", row.name));
            text += &filled(&format!("    {field}"), &parameters(row), ";");
        }
        text += "} risp_api;\n\nstruct risp_env {\n    const risp_api *api;\n};\n";
        for row in ROWS {
            text += "\n/*\n";
            for line in row.doc {
                text += format!(" *{line}").trim_end();
                text += "\n";
            }
            text += " */\n";
            let name = declared(row.answer, &format!("risp_{}", row.name));
            text += &filled(&format!("static inline {name}"), &parameters(row), "");
            let names = row.arguments.iter().map(|(name, _)| name.to_string());
            let passed: Vec<_> = std::iter::once("env".to_string()).chain(names).collect();
            text += "{\n";
            text += &filled(&format!("    return env->api->{}", row.name), &passed, ";");
            text += "}\n";
        }
        text + HELPERS
    }

    #[test]
    fn the_header_is_the_one_the_table_writes() {
        let header = header();
        if std::env::var_os("RISP_WRITE_HEADER").is_some() {
            std::fs::write(FILE, &header).expect("the header is written");
            return;
        }
        assert!(
            HEADER == header,
            "include/risp_module.h is not what src/module.rs says: \
             `RISP_WRITE_HEADER=1 cargo test header` writes it"
        );
    }

    #[test]
    fn no_line_of_the_header_is_too_long() {
        for line in header().lines() {
            assert!(line.len() < 80, "{} columns: {line}", line.len());
        }
    }
}
