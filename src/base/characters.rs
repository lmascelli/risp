//! Characters of a string by number.
//!
//! A string is stored in UTF-8, where a character takes one byte or more: to
//! find one by number is to walk there. A loop over a string would walk it
//! again at every turn, so each thread remembers a few long strings: how many
//! characters they have, and where the last one asked for was. In ASCII text
//! that is all it takes; in other text, the walk starts at the closest of the
//! places known.
use super::*;
use std::cell::RefCell;
use std::sync::Weak;

/// To walk a string of so many bytes costs no more than to look it up.
const SHORT: usize = 64;

/// How many strings a thread remembers.
const KEPT: usize = 4;

/// What is known of a long string.
struct Known {
    /// While this is here, no other string can have the same address. It does
    /// not keep the text.
    text: Weak<String>,
    count: usize,
    /// A character, and the byte where it begins.
    mark: (usize, usize),
}

impl Known {
    /// Known of no string.
    const NOTHING: Self = Self {
        text: Weak::new(),
        count: 0,
        mark: (0, 0),
    };
}

thread_local! {
    /// The last used comes first.
    static KNOWN: RefCell<[Known; KEPT]> = const { RefCell::new([Known::NOTHING; KEPT]) };
}

/// Use what is known of `text`, a long string, and return also how many of its
/// bytes were read to know it.
fn with_known<R>(text: &Arc<String>, with: impl FnOnce(&mut Known) -> R) -> (R, usize) {
    KNOWN.with_borrow_mut(|known| {
        let is_text = |known: &Known| std::ptr::eq(known.text.as_ptr(), Arc::as_ptr(text));
        let read = match known.iter().position(is_text) {
            Some(at) => {
                known[..=at].rotate_right(1);
                0
            }
            None => {
                // In the place of the one that was used the longest ago.
                known.rotate_right(1);
                known[0] = Known {
                    text: Arc::downgrade(text),
                    count: text.chars().count(),
                    mark: (0, 0),
                };
                text.len()
            }
        };
        (with(&mut known[0]), read)
    })
}

/// How many characters `text` has, and how many bytes were read to know.
pub(super) fn count(text: &Arc<String>) -> (usize, usize) {
    if text.len() <= SHORT {
        return (text.chars().count(), text.len());
    }
    with_known(text, |known| known.count)
}

/// The byte where character `index` of `text` begins, or where the text ends
/// if that is how many it has. `None` past that. And how many bytes were read.
pub(super) fn position(text: &Arc<String>, index: usize) -> (Option<usize>, usize) {
    if text.len() <= SHORT {
        let found = text.char_indices().nth(index).map(|(at, _)| at);
        let at_end = || (text.chars().count() == index).then_some(text.len());
        let found = found.or_else(at_end);
        return (found, found.unwrap_or(text.len()));
    }
    let ((found, walked), read) = with_known(text, |known| {
        if index > known.count {
            return (None, 0);
        }
        if known.count == text.len() {
            return (Some(index), 0);
        }
        let places = [(0, 0), known.mark, (known.count, text.len())];
        let from = places
            .into_iter()
            .min_by_key(|(character, _)| character.abs_diff(index))
            .expect("there are three");
        let found = walk(text, from, index);
        known.mark = (index, found);
        (Some(found), found.abs_diff(from.1))
    });
    (found, read + walked)
}

/// The byte where character `index` begins, which `text` has or ends with, on
/// foot from another character and its byte.
fn walk(text: &str, (character, byte): (usize, usize), index: usize) -> usize {
    let width = |c: char| c.len_utf8();
    if index >= character {
        let steps = text[byte..].chars().take(index - character);
        byte + steps.map(width).sum::<usize>()
    } else {
        let steps = text[..byte].chars().rev().take(character - index);
        byte - steps.map(width).sum::<usize>()
    }
}

/// Character `index` of `text`, if it has one, and how many bytes were read.
pub(super) fn character(text: &Arc<String>, index: usize) -> (Option<char>, usize) {
    let (at, read) = position(text, index);
    let found = at.and_then(|at| text[at..].chars().next());
    (found, read + found.map_or(0, char::len_utf8))
}

/// The code of character `index` of `text`, paid for.
pub(super) fn code<T: LispContext>(
    text: &Arc<String>,
    index: usize,
    ctx: &T,
) -> Result<Option<LispExp<T>>, EvalError<T>> {
    let (found, read) = character(text, index);
    charge(ctx, read)?;
    Ok(found.map(|c| LispExp::number(f64::from(u32::from(c)))))
}
