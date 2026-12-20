//! String primitives. Lengths and substring indices count Unicode scalar values, not bytes.
//!
//! Fuel: one unit per byte of the strings a primitive receives, paid before
//! the work. `make-string` and `format`, whose result can be much larger than
//! their arguments, pay for the bytes of the result instead.
use super::*;

const MAKE_STRING_DOC: &str = "(make-string COUNT STRING): Return COUNT copies of STRING's first \
                 character, joined. A COUNT of zero or less gives the empty string.\n\n\
                 Chiefly for padding: laying anything out in columns means writing the spaces \
                 between them, and building those a character at a time in Lisp costs a cons \
                 per space.\n\n\
                 Example:\n\
                 (concat \"a\" (make-string 3 \" \") \"b\") => \"a   b\"";

fn primitive_make_string<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let count = expect_number(&args[0])?;
    let fill = expect_string(&args[1])?;
    // Characters are represented by one-character strings.
    let Some(c) = fill.chars().next() else {
        return Ok(LispExp::string(String::new()));
    };
    let count = if count.is_finite() {
        count.max(0.0) as usize
    } else {
        0
    };
    // No string is longer than isize::MAX bytes: a larger request is refused
    // before it is charged, as the reservation would refuse it.
    let capacity = count
        .checked_mul(c.len_utf8())
        .filter(|&bytes| bytes <= isize::MAX as usize)
        .ok_or_else(|| {
            EvalError::RuntimeMessage("make-string: requested size is too large".into())
        })?;
    // One unit per byte of the result, paid before anything is reserved or
    // written: a budget that cannot pay refuses the request without
    // allocating. A host without metering sets no limit here beyond the
    // reservation.
    charge(ctx, capacity)?;

    let mut result = String::new();
    result.try_reserve_exact(capacity).map_err(|_| {
        EvalError::RuntimeMessage("make-string: unable to allocate requested string".into())
    })?;

    for _ in 0..count {
        result.push(c);
    }

    Ok(LispExp::string(result))
}

const CONCAT_DOC: &str = "(concat &rest STRINGS): Concatenate STRINGS into a single \
                 string.\n\n\
                 Example:\n\
                 (concat \"foo\" \"-\" \"bar\") => \"foo-bar\"";

fn primitive_concat<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    // A first pass checks the arguments and pays for their bytes; the
    // second copies them into a string of the exact size.
    let mut size = 0usize;
    for arg in args {
        size = size.saturating_add(expect_string(arg)?.len());
    }
    charge(ctx, size)?;
    let mut result = String::with_capacity(size);
    for arg in args {
        result.push_str(expect_string(arg)?);
    }
    Ok(LispExp::string(result))
}

const STRING_JOIN_DOC: &str = "(string-join STRINGS &optional SEPARATOR): Return the \
                 strings of STRINGS, a list or a vector, joined into one, with SEPARATOR \
                 between each two. Without SEPARATOR, or with nil, nothing goes between \
                 them. Empty strings are kept, so joining what `split-string' cut at a \
                 separator with that separator gives the string back. An element that is \
                 not a string is an error.\n\n\
                 The way to make one string of many: joining them with `concat' one at a \
                 time copies what has been built so far at each step.\n\n\
                 Example:\n\
                 (string-join '(\"a\" \"b\" \"c\") \", \") => \"a, b, c\"\n\
                 (string-join [\"x\" \"y\"])            => \"xy\"\n\
                 (string-join nil \"-\")                => \"\"";

fn primitive_string_join<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    if args.is_empty() || args.len() > 2 {
        return Err(EvalError::WrongNumberOfArguments {
            expected: 1,
            got: args.len(),
        });
    }
    let items = expect_list_or_vector(&args[0], ctx)?;
    let separator = match args.get(1) {
        Some(separator) if !separator.is_nil() => expect_string(separator)?,
        _ => "",
    };
    let parts = items
        .iter()
        .map(expect_string)
        .collect::<Result<Vec<&str>, _>>()?;
    // The size is known before anything is copied: one allocation, and a
    // separator repeated past what memory can hold is an error, as in
    // `make-string', not an abort.
    let capacity = separator
        .len()
        .checked_mul(parts.len().saturating_sub(1))
        .and_then(|between| {
            parts
                .iter()
                .try_fold(between, |size, part| size.checked_add(part.len()))
        })
        .ok_or_else(|| {
            EvalError::RuntimeMessage("string-join: requested size is too large".into())
        })?;
    charge(ctx, capacity)?;
    let mut joined = String::new();
    joined.try_reserve_exact(capacity).map_err(|_| {
        EvalError::RuntimeMessage("string-join: unable to allocate the joined string".into())
    })?;
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            joined.push_str(separator);
        }
        joined.push_str(part);
    }
    Ok(LispExp::string(joined))
}

