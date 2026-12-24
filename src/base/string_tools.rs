//! The string functions of Emacs that need neither regular expressions nor
//! the width of characters on a screen: tests, lines, prefixes, reversal,
//! characters as codes, comparisons as versions and by part, distance, and
//! capitals.
//!
//! None changes its argument. Fuel: one unit per byte read or written, as
//! the other string functions pay.
use super::*;

/// The code of C, as Emacs gives a character.
fn code<T: LispContext>(c: char) -> LispExp<T> {
    LispExp::number(f64::from(u32::from(c)))
}

const STRING_EMPTY_P_DOC: &str = "(string-empty-p STRING): Return t if STRING is the empty \
                 string, and nil otherwise. A symbol is taken by its name, as Emacs takes \
                 it, so (string-empty-p nil) is nil.\n\n\
                 Example:\n\
                 (string-empty-p \"\")  => t\n\
                 (string-empty-p \" \") => nil";

fn primitive_string_empty_p<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    _ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    Ok(LispExp::boolean(text_of(&args[0])?.is_empty()))
}

const STRING_BLANK_P_DOC: &str = "(string-blank-p STRING): Return 0 if STRING holds nothing but \
                 spaces, tabs, newlines and carriage returns, the empty string included, \
                 and nil otherwise: 0 as Emacs returns it, where the match begins.\n\n\
                 Example:\n\
                 (string-blank-p \" \\t\\n\") => 0\n\
                 (string-blank-p \" a\")   => nil";

fn primitive_string_blank_p<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    let text = expect_string(&args[0])?;
    charge(ctx, text.len())?;
    Ok(
        if text
            .bytes()
            .all(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
        {
            LispExp::number(0.0)
        } else {
            LispExp::nil()
        },
    )
}

const STRING_LINES_DOC: &str = "(string-lines STRING &optional OMIT-NULLS KEEP-NEWLINES): Return \
                 the lines of STRING, a list of strings, without their newlines; a newline \
                 at the very end does not begin another, empty, line, and \"\" gives (\"\"). \
                 With OMIT-NULLS, the empty lines are left out, also those that are only a \
                 newline under KEEP-NEWLINES; with KEEP-NEWLINES, each line keeps the \
                 newline that ends it.\n\n\
                 Example:\n\
                 (string-lines \"a\\nb\\n\")      => (\"a\" \"b\")\n\
                 (string-lines \"a\\n\\nb\" t)    => (\"a\" \"b\")\n\
                 (string-lines \"a\\nb\" nil t)  => (\"a\\n\" \"b\")";

fn primitive_string_lines<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    arity_between(args, 1, 3)?;
    let text = expect_string(&args[0])?;
    let omit_nulls = args.get(1).is_some_and(LispExp::is_truthy);
    let keep_newlines = args.get(2).is_some_and(LispExp::is_truthy);
    charge(ctx, text.len())?;
    if text.is_empty() {
        return Ok(if omit_nulls {
            LispExp::nil()
        } else {
            LispExp::proper_list(vec![LispExp::string(String::new())])
        });
    }
    // As subr.el walks it: each newline ends a line, and what follows the
    // last one is a line only when it is not empty.
    let mut lines = Vec::new();
    let mut start = 0;
    while start < text.len() {
        match text[start..].find('\n') {
            None => {
                lines.push(LispExp::string(text[start..].to_string()));
                start = text.len();
            }
            Some(at) => {
                let newline = start + at;
                let end = if keep_newlines { newline + 1 } else { newline };
                // A line with nothing before its newline is null, kept
                // newline or not.
                if !(omit_nulls && newline == start) {
                    lines.push(LispExp::string(text[start..end].to_string()));
                }
                start = newline + 1;
            }
        }
    }
    Ok(LispExp::proper_list(lines))
}

const STRING_REMOVE_PREFIX_DOC: &str = "(string-remove-prefix PREFIX STRING): Return STRING \
                 without PREFIX at its beginning, or STRING itself when it does not begin \
                 with PREFIX.\n\n\
                 Example:\n\
                 (string-remove-prefix \"foo-\" \"foo-bar\") => \"bar\"";

