//! String primitives. Lengths and substring indices count Unicode scalar values, not bytes.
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
    // One unit per character, paid before anything is reserved or written: a
    // budget that cannot pay refuses the request without allocating. A host
    // without metering sets no limit here beyond the reservation.
    charge(ctx, count)?;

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
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    let mut result = String::new();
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
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    Ok(LispExp::boolean(
        expect_string(&args[0])? == expect_string(&args[1])?,
    ))
}

const STRING_LT_DOC: &str = "(string< STRING1 STRING2): Return t if STRING1 sorts before \
                 STRING2 lexicographically, nil otherwise.\n\n\
                 Example:\n\
                 (string< \"abc\" \"abd\") => t\n\
                 (string< \"abd\" \"abc\") => nil";

fn primitive_string_lt<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    Ok(LispExp::boolean(
        expect_string(&args[0])? < expect_string(&args[1])?,
    ))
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
    ctx.consume_fuel(u32::try_from(before.len().saturating_add(after.len())).unwrap_or(u32::MAX))?;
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
                 (exclusive, default the length of STRING). Negative indices \
                 count from the end of STRING. Signals a runtime error if \
                 START is after END.\n\n\
                 Example:\n\
                 (substring \"hello\" 1 3)  => \"el\"\n\
                 (substring \"hello\" -3)   => \"llo\"\n\
                 (substring \"hello\" -3 -1) => \"ll\"";

fn primitive_substring<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    if args.is_empty() || args.len() > 3 {
        return Err(EvalError::WrongNumberOfArguments {
            expected: 2,
            got: args.len(),
        });
    }
    let s = expect_string(&args[0])?;
    // Indices count characters. The slice is cut by byte offsets, so only the
    // result is allocated; in ASCII text a character is a byte.
    let ascii = s.is_ascii();
    let len = if ascii { s.len() } else { s.chars().count() } as i64;
    let normalize = |i: i64| -> i64 { if i < 0 { (len + i).max(0) } else { i.min(len) } };

    let start = if args.len() >= 2 {
        normalize(expect_number(&args[1])? as i64)
    } else {
        0
    };
    let end = if args.len() == 3 {
        normalize(expect_number(&args[2])? as i64)
    } else {
        len
    };
    if start > end {
        return Err(EvalError::RuntimeMessage(
            "Args out of range for substring".into(),
        ));
    }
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

const STRING_TO_NUMBER_DOC: &str = "(string-to-number STRING): Parse STRING as a number and \
                 return it, ignoring leading/trailing whitespace. Returns 0 if \
                 STRING cannot be parsed.\n\n\
                 Example:\n\
                 (string-to-number \"42\")     => 42\n\
                 (string-to-number \"nope\")   => 0";

fn primitive_string_to_number<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    Ok(LispExp::number(
        expect_string(&args[0])?.trim().parse().unwrap_or(0.0),
    ))
}

const SYMBOL_NAME_DOC: &str = "(symbol-name SYMBOL): Return the name of SYMBOL as a \
                 string.\n\n\
                 Example:\n\
                 (symbol-name 'foo) => \"foo\"";

fn primitive_symbol_name<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    if let LispExp::Symbol(s) = &args[0] {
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
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    Ok(LispExp::symbol(expect_string(&args[0])?.to_owned()))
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
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    if args.is_empty() || args.len() > 2 {
        return Err(EvalError::WrongNumberOfArguments {
            expected: 1,
            got: args.len(),
        });
    }
    let s = expect_string(&args[0])?;
    let parts: Vec<LispExp<T>> = if args.len() == 2 {
        let sep = expect_string(&args[1])?;
        if sep.is_empty() {
            s.chars().map(|c| LispExp::string(c.to_string())).collect()
        } else {
            s.split(sep)
                .map(|p| LispExp::string(p.to_string()))
                .collect()
        }
    } else {
        s.split_whitespace()
            .map(|p| LispExp::string(p.to_string()))
            .collect()
    };
    Ok(LispExp::proper_list(parts))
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
    trim: fn(&str) -> &str,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    Ok(LispExp::string(trim(expect_string(&args[0])?).to_string()))
}

fn primitive_string_trim<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    trimmed(args, str::trim)
}

fn primitive_string_trim_left<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    trimmed(args, str::trim_start)
}

fn primitive_string_trim_right<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    trimmed(args, str::trim_end)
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
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    some_arguments(args)?;
    let fmt = expect_string(&args[0])?;
    let mut result = String::new();
    let mut arg_idx = 1;
    let mut chars = fmt.chars();

    let next_arg = |idx: &mut usize| -> Result<&LispExp<T>, EvalError<T>> {
        let val = args.get(*idx).ok_or(EvalError::WrongNumberOfArguments {
            expected: *idx + 1,
            got: args.len(),
        })?;
        *idx += 1;
        Ok(val)
    };

    while let Some(c) = chars.next() {
        if c == '%' {
            match chars.next() {
                Some('%') => result.push('%'),
                Some('s') | Some('S') => {
                    result.push_str(&lisp_display(next_arg(&mut arg_idx)?));
                }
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
        } else {
            result.push(c);
        }
    }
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
