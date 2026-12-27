//! String primitives. Lengths and substring indices count Unicode scalar values, not bytes.
//!
//! Fuel: one unit per byte of the strings a primitive receives, paid before
//! the work. `make-string` and `format`, whose result can be much larger than
//! their arguments, pay for the bytes of the result instead, and
//! `string-replace` pays for both.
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

pub(super) fn primitive_string_eq<T: LispContext>(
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

pub(super) fn primitive_string_lt<T: LispContext>(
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

pub(super) fn primitive_substring<T: LispContext>(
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
    let LispExp::String(s) = &args[0] else {
        return Err(expect_string(&args[0]).expect_err("it is not a string"));
    };
    // Indices count characters. The slice is cut by byte offsets, so only the
    // result is allocated.
    let (len, read) = characters::count(s);
    charge(ctx, read)?;
    let len = len as f64;
    // An absent or nil index takes its default; a negative one counts from
    // the end. Integers only, as in Emacs.
    let index = |position: usize, default: f64| -> Result<f64, EvalError<T>> {
        let Some(value) = args.get(position).filter(|value| !value.is_nil()) else {
            return Ok(default);
        };
        let n = expect_integer(value)?;
        Ok(if n < 0.0 { len + n } else { n })
    };
    let start = index(1, 0.0)?;
    let end = index(2, len)?;
    if !(0.0 <= start && start <= end && end <= len) {
        let argument = |position: usize| args.get(position).cloned().unwrap_or_else(LispExp::nil);
        return Err(out_of_range(vec![
            args[0].clone(),
            argument(1),
            argument(2),
        ]));
    }
    let place = |index: f64| {
        let (place, read) = characters::position(s, index as usize);
        (place.expect("it is inside, or at the end"), read)
    };
    let ((start, before), (end, after)) = (place(start), place(end));
    // A short string is read once, and paid for above. In a long one, the way
    // to the slice was read, and the slice is copied.
    if read != s.len() {
        charge(ctx, before + after + (end - start))?;
    }
    Ok(LispExp::string(s[start..end].to_string()))
}

const STRING_PREFIX_P_DOC: &str = "(string-prefix-p PREFIX STRING): Return t if STRING begins \
                 with PREFIX, nil otherwise. Every string begins with \"\".\n\n\
                 Example:\n\
                 (string-prefix-p \"foo\" \"foobar\") => t";

const STRING_SUFFIX_P_DOC: &str = "(string-suffix-p SUFFIX STRING): Return t if STRING ends \
                 with SUFFIX, nil otherwise. Every string ends with \"\".\n\n\
                 Example:\n\
                 (string-suffix-p \".rs\" \"main.rs\") => t";

/// A primitive asking whether its first argument, a string, is found at one
/// end of its second.
macro_rules! affix_test {
    ($name:ident, $method:ident) => {
        fn $name<T: LispContext>(
            args: &[LispExp<T>],
            _env: Arc<Env<T>>,
            ctx: &T,
        ) -> Result<LispExp<T>, EvalError<T>> {
            exact_arity(args, 2)?;
            let (affix, string) = (expect_string(&args[0])?, expect_string(&args[1])?);
            charge(ctx, affix.len())?;
            Ok(LispExp::boolean(string.$method(affix)))
        }
    };
}

affix_test!(primitive_string_prefix_p, starts_with);
affix_test!(primitive_string_suffix_p, ends_with);

const STRING_SEARCH_DOC: &str = "(string-search NEEDLE STRING &optional START): Return the index \
                 of the first character of the first occurrence of NEEDLE in STRING, or \
                 nil when there is none. NEEDLE is literal text, and case counts. The \
                 search begins at the index START, 0 when it is omitted or nil; the \
                 answer still counts from the beginning of STRING.\n\n\
                 START outside STRING signals args-out-of-range with data \
                 (STRING START).\n\n\
                 Example:\n\
                 (string-search \"b\" \"abcabc\")   => 1\n\
                 (string-search \"b\" \"abcabc\" 2) => 4\n\
                 (string-search \"z\" \"abcabc\")   => nil";

fn primitive_string_search<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    arity_between(args, 2, 3)?;
    let (needle, string) = (expect_string(&args[0])?, expect_string(&args[1])?);
    charge(ctx, needle.len() + string.len())?;
    let from = match args.get(2).filter(|start| !start.is_nil()) {
        None => 0,
        Some(start) => {
            // The byte offset of character START; one past the last is the end.
            let index = expect_integer(start)?;
            let mut offsets = string
                .char_indices()
                .map(|(at, _)| at)
                .chain([string.len()]);
            let offset = if index < 0.0 {
                None
            } else {
                offsets.nth(index as usize)
            };
            offset.ok_or_else(|| out_of_range(vec![args[1].clone(), start.clone()]))?
        }
    };
    Ok(match string[from..].find(needle) {
        Some(at) => LispExp::number(string[..from + at].chars().count() as f64),
        None => LispExp::nil(),
    })
}

const STRING_REPLACE_DOC: &str = "(string-replace FROM TO STRING): Return STRING with TO in place \
                 of each occurrence of FROM. Both are literal text, and case counts. \
                 Occurrences are found from left to right and do not overlap; what TO \
                 puts in is not searched again. An empty FROM signals \
                 wrong-length-argument, as in Emacs.\n\n\
                 Example:\n\
                 (string-replace \"::\" \"/\" \"a::b::c\") => \"a/b/c\"";

fn primitive_string_replace<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 3)?;
    let (from, to) = (expect_string(&args[0])?, expect_string(&args[1])?);
    let string = expect_string(&args[2])?;
    if from.is_empty() {
        return Err(EvalError::Signal {
            symbol: LispExp::symbol("wrong-length-argument".into()),
            data: LispExp::proper_list(vec![LispExp::number(0.0)]),
        });
    }
    charge(ctx, from.len() + string.len())?;
    let found = string.matches(from).count();
    if found == 0 {
        return Ok(args[2].clone());
    }
    // The size is known before anything is copied, and paid for: a long TO
    // can make a result much larger than the arguments.
    let too_large = || EvalError::RuntimeMessage("string-replace: the result is too large".into());
    let capacity = to
        .len()
        .checked_mul(found)
        .and_then(|added| added.checked_add(string.len() - found * from.len()))
        .ok_or_else(too_large)?;
    charge(ctx, capacity)?;
    let mut result = String::new();
    result
        .try_reserve_exact(capacity)
        .map_err(|_| too_large())?;
    for (index, piece) in string.split(from).enumerate() {
        if index > 0 {
            result.push_str(to);
        }
        result.push_str(piece);
    }
    Ok(LispExp::string(result))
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