fn primitive_string_remove_prefix<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let (prefix, text) = (expect_string(&args[0])?, expect_string(&args[1])?);
    charge(ctx, prefix.len())?;
    Ok(match text.strip_prefix(prefix) {
        Some(rest) => {
            charge(ctx, rest.len())?;
            LispExp::string(rest.to_string())
        }
        None => args[1].clone(),
    })
}

const STRING_REMOVE_SUFFIX_DOC: &str = "(string-remove-suffix SUFFIX STRING): Return STRING \
                 without SUFFIX at its end, or STRING itself when it does not end with \
                 SUFFIX.\n\n\
                 Example:\n\
                 (string-remove-suffix \".el\" \"init.el\") => \"init\"";

fn primitive_string_remove_suffix<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let (suffix, text) = (expect_string(&args[0])?, expect_string(&args[1])?);
    charge(ctx, suffix.len())?;
    Ok(match text.strip_suffix(suffix) {
        Some(rest) => {
            charge(ctx, rest.len())?;
            LispExp::string(rest.to_string())
        }
        None => args[1].clone(),
    })
}

const STRING_REVERSE_DOC: &str = "(string-reverse STRING): Return STRING with its characters in \
                 the opposite order, as `reverse' gives it.\n\n\
                 Example:\n\
                 (string-reverse \"abc\") => \"cba\"";

fn primitive_string_reverse<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    let text = expect_string(&args[0])?;
    charge(ctx, text.len())?;
    Ok(LispExp::string(text.chars().rev().collect()))
}

const STRING_TO_LIST_DOC: &str = "(string-to-list STRING): Return the list of the codes of \
                 STRING's characters, as Emacs gives characters.\n\n\
                 Example:\n\
                 (string-to-list \"ab\") => (97 98)";

fn primitive_string_to_list<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    let text = expect_string(&args[0])?;
    charge(ctx, text.len())?;
    Ok(LispExp::proper_list(text.chars().map(code).collect()))
}

const STRING_TO_VECTOR_DOC: &str = "(string-to-vector STRING): Return the vector of the codes \
                 of STRING's characters.\n\n\
                 Example:\n\
                 (string-to-vector \"ab\") => [97 98]";

fn primitive_string_to_vector<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    let text = expect_string(&args[0])?;
    charge(ctx, text.len())?;
    Ok(LispExp::vec(text.chars().map(code).collect()))
}

/// The text of a string argument, or a symbol's name, as Emacs's string
/// comparisons take either.
fn text_of<T: LispContext>(value: &LispExp<T>) -> Result<&str, EvalError<T>> {
    match value {
        LispExp::String(text) | LispExp::Symbol(text) => Ok(text),
        other => Err(EvalError::WrongArgumentType {
            expected: "String or symbol".into(),
            got: other.clone(),
        }),
    }
}

/// The length of the part of S, a file name, before its suffixes: the
/// longest run at its end of `.` followed by a letter or `~` and then
/// letters, digits and `~`, as gnulib's `file_prefixlen` finds it.
fn file_prefix_length(s: &[u8]) -> usize {
    let n = s.len();
    let mut prefix = 0;
    let mut i = 0;
    while i < n {
        i += 1;
        prefix = i;
        while i + 1 < n && s[i] == b'.' && (s[i + 1].is_ascii_alphabetic() || s[i + 1] == b'~') {
            i += 2;
            while i < n && (s[i].is_ascii_alphanumeric() || s[i] == b'~') {
                i += 1;
            }
        }
    }
    prefix
}

/// How the byte of S at POS sorts in a version: a digit as 0, a letter as
/// itself, `~` before anything, the end of S after `~`, the rest after the
/// letters.
fn version_order(s: &[u8], pos: usize) -> i32 {
    match s.get(pos) {
        None => -1,
        Some(c) if c.is_ascii_digit() => 0,
        Some(c) if c.is_ascii_alphabetic() => i32::from(*c),
        Some(b'~') => -2,
        Some(c) => i32::from(*c) + 256,
    }
}

