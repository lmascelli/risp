/* The module that module_tests.rs builds, loads and calls. */
#include "risp_module.h"

#include <stdlib.h>

#define ARGUMENTS                                                             \
    risp_env *env, size_t count, const risp_value *arguments, void *data

static risp_value add(ARGUMENTS)
{
    int64_t a = risp_get_integer(env, arguments[0]);
    int64_t b = risp_get_integer(env, arguments[1]);
    return risp_make_integer(env, a + b);
}

static risp_value half(ARGUMENTS)
{
    return risp_make_float(env, risp_get_float(env, arguments[0]) / 2);
}

static risp_value huge(ARGUMENTS)
{
    return risp_make_integer(env, INT64_MAX);
}

/* The bytes of a string: up to the first NUL, and as risp counts them. */
static risp_value bytes(ARGUMENTS)
{
    size_t length;
    risp_value both[2];
    const char *text = risp_get_string(env, arguments[0], &length);
    if (!text)
        return NULL;
    both[0] = risp_make_integer(env, (int64_t)strlen(text));
    both[1] = risp_make_integer(env, (int64_t)length);
    return risp_call(env, "list", 2, both);
}

/* The bytes of a string whose length is not asked for. */
static risp_value unmeasured(ARGUMENTS)
{
    const char *text = risp_get_string(env, arguments[0], NULL);
    return text ? risp_make_integer(env, (int64_t)strlen(text)) : NULL;
}

static risp_value copy(ARGUMENTS)
{
    size_t length = 0;
    const char *text = risp_get_string(env, arguments[0], &length);
    return risp_make_string(env, text, length);
}

static risp_value with_nul(ARGUMENTS)
{
    return risp_make_string(env, "a\0b", 3);
}

static risp_value latin1(ARGUMENTS)
{
    return risp_text(env, "perch\xe9");
}

static risp_value truth(ARGUMENTS)
{
    return risp_make_integer(env, risp_is_true(env, arguments[0]));
}

static risp_value symbol(ARGUMENTS)
{
    return risp_intern(env, risp_get_string(env, arguments[0], NULL));
}

static risp_value nothing(ARGUMENTS)
{
    return NULL;
}

static risp_value call(ARGUMENTS)
{
    return risp_funcall(env, arguments[0], count - 1, arguments + 1);
}

/* Calls two functions without looking at how the first one went. */
static risp_value call_both(ARGUMENTS)
{
    risp_funcall(env, arguments[0], 0, NULL);
    risp_funcall(env, arguments[1], 0, NULL);
    return risp_intern(env, "done");
}

static risp_value fail(ARGUMENTS)
{
    return risp_error(env, "100% of C");
}

static risp_value kept;

/* Keeps a value past its call, and calls a function before that ends. */
static risp_value keep(ARGUMENTS)
{
    kept = arguments[0];
    risp_funcall(env, arguments[1], 0, NULL);
    return kept;
}

/* Has an argument where the call that kept the value had it. */
static risp_value use_kept(ARGUMENTS)
{
    return kept;
}

/* Leaves a value to Lisp, as the header says, and takes it back. */
static risp_value remember(ARGUMENTS)
{
    risp_value place[3];
    place[0] = risp_intern(env, "c-module");
    place[1] = risp_intern(env, "remembered");
    place[2] = arguments[0];
    return risp_call(env, "put", 3, place);
}

static risp_value recall(ARGUMENTS)
{
    risp_value place[2];
    place[0] = risp_intern(env, "c-module");
    place[1] = risp_intern(env, "remembered");
    return risp_call(env, "get", 2, place);
}

static risp_value itself(ARGUMENTS)
{
    return risp_call(env, "c-itself", 0, NULL);
}

static risp_value compute(ARGUMENTS)
{
    while (!risp_exit_pending(env)) {
    }
    return NULL;
}

static risp_value pay(ARGUMENTS)
{
    int64_t units = risp_get_integer(env, arguments[0]);
    return risp_make_integer(env, risp_charge(env, (uint32_t)units));
}

static risp_value count_up(ARGUMENTS)
{
    return risp_make_integer(env, ++*(int64_t *)data);
}

static risp_value make_counter(ARGUMENTS)
{
    int64_t *counted = calloc(1, sizeof *counted);
    return risp_make_function(env, 0, 0, count_up, "(counter): Count calls.",
                              counted, free, 0);
}

/* The digits of the data that were finalized, in the order they were. */
static int finalized;

static int digits[] = {0, 1, 2, 3, 4, 5, 6, 7, 8, 9};

static void finalize(void *data)
{
    finalized = finalized * 10 + *(int *)data;
}

static risp_value make_finalized(ARGUMENTS)
{
    int64_t digit = risp_get_integer(env, arguments[0]);
    return risp_make_function(env, 0, 0, nothing, "(finalized): Nothing.",
                              &digits[digit], finalize, 0);
}

static risp_value make_refused(ARGUMENTS)
{
    int64_t digit = risp_get_integer(env, arguments[0]);
    return risp_make_function(env, 0, 0, NULL, NULL, &digits[digit], finalize,
                              0);
}

static risp_value what_was_finalized(ARGUMENTS)
{
    return risp_make_integer(env, finalized);
}

