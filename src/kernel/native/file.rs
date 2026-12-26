//! The machine code of a unit as a file, which the host keeps from one run of
//! the program to the next.
//!
//! Whatever the code depends on is in its identity, a text: the processor, the
//! compiler, and the kernels. The key of the file is a number that comes from
//! it; and the text is in the file too, because two units can have one key.
//!
//! A file has this layout, with the numbers in little-endian order:
//!
//! ```text
//! "RISPKERN"  u32 version of the layout
//! u64 length, identity
//! u32 number of parts; for each one, u64 length, machine code
//! u64 hash of all this
//! ```
use super::lower::Source;
use crate::environment::Name;
use crate::eval::SPECIAL_FORMS;
use crate::utils::is_reserved_binding_name;
use crate::{LispContext, LispExp, write_readable};
use cranelift_codegen::isa::TargetIsa;
use std::collections::HashMap;

const MAGIC: &[u8] = b"RISPKERN";
const VERSION: u32 = 1;

/// The hash of nothing.
const EMPTY: u64 = 0xcbf2_9ce4_8422_2325;

/// The hash of what decides the code of a kernel. A change to either file is a
/// new compiler, whose number nobody has to remember to raise.
const COMPILER: u64 = hash(
    hash(EMPTY, include_bytes!("lower.rs")),
    include_bytes!("runtime.rs"),
);

/// The hash, FNV-1a, of BYTES after those that have the hash BEFORE. It tells
/// two texts apart, and finds damage; it stops nobody who wants to deceive it.
const fn hash(before: u64, bytes: &[u8]) -> u64 {
    let mut hash = before;
    let mut index = 0;
    while index < bytes.len() {
        hash = (hash ^ bytes[index] as u64).wrapping_mul(0x100_0000_01b3);
        index += 1;
    }
    hash
}

/// The identity of UNIT, compiled for ISA; or `None`, if a part of it cannot
/// be written, as a number that is not finite: the code is then not saved.
pub(super) fn identity<T: LispContext>(isa: &dyn TargetIsa, unit: &[Source<T>]) -> Option<String> {
    let mut text = format!(
        "risp {} {COMPILER:016x}\ncranelift {}\n{}\n{}",
        env!("CARGO_PKG_VERSION"),
        cranelift_codegen::VERSION,
        isa.triple(),
        isa.flags(),
    );
    for flag in isa.isa_flags() {
        text += &format!("{flag}\n");
    }
    for kernel in unit {
        let mut writer = Writer {
            kernel,
            names: HashMap::new(),
            variables: 0,
            text,
        };
        writer.kernel()?;
        text = writer.text;
    }
    Some(text)
}

/// Writes a kernel, up to the names of its variables. They make no difference,
/// and those that a macro has from `gensym` are others in each run.
struct Writer<'s, T: LispContext> {
    kernel: &'s Source<T>,
    /// How each name is written, and how many are variables.
    names: HashMap<&'s Name, String>,
    variables: usize,
    text: String,
}

impl<'s, T: LispContext> Writer<'s, T> {
    fn kernel(&mut self) -> Option<()> {
        let kernel = self.kernel;
        for (name, kind) in kernel.params.iter().zip(&kernel.signature.params) {
            self.name(name)?;
            self.text += kind.name();
            self.text.push(' ');
        }
        self.text += kernel.signature.result.name();
        // Another name can be that of the same kernel: the body does not say.
        for (name, callee) in &kernel.calls {
            if let Some(index) = callee {
                self.text.push(' ');
                self.name(name)?;
                self.text += &index.to_string();
            }
        }
        for e in &kernel.body {
            self.text.push('\n');
            self.expression(e)?;
        }
        self.text.push_str("\n\n");
        Some(())
    }

    fn expression(&mut self, e: &'s LispExp<T>) -> Option<()> {
        match e {
            LispExp::Form(parts) if !parts.is_empty() => {
                self.text.push('(');
                for part in parts.iter() {
                    self.expression(part)?;
                }
                self.text += ") ";
            }
            LispExp::Symbol(name) => self.name(name)?,
            LispExp::Number(_) | LispExp::Form(_) => {
                self.text += &write_readable(e).ok()?;
                self.text.push(' ');
            }
            // In code that can be compiled there is nothing else.
            _ => return None,
        }
        Some(())
    }

    /// NAME, if it means something: a variable is only the number of those that
    /// came before, after a quote, as no symbol is written.
    fn name(&mut self, name: &'s Name) -> Option<()> {
        if !self.names.contains_key(name) {
            let is_known = self.kernel.calls.contains_key(name)
                || SPECIAL_FORMS.contains(&name.as_str())
                || is_reserved_binding_name(name);
            let written = if is_known {
                write_readable(&LispExp::<T>::Symbol(name.clone())).ok()?
            } else {
                self.variables += 1;
                format!("'{}", self.variables)
            };
            self.names.insert(name, written);
        }
        self.text += &self.names[name];
        self.text.push(' ');
        Some(())
    }
}

/// What the host calls the file with IDENTITY.
pub(super) fn key(identity: &str) -> String {
    format!("{:016x}", hash(EMPTY, identity.as_bytes()))
}

/// What a file with IDENTITY begins with.
fn beginning(identity: &str) -> Vec<u8> {
    let length = identity.len() as u64;
    [
        MAGIC,
        &VERSION.to_le_bytes(),
        &length.to_le_bytes(),
        identity.as_bytes(),
    ]
    .concat()
}

/// The file with IDENTITY, for the PARTS that `lower.rs` made.
pub(super) fn write(identity: &str, parts: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = beginning(identity);
    bytes.extend((parts.len() as u32).to_le_bytes());
    for part in parts {
        bytes.extend((part.len() as u64).to_le_bytes());
        bytes.extend(part);
    }
    let hash = hash(EMPTY, &bytes);
    bytes.extend(hash.to_le_bytes());
    bytes
}

/// The parts in the file BYTES; or `None` if it is damaged, or was made for
/// something else than IDENTITY.
pub(super) fn read(bytes: &[u8], identity: &str) -> Option<Vec<Vec<u8>>> {
    let (bytes, end) = bytes.split_last_chunk()?;
    if hash(EMPTY, bytes) != u64::from_le_bytes(*end) {
        return None;
    }
    let bytes = bytes.strip_prefix(&beginning(identity)[..])?;
    let (count, mut rest) = bytes.split_first_chunk()?;
    let mut parts = Vec::new();
    for _ in 0..u32::from_le_bytes(*count) {
        let (length, after) = rest.split_first_chunk()?;
        let length = usize::try_from(u64::from_le_bytes(*length)).ok()?;
        let (part, after) = after.split_at_checked(length)?;
        parts.push(part.to_vec());
        rest = after;
    }
    rest.is_empty().then_some(parts)
}