/// Debian's comparison of two versions, as gnulib's `verrevcmp`: the parts
/// that are not digits by `version_order`, the runs of digits by their
/// value.
fn version_compare(a: &[u8], b: &[u8]) -> i32 {
    let digit = |s: &[u8], at: usize| s.get(at).is_some_and(u8::is_ascii_digit);
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        let mut first_diff = 0;
        while (i < a.len() && !digit(a, i)) || (j < b.len() && !digit(b, j)) {
            let (ac, bc) = (version_order(a, i), version_order(b, j));
            if ac != bc {
                return ac - bc;
            }
            i += 1;
            j += 1;
        }
        while a.get(i) == Some(&b'0') {
            i += 1;
        }
        while b.get(j) == Some(&b'0') {
            j += 1;
        }
        while digit(a, i) && digit(b, j) {
            if first_diff == 0 {
                first_diff = i32::from(a[i]) - i32::from(b[j]);
            }
            i += 1;
            j += 1;
        }
        if digit(a, i) {
            return 1;
        }
        if digit(b, j) {
            return -1;
        }
        if first_diff != 0 {
            return first_diff;
        }
    }
    0
}

/// gnulib's `filenvercmp`, which Emacs's `string-version-lessp` calls: the
/// empty name first, then "." and ".." and the other names that begin with
/// a dot, then the names without their suffixes, then the whole names.
fn file_version_compare(a: &[u8], b: &[u8]) -> i32 {
    if a.is_empty() {
        return -i32::from(!b.is_empty());
    }
    if b.is_empty() {
        return 1;
    }
    if a[0] == b'.' {
        if b[0] != b'.' {
            return -1;
        }
        let (adot, bdot) = (a.len() == 1, b.len() == 1);
        if adot {
            return -i32::from(!bdot);
        }
        if bdot {
            return 1;
        }
        let (adotdot, bdotdot) = (a == b"..", b == b"..");
        if adotdot {
            return -i32::from(!bdotdot);
        }
        if bdotdot {
            return 1;
        }
    } else if b[0] == b'.' {
        return 1;
    }
    let (ap, bp) = (file_prefix_length(a), file_prefix_length(b));
    let result = version_compare(&a[..ap], &b[..bp]);
    if result != 0 || (ap == a.len() && bp == b.len()) {
        result
    } else {
        version_compare(a, b)
    }
}

const STRING_VERSION_LESSP_DOC: &str = "(string-version-lessp STRING1 STRING2): Return t if \
                 STRING1 sorts before STRING2 as names with versions, as Emacs sorts them: \
                 runs of digits compare by their value, leading zeros ignored, so \
                 \"foo2.png\" comes before \"foo12.png\"; a `~' comes before anything, even \
                 the end; the suffixes, such as \".tar.gz\", count only when the rest is \
                 the same. Case counts. Symbols are taken by their names.\n\n\
                 Example:\n\
                 (string-version-lessp \"foo2.png\" \"foo12.png\") => t\n\
                 (string-version-lessp \"1.0~rc1\" \"1.0\")        => t";

fn primitive_string_version_lessp<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    let (a, b) = (text_of(&args[0])?, text_of(&args[1])?);
    charge(ctx, 2 * (a.len() + b.len()))?;
    Ok(LispExp::boolean(
        file_version_compare(a.as_bytes(), b.as_bytes()) < 0,
    ))
}

/// The characters of the string at ARGS[AT] from the index at AT + 1 to
/// the one at AT + 2, as Emacs's `compare-strings` takes them: nil is the
/// beginning or the end, a negative index counts from the end, and an END
/// past the string is its length. Outside it signals args-out-of-range
/// with the string, START and END.
fn part<T: LispContext>(
    args: &[LispExp<T>],
    at: usize,
    fold: bool,
    ctx: &T,
) -> Result<Vec<char>, EvalError<T>> {
    let text = expect_string(&args[at])?;
    charge(ctx, text.len())?;
    let chars: Vec<char> = text.chars().collect();
    let length = chars.len() as f64;
    let index = |value: &LispExp<T>| match value {
        nil if nil.is_nil() => Ok(None),
        n => expect_integer(n).map(Some),
    };
    let end = index(&args[at + 2])?.map(|n| n.min(length));
    let start = index(&args[at + 1])?;
    let counted = |n: f64| if n < 0.0 { length + n } else { n };
    let from = start.map_or(0.0, counted);
    let to = end.map_or(length, counted);
    if !(0.0 <= from && from <= to && to <= length) {
        let shown = end.map_or_else(LispExp::nil, LispExp::number);
        return Err(out_of_range(vec![
            args[at].clone(),
            args[at + 1].clone(),
            shown,
        ]));
    }
    Ok(chars[from as usize..to as usize]
        .iter()
        .map(|c| {
            if fold {
                c.to_uppercase().next().unwrap_or(*c)
            } else {
                *c
            }
        })
        .collect())
}