/* For the tests to ask when the module is gone. */
RISP_EXPORT int c_finalized(void)
{
    return finalized;
}

static risp_env *kept_env;

/* Keeps the risp_env, which the header says not to. */
static risp_value keep_env(ARGUMENTS)
{
    kept_env = env;
    return NULL;
}

static risp_value use_kept_env(ARGUMENTS)
{
    return risp_text(kept_env, "of the call that is running");
}

/* Whether risp does nothing for C that runs in none of its calls. */
RISP_EXPORT int c_is_refused(void)
{
    return risp_exit_pending(kept_env) && !risp_text(kept_env, "a text");
}

static void finalize_with_risp(void *data)
{
    *(int *)data = c_is_refused();
}

static int refused_in_finalizer;

static risp_value make_finalized_with_risp(ARGUMENTS)
{
    return risp_make_function(env, 0, 0, nothing, NULL, &refused_in_finalizer,
                              finalize_with_risp, 0);
}

static risp_value was_refused_in_finalizer(ARGUMENTS)
{
    return risp_make_integer(env, refused_in_finalizer);
}

/* Tells Lisp what it finds done when it runs. */
RISP_MODULE_CLOSE(env)
{
    risp_value set[2];
    set[0] = risp_intern(env, "finalized-before-closing");
    set[1] = risp_make_integer(env, finalized);
    risp_call(env, "set", 2, set);
#ifdef FAILS_TO_CLOSE
    risp_make_function(env, 0, 0, nothing, NULL, &digits[9], finalize, 0);
#endif
}

RISP_MODULE(env)
{
#ifdef FAILS_TO_LOAD
    risp_defalias(env, "c-early",
                  risp_make_function(env, 0, 0, nothing, NULL, &digits[7],
                                     finalize, 0));
    risp_error(env, "no dictionary");
#endif
#ifdef DEFINES_IN_LISP
    risp_value text = risp_text(
        env, "(progn (defmacro c-twice (form) (list 'progn form form))"
             "       (defun c-lisp (n) (c-add n 1))"
             "       (defalias 'c-inner (let ((by 2)) (lambda (n) (* by n))))"
             "       (defalias 'c-plus 'c-add)"
             "       (defalias 'c-try 'ignore-errors)"
             "       (defvar c-option 3))");
    risp_call(env, "eval-string", 1, &text);
#endif
    risp_define(env, "c-add", 2, 2, add, "(c-add A B): Return A plus B.");
    risp_define(env, "c-half", 1, 1, half, "(c-half N): Return half of N.");
    risp_define(env, "c-huge", 0, 0, huge, NULL);
    risp_define(env, "c-bytes", 1, 1, bytes, NULL);
    risp_define(env, "c-unmeasured", 1, 1, unmeasured, NULL);
    risp_define(env, "c-copy", 1, 1, copy, NULL);
    risp_define(env, "c-with-nul", 0, 0, with_nul, NULL);
    risp_define(env, "c-latin1", 0, 0, latin1, NULL);
    risp_define(env, "c-truth", 1, 1, truth, NULL);
    risp_define(env, "c-symbol", 1, 1, symbol, NULL);
    risp_define(env, "c-nothing", 0, RISP_MANY, nothing, NULL);
    risp_define(env, "c-call", 1, RISP_MANY, call,
                "(c-call FUNCTION &rest ARGUMENTS): Call FUNCTION from C.");
    risp_define(env, "c-call-both", 2, 2, call_both, NULL);
    risp_define(env, "c-fail", 0, 0, fail, NULL);
    risp_define(env, "c-keep", 2, 2, keep, NULL);
    risp_define(env, "c-use-kept", 1, 1, use_kept, NULL);
    risp_define(env, "c-remember", 1, 1, remember, NULL);
    risp_define(env, "c-recall", 0, 0, recall, NULL);
    risp_define(env, "c-itself", 0, 0, itself, NULL);
    risp_define(env, "c-compute", 0, 0, compute, NULL);
    risp_define(env, "c-pay", 1, 1, pay, NULL);
    risp_define(env, "c-make-counter", 0, 0, make_counter, NULL);
    risp_define(env, "c-make-finalized", 1, 1, make_finalized, NULL);
    risp_define(env, "c-make-refused", 1, 1, make_refused, NULL);
    risp_define(env, "c-finalized", 0, 0, what_was_finalized, NULL);
    risp_define(env, "c-keep-env", 0, 0, keep_env, NULL);
    risp_define(env, "c-use-kept-env", 0, 0, use_kept_env, NULL);
    risp_define(env, "c-make-finalized-with-risp", 0, 0,
                make_finalized_with_risp, NULL);
    risp_define(env, "c-was-refused-in-finalizer", 0, 0,
                was_refused_in_finalizer, NULL);
    risp_defalias(env, "c-add-anywhere",
                  risp_make_function(env, 2, 2, add, NULL, NULL, NULL,
                                     RISP_ANY_THREAD));
    risp_defalias(env, "c-call-anywhere",
                  risp_make_function(env, 1, RISP_MANY, call, NULL, NULL, NULL,
                                     RISP_ANY_THREAD));
}
