/*
 * risp_module.h - for modules of risp written in C or C++.
 *
 * Written by build.rs from the sources of risp: do not edit it.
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
 * The manual page risp-modules has longer examples, and tells how a module is
 * loaded.
 *
 * VALUES
 *   A risp_value stands for a Lisp value in the call that gave it, and is an
 *   error in any other. NULL stands for nil. To keep a value from one call to
 *   the next, leave it to Lisp: `put' hangs it on a symbol, and `get' gives it
 *   back. The risp_env is for the call too: do not keep it.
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
 *   A thread that the module starts cannot call risp: there every function
 *   here does as when an exit is pending.
 *
 * UNLOADING
 *   Risp can unload a module when none of its functions is running. It takes
 *   their names away, frees their data with the finalizers, and calls
 *   RISP_MODULE_CLOSE, if the module has it. Then the library is closed, and
 *   its code and its variables are gone. What would still use them has to be
 *   stopped by RISP_MODULE_CLOSE: a thread that the module started, or a
 *   function that it gave to another library.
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

/* A flag of risp_make_function: any thread may call the function. */
#define RISP_ANY_THREAD 1u

/* The functions that risp gives a module, which calls them by those below. */
typedef struct risp_api {
    size_t size;
    risp_value (*make_integer)(risp_env *env, int64_t value);
    int64_t (*get_integer)(risp_env *env, risp_value value);
    risp_value (*make_float)(risp_env *env, double value);
    double (*get_float)(risp_env *env, risp_value value);
    risp_value (*make_string)(risp_env *env, const char *text, size_t length);
    const char *(*get_string)(risp_env *env, risp_value value, size_t *length);
    risp_value (*intern)(risp_env *env, const char *name);
    int (*is_true)(risp_env *env, risp_value value);
    risp_value (*make_function)(risp_env *env, size_t min, size_t max,
                                risp_function function, const char *doc,
                                void *data, risp_finalizer finalizer,
                                uint32_t flags);
    risp_value (*funcall)(risp_env *env, risp_value function, size_t count,
                          const risp_value *arguments);
    int (*charge)(risp_env *env, uint32_t units);
} risp_api;

struct risp_env {
    const risp_api *api;
};

/*
 * Return the integer VALUE. Fails when risp, whose numbers are doubles,
 * cannot hold it exactly, as can happen past 2^53.
 */
static inline risp_value risp_make_integer(risp_env *env, int64_t value)
{
    return env->api->make_integer(env, value);
}

/*
 * Return the integer that VALUE is. Fails for a fraction, for an integer
 * that int64_t cannot hold, and for anything that is not a number.
 */
static inline int64_t risp_get_integer(risp_env *env, risp_value value)
{
    return env->api->get_integer(env, value);
}

/*
 * Return the number VALUE.
 */
static inline risp_value risp_make_float(risp_env *env, double value)
{
    return env->api->make_float(env, value);
}

/*
 * Return the number that VALUE is.
 */
static inline double risp_get_float(risp_env *env, risp_value value)
{
    return env->api->get_float(env, value);
}

/*
 * Return a string with a copy of the LENGTH bytes at TEXT. Fails when
 * they are not UTF-8.
 */
static inline risp_value risp_make_string(risp_env *env, const char *text,
                                          size_t length)
{
    return env->api->make_string(env, text, length);
}

/*
 * Return the text of the string VALUE, in UTF-8 and with a NUL after it,
 * and store in LENGTH how many bytes come before that NUL. LENGTH may be
 * NULL, but then a text with a NUL inside fails, since C would take a
 * part of it for the whole. The text lasts as long as the values.
 */
static inline const char *risp_get_string(risp_env *env, risp_value value,
                                          size_t *length)
{
    return env->api->get_string(env, value, length);
}

/*
 * Return the symbol NAME.
 */
static inline risp_value risp_intern(risp_env *env, const char *name)
{
    return env->api->intern(env, name);
}

/*
 * Return 0 when VALUE is nil, and 1 when it is anything else.
 */
static inline int risp_is_true(risp_env *env, risp_value value)
{
    return env->api->is_true(env, value);
}

/*
 * Return a Lisp function that takes from MIN to MAX arguments, with
 * RISP_MANY for no limit, and calls FUNCTION with them and with DATA.
 *
 * DOC is its documentation, or NULL, and begins with a call of it, as in
 * "(name ARG &optional OTHER): What it does.": the names of its arguments
 * are read there. FLAGS is 0 or RISP_ANY_THREAD.
 *
 * FINALIZER, unless it is NULL, is called once with DATA: when nothing
 * can call the function any more, when the module is unloaded, or at once
 * if this fails. It may run on any thread, and cannot call risp.
 */
static inline risp_value risp_make_function(risp_env *env, size_t min,
                                            size_t max, risp_function function,
                                            const char *doc, void *data,
                                            risp_finalizer finalizer,
                                            uint32_t flags)
{
    return env->api->make_function(env, min, max, function, doc, data,
                                   finalizer, flags);
}

/*
 * Call FUNCTION, a function or the symbol that names one, with the COUNT
 * values at ARGUMENTS, and return what it returns.
 */
static inline risp_value risp_funcall(risp_env *env, risp_value function,
                                      size_t count,
                                      const risp_value *arguments)
{
    return env->api->funcall(env, function, count, arguments);
}

/*
 * Pay UNITS of fuel for work that calls nothing else of this file, and
 * return 1 when the C function has to return at once: an exit is pending,
 * or is from now on, because the fuel is over or the user interrupted it.
 */
static inline int risp_charge(risp_env *env, uint32_t units)
{
    return env->api->charge(env, units);
}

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

/* What a module exports, for risp to call: the second only if it wants. */
RISP_EXPORT size_t risp_module_init(risp_env *env);
RISP_EXPORT void risp_module_close(risp_env *env);

/*
 * RISP_MODULE(env) { ... } is the function that runs when risp loads the
 * module, to define its Lisp functions. In a risp older than this header it
 * does not run, and loading the module is an error.
 *
 * When it leaves an exit pending the module is not loaded: risp takes back the
 * functions, runs their finalizers and closes the library. The rest of what it
 * did it has to undo itself, for RISP_MODULE_CLOSE is not called.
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

/*
 * RISP_MODULE_CLOSE(env) { ... }, which a module can do without, is the last
 * of its functions to run when risp unloads it. No other can be called any
 * more, nor made, and the finalizers have run. It can call Lisp.
 *
 * When it leaves an exit pending, that is the error of the unloading, and the
 * library stays in memory: for what the module could not stop.
 */
#define RISP_MODULE_CLOSE(env)                                                \
    RISP_EXPORT void risp_module_close(risp_env *env)

#ifdef __cplusplus
}
#endif

#endif