const COMPARE_STRINGS_DOC: &str = "(compare-strings STR1 START1 END1 STR2 START2 END2 &optional \
                 IGNORE-CASE): Compare the characters of STR1 from START1 up to END1 with \
                 those of STR2 from START2 up to END2: a START of nil is 0, an END of nil \
                 or past the string its length, and a negative index counts from the end. \
                 Return t if they are the same; otherwise 1 plus the number of characters \
                 that matched at their beginning, negative when the part of STR1 sorts \
                 first. With IGNORE-CASE, case is ignored. An index outside its string, or \
                 a START past its END, signals args-out-of-range.\n\n\
                 Example:\n\
                 (compare-strings \"abc\" nil nil \"abd\" nil nil) => -3\n\
                 (compare-strings \"ABC\" 0 2 \"abx\" 0 2 t)    => t";

fn primitive_compare_strings<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    arity_between(args, 6, 7)?;
    let fold = args.get(6).is_some_and(LispExp::is_truthy);
    let (a, b) = (part(args, 0, fold, ctx)?, part(args, 3, fold, ctx)?);
    let same = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    Ok(match (a.get(same), b.get(same)) {
        (None, None) => LispExp::t(),
        (x, y) => {
            let before = match (x, y) {
                (None, _) => true,
                (_, None) => false,
                (Some(x), Some(y)) => x < y,
            };
            let n = (same + 1) as f64;
            LispExp::number(if before { -n } else { n })
        }
    })
}

const STRING_DISTANCE_DOC: &str = "(string-distance STRING1 STRING2 &optional BYTECOMPARE): \
                 Return the Levenshtein distance between STRING1 and STRING2: the fewest \
                 characters to insert, delete or replace to turn one into the other. With \
                 BYTECOMPARE non-nil, bytes are counted instead of characters.\n\n\
                 Example:\n\
                 (string-distance \"kitten\" \"sitting\") => 3";

/// The Levenshtein distance between A and B, one row at a time, charging
/// one unit of fuel per 16 cells of the table.
fn distance<T: LispContext, C: PartialEq>(
    a: &[C],
    b: &[C],
    ctx: &T,
) -> Result<usize, EvalError<T>> {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        charge(ctx, 1 + b.len() / 16)?;
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = if x == y {
                diagonal
            } else {
                1 + diagonal.min(above).min(row[j])
            };
            diagonal = above;
        }
    }
    Ok(row[b.len()])
}

fn primitive_string_distance<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    arity_between(args, 2, 3)?;
    let (a, b) = (expect_string(&args[0])?, expect_string(&args[1])?);
    let found = if args.get(2).is_some_and(LispExp::is_truthy) {
        distance(a.as_bytes(), b.as_bytes(), ctx)?
    } else {
        let chars = |s: &str| s.chars().collect::<Vec<_>>();
        distance(&chars(a), &chars(b), ctx)?
    };
    Ok(LispExp::number(found as f64))
}

/// TEXT with the first character of each word in capitals, and the rest
/// in small letters too when LOWER_REST. A word is a run of letters and
/// digits.
fn with_initials(text: &str, lower_rest: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_word = false;
    for c in text.chars() {
        if c.is_alphanumeric() {
            if in_word {
                if lower_rest {
                    out.extend(c.to_lowercase());
                } else {
                    out.push(c);
                }
            } else {
                out.extend(c.to_uppercase());
            }
            in_word = true;
        } else {
            out.push(c);
            in_word = false;
        }
    }
    out
}

/// A string ARG through `with_initials`, or a character code's capital.
fn initials<T: LispContext>(
    arg: &LispExp<T>,
    lower_rest: bool,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    match arg {
        LispExp::Number(_) => {
            let c = super::sequences::character(arg)?;
            Ok(code(c.to_uppercase().next().unwrap_or(c)))
        }
        other => {
            let text = expect_string(other)?;
            charge(ctx, text.len())?;
            Ok(LispExp::string(with_initials(text, lower_rest)))
        }
    }
}