const INTERN_SOFT_DOC: &str = "(intern-soft NAME): Return the symbol named NAME, a string or a \
                 symbol, if one exists, and nil otherwise, without making one. A symbol \
                 exists once something has used its name: the reader, `intern', a binding. \
                 One that nothing uses any more can be forgotten, as `intern' says.\n\n\
                 Example:\n\
                 (intern-soft \"car\")              => car\n\
                 (intern-soft \"no-such-name-yet\") => nil";

fn primitive_intern_soft<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    // Every symbol here is interned, so a symbol answers for itself.
    if let LispExp::Symbol(_) = &args[0] {
        return Ok(args[0].clone());
    }
    let name = expect_string(&args[0])?;
    charge(ctx, name.len())?;
    Ok(match crate::lispexp::find_interned(name) {
        Some(found) => LispExp::Symbol(found),
        None => LispExp::nil(),
    })
}

/// How many symbols `gensym` has made, for the number in the next name.
static GENSYM_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

const GENSYM_DOC: &str = "(gensym &optional PREFIX): Return a new symbol, named PREFIX, \"g\" \
                 when it is omitted or nil, followed by a counter that every call \
                 increases. Symbols here are always interned, so the name is one that no \
                 symbol has yet: a name already in use is skipped. The counter is the \
                 process's, not a variable `gensym-counter'.\n\n\
                 Example:\n\
                 (gensym)     => g0\n\
                 (gensym \"x\") => x1";

