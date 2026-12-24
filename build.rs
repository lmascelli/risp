//! Writes `risp_module.h`, the header of the modules in C: the text of
//! `src/module/risp_module.h.in` with the functions of `src/module/table.rs`,
//! the table that the library itself is compiled from.
//!
//! The header goes in `OUT_DIR`, where `risp::module::HEADER` takes it. When
//! risp is built in its own directory, and not for a program that uses it,
//! the copy in `include/`, for who writes C, is brought up to date too. The
//! repository has that copy: when it changes, it is to be committed.
use std::ffi::{c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::{env, fs};

const TEMPLATE: &str = include_str!("src/module/risp_module.h.in");

/// The copy of the header that the repository carries.
const COPY: &str = "include/risp_module.h";

/// A function of the table, as the header declares it.
struct Row {
    doc: &'static [&'static str],
    name: &'static str,
    /// The name and the C type of each, after the `risp_env`.
    arguments: &'static [(&'static str, &'static str)],
    answer: &'static str,
}

/// Makes the rows of the table what the header is written from.
macro_rules! api {
    ($(
        $(#[doc = $doc:literal])+
        fn $name:ident($($argument:ident: $type:ty),* $(,)?) -> $answer:ty;
    )+) => {
        pub(super) const ROWS: &[Row] = &[$(Row {
            doc: &[$($doc),+],
            name: stringify!($name),
            arguments: &[$((stringify!($argument), <$type as CType>::NAME)),*],
            answer: <$answer as CType>::NAME,
        }),+];
    };
}

#[path = "src/module/table.rs"]
mod table;

// The types of the table that risp makes: here they are only names.
struct Value;
struct Function;
struct Finalizer;

/// How C spells a type of the table.
trait CType {
    const NAME: &'static str;
}

macro_rules! c_types {
    ($($type:ty => $name:literal),+ $(,)?) => {
        $(impl CType for $type {
            const NAME: &'static str = $name;
        })+
    };
}

c_types! {
    i64 => "int64_t",
    u32 => "uint32_t",
    f64 => "double",
    usize => "size_t",
    c_int => "int",
    *mut usize => "size_t *",
    *const c_char => "const char *",
    *mut c_void => "void *",
    Value => "risp_value",
    *const Value => "const risp_value *",
    Option<Function> => "risp_function",
    Option<Finalizer> => "risp_finalizer",
}

fn main() {
    let directory = |name: &str| PathBuf::from(env::var_os(name).expect("Cargo sets it"));
    let out = directory("OUT_DIR");
    let root = directory("CARGO_MANIFEST_DIR");
    let header = header();
    write(&out.join("risp_module.h"), &header);
    // Of the other sources Cargo knows already: this program is made of them.
    println!("cargo::rerun-if-changed={COPY}");
    // For a program that uses risp the target directory is that program's,
    // and the sources of risp are not to be touched.
    let copy = root.join(COPY);
    if out.starts_with(&root) && fs::read_to_string(&copy).ok().as_ref() != Some(&header) {
        write(&copy, &header);
    }
}

fn write(path: &Path, text: &str) {
    fs::write(path, text).unwrap_or_else(|why| panic!("cannot write {}: {why}", path.display()));
}

fn header() -> String {
    let fields: String = table::ROWS.iter().map(field).collect();
    let functions: Vec<String> = table::ROWS.iter().map(function).collect();
    [
        ("@ANY_THREAD@", format!("{}u", table::ANY_THREAD)),
        ("    @FIELDS@\n", fields),
        ("@FUNCTIONS@\n", functions.join("\n")),
    ]
    .iter()
    .fold(TEMPLATE.to_string(), |text, (mark, filling)| {
        assert_eq!(text.matches(mark).count(), 1, "{mark:?} in the template");
        text.replace(mark, filling)
    })
}

/// The member of `risp_api` that ROW is.
fn field(row: &Row) -> String {
    let name = declared(row.answer, &format!("(*{})", row.name));
    filled(&format!("    {name}"), &parameters(row), ";")
}

/// The function of the header that calls ROW, with its documentation.
fn function(row: &Row) -> String {
    let doc: String = row
        .doc
        .iter()
        .map(|line| format!("{}\n", format!(" *{line}").trim_end()))
        .collect();
    let name = declared(row.answer, &format!("risp_{}", row.name));
    let start = filled(&format!("static inline {name}"), &parameters(row), "");
    let passed: Vec<String> = std::iter::once("env")
        .chain(row.arguments.iter().map(|(name, _)| *name))
        .map(String::from)
        .collect();
    let call = filled(&format!("    return env->api->{}", row.name), &passed, ";");
    format!("/*\n{doc} */\n{start}{{\n{call}}}\n")
}

fn parameters(row: &Row) -> Vec<String> {
    let others = row.arguments.iter();
    std::iter::once("risp_env *env".to_string())
        .chain(others.map(|(name, kind)| declared(kind, name)))
        .collect()
}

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