const CAPITALIZE_DOC: &str = "(capitalize OBJECT): Return OBJECT, a string, with each word \
                 beginning with a capital letter and the rest of it in small letters; a \
                 word is a run of letters and digits. OBJECT can also be a character code, \
                 whose capital is returned.\n\n\
                 Example:\n\
                 (capitalize \"THE 77TH-HATTED cat\") => \"The 77th-Hatted Cat\"";

fn primitive_capitalize<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    initials(&args[0], true, ctx)
}

const UPCASE_INITIALS_DOC: &str = "(upcase-initials OBJECT): Return OBJECT, a string, with the \
                 first letter of each word in capitals and the rest as it was; a word is a \
                 run of letters and digits. OBJECT can also be a character code, whose \
                 capital is returned.\n\n\
                 Example:\n\
                 (upcase-initials \"the CAT in hAt\") => \"The CAT In HAt\"";

fn primitive_upcase_initials<T: LispContext>(
    args: &[LispExp<T>],
    _env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 1)?;
    initials(&args[0], false, ctx)
}

const STRING_EQUAL_DOC: &str = "(string-equal STRING1 STRING2): The same as `string=': t if \
                 STRING1 and STRING2 have the same contents, nil otherwise.\n\n\
                 Example:\n\
                 (string-equal \"foo\" \"foo\") => t";

const STRING_GREATERP_DOC: &str = "(string-greaterp STRING1 STRING2): Return t if STRING1 sorts \
                 after STRING2 lexicographically: (string< STRING2 STRING1).\n\n\
                 Example:\n\
                 (string-greaterp \"b\" \"a\") => t";

fn primitive_string_greaterp<T: LispContext>(
    args: &[LispExp<T>],
    env: Arc<Env<T>>,
    ctx: &T,
) -> Result<LispExp<T>, EvalError<T>> {
    exact_arity(args, 2)?;
    strings::primitive_string_lt(&[args[1].clone(), args[0].clone()], env, ctx)
}

const SUBSTRING_NO_PROPERTIES_DOC: &str = "(substring-no-properties STRING &optional FROM TO): \
                 The same as `substring': strings have no text properties here.\n\n\
                 Example:\n\
                 (substring-no-properties \"hello\" 1 3) => \"el\"";

/// Register this module's primitives and Lisp docstrings.
pub(super) fn install<T: LispContext>(into: &Registry<T>) {
    into.function(
        "string-empty-p",
        primitive_string_empty_p,
        STRING_EMPTY_P_DOC,
    );
    into.function(
        "string-blank-p",
        primitive_string_blank_p,
        STRING_BLANK_P_DOC,
    );
    into.function("string-lines", primitive_string_lines, STRING_LINES_DOC);
    into.function(
        "string-remove-prefix",
        primitive_string_remove_prefix,
        STRING_REMOVE_PREFIX_DOC,
    );
    into.function(
        "string-remove-suffix",
        primitive_string_remove_suffix,
        STRING_REMOVE_SUFFIX_DOC,
    );
    into.function(
        "string-reverse",
        primitive_string_reverse,
        STRING_REVERSE_DOC,
    );
    into.function(
        "string-to-list",
        primitive_string_to_list,
        STRING_TO_LIST_DOC,
    );
    into.function(
        "string-to-vector",
        primitive_string_to_vector,
        STRING_TO_VECTOR_DOC,
    );
    into.function(
        "string-version-lessp",
        primitive_string_version_lessp,
        STRING_VERSION_LESSP_DOC,
    );
    into.function(
        "compare-strings",
        primitive_compare_strings,
        COMPARE_STRINGS_DOC,
    );
    into.function(
        "string-distance",
        primitive_string_distance,
        STRING_DISTANCE_DOC,
    );
    into.function("capitalize", primitive_capitalize, CAPITALIZE_DOC);
    into.function(
        "upcase-initials",
        primitive_upcase_initials,
        UPCASE_INITIALS_DOC,
    );
    into.function(
        "string-equal",
        strings::primitive_string_eq,
        STRING_EQUAL_DOC,
    );
    into.function(
        "string-greaterp",
        primitive_string_greaterp,
        STRING_GREATERP_DOC,
    );
    into.function(
        "substring-no-properties",
        strings::primitive_substring,
        SUBSTRING_NO_PROPERTIES_DOC,
    );
}
