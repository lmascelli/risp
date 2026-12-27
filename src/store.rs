//! `aset`: put a value in a vector that a variable holds.
//!
//! A vector is a value, shared by whoever holds it and never changed under
//! them. `aset` changes the variable: it holds, from then on, a vector with
//! the new element. When nothing else has the old one, which is so from the
//! second time on in a loop that fills a vector, the new one is the old one
//! written into, and nothing is copied.
use crate::base::{expect_number, out_of_range};
use crate::environment::Name;
use crate::{EvalError, LispContext, LispExp, LispVec};
use std::sync::Arc;

/// The variable of a place, and the forms of the indices that lead from it to
/// the vector that is written: VARIABLE, or (aref PLACE INDEX), whose element
/// is the vector.
///
/// # Errors
///
/// Returns an error for anything else: there would be no variable to change.
pub(crate) fn place<T: LispContext>(
    mut form: &LispExp<T>,
) -> Result<(&Name, Vec<&LispExp<T>>), EvalError<T>> {
    let mut path = Vec::new();
    loop {
        match form {
            LispExp::Symbol(name) if !crate::utils::is_reserved_binding_name(name) => {
                path.reverse();
                return Ok((name, path));
            }
            LispExp::Form(items) => {
                if let [LispExp::Symbol(head), vector, index] = &items[..]
                    && head.as_str() == "aref"
                {
                    path.push(index);
                    form = vector;
                    continue;
                }
            }
            _ => {}
        }
        return Err(EvalError::RuntimeMessage(
            "aset: the vector has to be a variable, or (aref VARIABLE INDEX)".into(),
        ));
    }
}

/// Put VALUE where PATH leads from the vector in SLOT. Returns how many
/// elements had to be copied, and what is to be released, once no lock is held.
///
/// # Errors
///
/// Signals `args-out-of-range` as `aref` does, and an error for what is not a
/// vector. Nothing has changed then.
pub(crate) fn store<T: LispContext>(
    slot: &mut LispExp<T>,
    path: &[LispExp<T>],
    value: LispExp<T>,
) -> Result<(usize, LispExp<T>), EvalError<T>> {
    let Some((index, path)) = path.split_first() else {
        return Ok((0, std::mem::replace(slot, value)));
    };
    let LispExp::Vector(items) = slot else {
        return Err(EvalError::WrongArgumentType {
            expected: "Vector".into(),
            got: slot.clone(),
        });
    };
    let n = expect_number(index)?;
    if !(n >= 0.0 && n.fract() == 0.0 && n < items.len() as f64) {
        return Err(out_of_range(vec![slot.clone(), index.clone()]));
    }
    let n = n as usize;
    if let Some(owned) = Arc::get_mut(items) {
        return store(&mut owned.0[n], path, value);
    }
    let mut copy = items.to_vec();
    let (copied, _) = store(&mut copy[n], path, value)?;
    let copied = copied + copy.len();
    // The old vector still has all the old elements.
    let old = std::mem::replace(items, Arc::new(LispVec(copy)));
    Ok((copied, LispExp::Vector(old)))
}