fn primitive_gensym<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    arity_between(args, 0, 1)?;
    let prefix = match args.first() {
        None => "g",
        Some(nil) if nil.is_nil() => "g",
        Some(LispExp::String(text) | LispExp::Symbol(text)) => text.as_str(),
        Some(other) => {
            return Err(EvalError::WrongArgumentType {
                expected: "String or symbol".into(),
                got: other.clone(),
            });
        }
    };
    loop {
        let n = GENSYM_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = format!("{prefix}{n}");
        charge(ctx, name.len())?;
        if crate::lispexp::find_interned(&name).is_none() {
            return Ok(LispExp::symbol(name));
        }
    }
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

const FORMAT_DOC: &str = "(format STRING &rest OBJECTS): Return STRING with each directive \
                 replaced by the next of OBJECTS, written as it asks. Signals an error if \
                 there are fewer OBJECTS than directives.\n\n\
                 %s and %S show any value; %d is a number without its fraction; %x and %X \
                 are the same in hexadecimal, with small or capital letters; %f is a \
                 number with its fraction; %% is a percent sign.\n\n\
                 Between the % and the letter there can be, in this order: `-' to fill on \
                 the right, or `0' to fill a number with zeros; a width, the fewest \
                 characters to take, filled with spaces; and for %s, %S and %f a \
                 precision, a `.' and a number: the most characters of %s, the digits \
                 after the point of %f. Anything else after a % is left as it is.\n\n\
                 Example:\n\
                 (format \"%s is %d\" \"age\" 30)     => \"age is 30\"\n\
                 (format \"%-6s|%5d|\" \"ab\" 42)   => \"ab    |   42|\"\n\
                 (format \"#%02x %.2f\" 10 (/ 2 3)) => \"#0a 0.67\"\n\
                 (format \"100%%\")                 => \"100%\"";

/// What stands between the `%` of a directive and its letter.
#[derive(Default)]
struct Layout {
    /// `-`: fill on the right.
    left: bool,
    /// `0`: fill a number with zeros, after its sign.
    zeros: bool,
    width: usize,
    precision: Option<usize>,
}

/// Read a directive off `text`, which follows its `%`: its layout, its letter
/// and the text after it. None when what is there is not a directive.
fn read_directive(text: &str) -> Option<(Layout, char, &str)> {
    let mut layout = Layout::default();
    let digits = |text: &str| text.bytes().take_while(u8::is_ascii_digit).count();
    // Too many digits for a usize ask for more than any limit allows.
    let number = |digits: &str| digits.parse().unwrap_or(usize::MAX);

    let mut rest = text;
    while let Some(flag @ (b'-' | b'0')) = rest.bytes().next() {
        layout.left |= flag == b'-';
        layout.zeros |= flag == b'0';
        rest = &rest[1..];
    }
    let width = digits(rest);
    if width > 0 {
        layout.width = number(&rest[..width]);
        rest = &rest[width..];
    }
    if let Some(after) = rest.strip_prefix('.') {
        let precision = digits(after);
        layout.precision = Some(match precision {
            0 => 0,
            _ => number(&after[..precision]),
        });
        rest = &after[precision..];
    }
    let letter = rest.chars().next()?;
    let known = match letter {
        's' | 'S' | 'f' => true,
        'd' | 'x' | 'X' => layout.precision.is_none(),
        // Only a bare `%%` is a percent sign.
        '%' => rest.len() == text.len(),
        _ => false,
    };
    known.then(|| (layout, letter, &rest[letter.len_utf8()..]))
}

/// The most a width or a precision can ask for: past what a line of text can
/// use, and within what `write!` accepts.
const WIDEST_FIELD: usize = 10_000;