const STRING_EQ_DOC: &str = "(string= STRING1 STRING2): Return t if STRING1 and STRING2 \
                 have the same contents, nil otherwise.\n\n\
                 Example:\n\
                 (string= \"foo\" \"foo\") => t\n\
                 (string= \"foo\" \"bar\") => nil";

fn primitive_string_eq<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let (a, b) = (expect_string(&args[0])?, expect_string(&args[1])?);
    charge(ctx, a.len() + b.len())?;
    Ok(LispExp::boolean(a == b))
}

const STRING_LT_DOC: &str = "(string< STRING1 STRING2): Return t if STRING1 sorts before \
                 STRING2 lexicographically, nil otherwise.\n\n\
                 Example:\n\
                 (string< \"abc\" \"abd\") => t\n\
                 (string< \"abd\" \"abc\") => nil";

fn primitive_string_lt<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let (a, b) = (expect_string(&args[0])?, expect_string(&args[1])?);
    charge(ctx, a.len() + b.len())?;
    Ok(LispExp::boolean(a < b))
}

const STRING_DIFF_DOC: &str = "(string-diff BEFORE AFTER): Describe the smallest contiguous \
    replacement changing BEFORE into AFTER, as (START REMOVED REPLACEMENT). START and REMOVED \
    count Unicode characters. Equal strings return (LENGTH 0 \"\"). Runs in linear time, \
    for modules recording an edit without comparing growing substrings in a loop.";

fn primitive_string_diff<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let before = expect_string(&args[0])?;
    let after = expect_string(&args[1])?;
    charge(ctx, before.len() + after.len())?;
    let before: Vec<char> = before.chars().collect();
    let after: Vec<char> = after.chars().collect();
    let start = before
        .iter()
        .zip(&after)
        .take_while(|(a, b)| a == b)
        .count();
    let suffix = before[start..]
        .iter()
        .rev()
        .zip(after[start..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    Ok(LispExp::proper_list(vec![
        LispExp::number(start as f64),
        LispExp::number((before.len() - start - suffix) as f64),
        LispExp::string(after[start..after.len() - suffix].iter().collect()),
    ]))
}

const SUBSTRING_DOC: &str = "(substring STRING &optional START END): Return the substring \
                 of STRING from START (inclusive, default 0) to END \
                 (exclusive, default the length of STRING); nil also means the \
                 default. Indices count characters, and negative ones count from \
                 the end of STRING. An index that is not an integer signals \
                 wrong-type-argument with data (integerp INDEX); START after END, \
                 or either outside STRING, signals args-out-of-range with data \
                 (STRING START END), as in Emacs.\n\n\
                 Example:\n\
                 (substring \"hello\" 1 3)  => \"el\"\n\
                 (substring \"hello\" -3)   => \"llo\"\n\
                 (substring \"hello\" -3 -1) => \"ll\"\n\
                 (substring \"hello\" 2 9)   signals args-out-of-range";

fn primitive_substring<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    if args.is_empty() || args.len() > 3 {
        return Err(EvalError::WrongNumberOfArguments {
            expected: 2,
            got: args.len(),
        });
    }
    let s = expect_string(&args[0])?;
    charge(ctx, s.len())?;
    // Indices count characters. The slice is cut by byte offsets, so only the
    // result is allocated; in ASCII text a character is a byte.
    let ascii = s.is_ascii();
    let len = if ascii { s.len() } else { s.chars().count() } as f64;
    // An absent or nil index takes its default; a negative one counts from
    // the end. Integers only, as in Emacs.
    let index = |position: usize, default: f64| -> Result<f64, EvalError<T>> {
        let Some(value) = args.get(position).filter(|value| !value.is_nil()) else {
            return Ok(default);
        };
        let n = expect_number(value)?;
        if n.fract() != 0.0 || !n.is_finite() {
            return Err(EvalError::Signal {
                symbol: LispExp::symbol("wrong-type-argument".into()),
                data: LispExp::proper_list(vec![LispExp::symbol("integerp".into()), value.clone()]),
            });
        }
        Ok(if n < 0.0 { len + n } else { n })
    };
    let start = index(1, 0.0)?;
    let end = index(2, len)?;
    if !(0.0 <= start && start <= end && end <= len) {
        let argument = |position: usize| args.get(position).cloned().unwrap_or_else(LispExp::nil);
        return Err(EvalError::Signal {
            symbol: LispExp::symbol("args-out-of-range".into()),
            data: LispExp::proper_list(vec![args[0].clone(), argument(1), argument(2)]),
        });
    }
    let (start, end) = (start as i64, end as i64);
    let byte = |index: i64| -> usize {
        if ascii {
            index as usize
        } else {
            s.char_indices()
                .nth(index as usize)
                .map_or(s.len(), |(offset, _)| offset)
        }
    };
    Ok(LispExp::string(s[byte(start)..byte(end)].to_string()))
}

const UPCASE_DOC: &str = "(upcase STRING): Return a copy of STRING with all letters \
                 uppercased.\n\n\
                 Example:\n\
                 (upcase \"hello\") => \"HELLO\"";

string_op!(primitive_upcase, to_uppercase);

const DOWNCASE_DOC: &str = "(downcase STRING): Return a copy of STRING with all letters \
                 lowercased.\n\n\
                 Example:\n\
                 (downcase \"HELLO\") => \"hello\"";

string_op!(primitive_downcase, to_lowercase);

const NUMBER_TO_STRING_DOC: &str = "(number-to-string NUMBER): Return the decimal string \
                 representation of NUMBER, omitting the decimal point for \
                 integral values.\n\n\
                 Example:\n\
                 (number-to-string 5)   => \"5\"\n\
                 (number-to-string 5.5) => \"5.5\"";

fn primitive_number_to_string<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    Ok(LispExp::string(format_number(expect_number(&args[0])?)))
}

const STRING_TO_NUMBER_DOC: &str = "(string-to-number STRING): Return the number STRING \
                 spells, ignoring leading and trailing whitespace. STRING must \
                 be a number as the reader reads it: digits with an optional \
                 sign, point and exponent. Anything else returns 0, including \
                 inf, NaN, a value too large to be finite and a number followed \
                 by other text.\n\n\
                 Example:\n\
                 (string-to-number \"42\")     => 42\n\
                 (string-to-number \"1e3\")    => 1000\n\
                 (string-to-number \"12abc\")  => 0\n\
                 (string-to-number \"nope\")   => 0";

fn primitive_string_to_number<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    let text = expect_string(&args[0])?;
    charge(ctx, text.len())?;
    Ok(LispExp::number(
        crate::parser::read_number(text.trim()).unwrap_or(0.0),
    ))
}

const SYMBOL_NAME_DOC: &str = "(symbol-name SYMBOL): Return the name of SYMBOL as a \
                 string.\n\n\
                 Example:\n\
                 (symbol-name 'foo) => \"foo\"";

fn primitive_symbol_name<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    if let LispExp::Symbol(s) = &args[0] {
        charge(ctx, s.len())?;
        Ok(LispExp::string(s.to_string()))
    } else {
        Err(EvalError::WrongArgumentType {
            expected: "Symbol".into(),
            got: args[0].clone(),
        })
    }
}

const INTERN_DOC: &str = "(intern STRING): Return the symbol named STRING.\n\n\
                 Example:\n\
                 (intern \"foo\") => foo";

fn primitive_intern<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    let name = expect_string(&args[0])?;
    charge(ctx, name.len())?;
    Ok(LispExp::symbol(name.to_owned()))
}

const SPLIT_STRING_DOC: &str = "(split-string STRING &optional SEPARATORS): Split STRING into \
                 a list of substrings. With no SEPARATORS, splits on \
                 whitespace and discards empty pieces. With an empty \
                 SEPARATORS string, splits into individual characters. \
                 Otherwise splits on literal occurrences of SEPARATORS.\n\n\
                 Example:\n\
                 (split-string \"  a  b c \") => (\"a\" \"b\" \"c\")\n\
                 (split-string \"a,b,c\" \",\") => (\"a\" \"b\" \"c\")\n\
                 (split-string \"ab\" \"\")     => (\"a\" \"b\")";