pub(super) fn primitive_format<T: LispContext>(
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
    // Bytes of filling, which are paid for as they are added.
    let mut filled = 0;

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
        rest = &rest[at + 1..];
        let Some((mut layout, letter, after)) = read_directive(rest) else {
            result.push('%');
            continue;
        };
        rest = after;
        if letter == '%' {
            result.push('%');
            continue;
        }
        if layout.width.max(layout.precision.unwrap_or(0)) > WIDEST_FIELD {
            return Err(EvalError::RuntimeMessage(format!(
                "format: a width or a precision is over {WIDEST_FIELD}"
            )));
        }
        let value = next_arg(&mut arg_idx)?;
        let start = result.len();
        if matches!(letter, 's' | 'S') {
            layout.zeros = false;
            match value {
                // What lisp_display would copy, without the copy.
                LispExp::String(text) | LispExp::Symbol(text) => result.push_str(text),
                other => result.push_str(&lisp_display(other)),
            }
            let most = layout.precision.unwrap_or(usize::MAX);
            if let Some((end, _)) = result[start..].char_indices().nth(most) {
                result.truncate(start + end);
            }
        } else {
            write_number(&mut result, letter, &mut layout, value)?;
        }

        if layout.width == 0 {
            continue;
        }
        let missing = layout.width.saturating_sub(result[start..].chars().count());
        charge(ctx, missing)?;
        filled += missing;
        let (at, fill) = if layout.left {
            (result.len(), " ")
        } else if layout.zeros {
            (start + usize::from(result[start..].starts_with('-')), "0")
        } else {
            (start, " ")
        };
        result.insert_str(at, &fill.repeat(missing));
    }
    result.push_str(rest);
    // The size is known only once the directives are filled in.
    charge(ctx, result.len() - filled)?;
    Ok(LispExp::string(result))
}

/// Add the number `value` to `result` as the directive `letter` writes it.
fn write_number<T: LispContext>(
    result: &mut String,
    letter: char,
    layout: &mut Layout,
    value: &LispExp<T>,
) -> Result<(), EvalError<T>> {
    let number = expect_number(value)?;
    if letter == 'f' {
        // Zeros before inf or NaN would not read as a number.
        layout.zeros &= number.is_finite();
        match layout.precision {
            Some(digits) => result.push_str(&format!("{number:.digits$}")),
            None => result.push_str(&format!("{number}")),
        }
        return Ok(());
    }

    let integer = number.trunc();
    let refused = |expected: &str| EvalError::WrongArgumentType {
        expected: expected.into(),
        got: value.clone(),
    };
    if !integer.is_finite() {
        return Err(refused(&format!("finite number for %{letter}")));
    }
    if integer == 0.0 {
        // Not "-0", which is what a small negative number truncates to.
        result.push('0');
    } else if letter == 'd' {
        result.push_str(&format!("{integer:.0}"));
    } else {
        // Every f64 below 2^128 is exact as a u128.
        if integer.abs() >= 2f64.powi(128) {
            return Err(refused(&format!("number below 2^128 for %{letter}")));
        }
        if integer < 0.0 {
            result.push('-');
        }
        let bits = integer.abs() as u128;
        result.push_str(&if letter == 'x' {
            format!("{bits:x}")
        } else {
            format!("{bits:X}")
        });
    }
    Ok(())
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
    into.function(
        "string-prefix-p",
        primitive_string_prefix_p,
        STRING_PREFIX_P_DOC,
    );
    into.function(
        "string-suffix-p",
        primitive_string_suffix_p,
        STRING_SUFFIX_P_DOC,
    );
    into.function("string-search", primitive_string_search, STRING_SEARCH_DOC);
    into.function(
        "string-replace",
        primitive_string_replace,
        STRING_REPLACE_DOC,
    );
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
    into.function("intern-soft", primitive_intern_soft, INTERN_SOFT_DOC);
    into.function("gensym", primitive_gensym, GENSYM_DOC);
    into.function("split-string", primitive_split_string, SPLIT_STRING_DOC);
}