fn primitive_split_string<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    if args.is_empty() || args.len() > 2 {
        return Err(EvalError::WrongNumberOfArguments {
            expected: 1,
            got: args.len(),
        });
    }
    let s = expect_string(&args[0])?;
    // The list is built from its last piece, so the pieces need no Vec.
    if args.len() == 2 {
        let sep = expect_string(&args[1])?;
        charge(ctx, s.len() + sep.len())?;
        if sep.is_empty() {
            let chars = s.char_indices().rev();
            Ok(list_from_last(
                chars.map(|(at, c)| &s[at..at + c.len_utf8()]),
            ))
        } else if occurrences_are_disjoint(sep) {
            Ok(list_from_last(s.rsplit(sep)))
        } else {
            let pieces: Vec<&str> = s.split(sep).collect();
            Ok(list_from_last(pieces.into_iter().rev()))
        }
    } else {
        charge(ctx, s.len())?;
        Ok(list_from_last(s.split_whitespace().rev()))
    }
}

/// A list of copies of `pieces`, which come last piece first.
fn list_from_last<'a, T: LispContext>(pieces: impl Iterator<Item = &'a str>) -> LispExp<T> {
    pieces.fold(LispExp::nil(), |rest, piece| {
        LispExp::cons(LispExp::string(piece.to_string()), rest)
    })
}

/// Whether two occurrences of `sep` can never overlap, so that `rsplit`
/// finds the occurrences `split` finds and gives its pieces in reverse.
/// "aa" can overlap in "aaa": `split` cuts at 0, `rsplit` at 1. Two
/// occurrences overlap only if a proper prefix of `sep` is also its suffix.
/// A separator longer than 64 bytes is not checked: it takes the forward
/// path, with a Vec of the pieces.
fn occurrences_are_disjoint(sep: &str) -> bool {
    let bytes = sep.as_bytes();
    let len = bytes.len();
    len <= 64 && (1..len).all(|k| bytes[..k] != bytes[len - k..])
}

const STRING_TRIM_DOC: &str = "(string-trim STRING): Return STRING without the whitespace \
                 at its beginning and at its end; the whitespace inside it stays. Whitespace \
                 is what `split-string' with no SEPARATORS splits on: spaces, tabs, newlines \
                 and the rest of Unicode's white space.\n\n\
                 Example:\n\
                 (string-trim \"  a  b \\t\\n\") => \"a  b\"\n\
                 (string-trim \"   \")         => \"\"";

const STRING_TRIM_LEFT_DOC: &str = "(string-trim-left STRING): Return STRING without the \
                 whitespace at its beginning; the rest stays, the whitespace at its end \
                 included. Whitespace is what `string-trim' takes off.\n\n\
                 Example:\n\
                 (string-trim-left \"  a b  \") => \"a b  \"";

const STRING_TRIM_RIGHT_DOC: &str = "(string-trim-right STRING): Return STRING without the \
                 whitespace at its end; the rest stays, the whitespace at its beginning \
                 included. Whitespace is what `string-trim' takes off.\n\n\
                 Example:\n\
                 (string-trim-right \"  a b  \") => \"  a b\"";

/// The one STRING argument, with `trim` taken off it.
///
/// Not `string_op!`: the trims answer a borrowed slice, not a `String`.
fn trimmed<T: LispContext>(
    args: &[LispExp<T>],
    ctx: &T,
    trim: fn(&str) -> &str,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    let text = expect_string(&args[0])?;
    charge(ctx, text.len())?;
    Ok(LispExp::string(trim(text).to_string()))
}

fn primitive_string_trim<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    trimmed(args, ctx, str::trim)
}

fn primitive_string_trim_left<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    trimmed(args, ctx, str::trim_start)
}

fn primitive_string_trim_right<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    trimmed(args, ctx, str::trim_end)
}

const FORMAT_DOC: &str = "(format STRING &rest OBJECTS): Format OBJECTS according to \
                 the directives in STRING and return the result. Supports \
                 %s/%S (display), %d (integer, finite and floor truncated), %f (float),\
                 and %% (literal percent). Signals an error if there are fewer OBJECTS than \
                 directives require.\n\n\
                 Example:\n\
                 (format \"%s is %d\" \"age\" 30) => \"age is 30\"\n\
                 (format \"100%%\")               => \"100%\"";

fn primitive_format<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    some_arguments(args)?;
    let fmt = expect_string(&args[0])?;
    // Room for the text and for the strings and symbols that directives
    // can take, at most one per %; other values grow the result.
    let taken = args[1..].iter().take(fmt.matches('%').count());
    let guess = taken.fold(fmt.len(), |len, arg| match arg {
        LispExp::String(text) | LispExp::Symbol(text) => len.saturating_add(text.len()),
        _ => len,
    });
    let mut result = String::with_capacity(guess);
    let mut arg_idx = 1;
    let mut rest = fmt;

    let next_arg = |idx: &mut usize| -> Result<&LispExp<T>, EvalError<T>> {
        let val = args.get(*idx).ok_or(EvalError::WrongNumberOfArguments {
            expected: *idx + 1,
            got: args.len(),
        })?;
        *idx += 1;
        Ok(val)
    };

    // The text between directives is copied a run at a time.
    while let Some(at) = rest.find('%') {
        result.push_str(&rest[..at]);
        let mut chars = rest[at + 1..].chars();
        let directive = chars.next();
        rest = chars.as_str();
        match directive {
            Some('%') => result.push('%'),
            Some('s') | Some('S') => match next_arg(&mut arg_idx)? {
                // What lisp_display would copy, without the copy.
                LispExp::String(text) | LispExp::Symbol(text) => result.push_str(text),
                other => result.push_str(&lisp_display(other)),
            },
            Some('d') => {
                let value = next_arg(&mut arg_idx)?;
                let number = expect_number(value)?;

                if !number.is_finite() {
                    return Err(EvalError::WrongArgumentType {
                        expected: "finite number for %d".into(),
                        got: value.clone(),
                    });
                }

                let integer = number.trunc();

                if integer == 0.0 {
                    result.push('0');
                } else {
                    result.push_str(&format!("{integer:.0}"));
                }
            }
            Some('f') => {
                result.push_str(&format!("{}", expect_number(next_arg(&mut arg_idx)?)?));
            }
            Some(other) => {
                result.push('%');
                result.push(other);
            }
            None => result.push('%'),
        }
    }
    result.push_str(rest);
    // The size is known only once the directives are filled in.
    charge(ctx, result.len())?;
    Ok(LispExp::string(result))
}

/// Register this module's primitives and Lisp docstrings.
pub(super) fn install<T: LispContext>(into: &Registry<T>) {
    into.function("make-string", primitive_make_string, MAKE_STRING_DOC);
    into.function("concat", primitive_concat, CONCAT_DOC);
    into.function("string-join", primitive_string_join, STRING_JOIN_DOC);
    into.function("string=", primitive_string_eq, STRING_EQ_DOC);
    into.function("string<", primitive_string_lt, STRING_LT_DOC);
    into.function("string-diff", primitive_string_diff, STRING_DIFF_DOC);
    into.function("substring", primitive_substring, SUBSTRING_DOC);
    into.function("upcase", primitive_upcase, UPCASE_DOC);
    into.function("downcase", primitive_downcase, DOWNCASE_DOC);
    into.function("string-trim", primitive_string_trim, STRING_TRIM_DOC);
    into.function(
        "string-trim-left",
        primitive_string_trim_left,
        STRING_TRIM_LEFT_DOC,
    );
    into.function(
        "string-trim-right",
        primitive_string_trim_right,
        STRING_TRIM_RIGHT_DOC,
    );
    into.function("format", primitive_format, FORMAT_DOC);
    into.function(
        "number-to-string",
        primitive_number_to_string,
        NUMBER_TO_STRING_DOC,
    );
    into.function(
        "string-to-number",
        primitive_string_to_number,
        STRING_TO_NUMBER_DOC,
    );
    into.function("symbol-name", primitive_symbol_name, SYMBOL_NAME_DOC);
    into.function("intern", primitive_intern, INTERN_DOC);
    into.function("split-string", primitive_split_string, SPLIT_STRING_DOC);
}
