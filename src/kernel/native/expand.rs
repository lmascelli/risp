//! From a kernel to what `lower.rs` translates: its body with the macros
//! expanded, and so those of the kernels that it calls.
//!
//! The first element of a list is not always what it calls, as in the bindings
//! of a `let`. So the special forms that can be compiled are known here too;
//! the others, and what is neither a primitive nor a kernel, are refused.
use super::lower::Source;
use super::{Use, kernel_named};
use crate::environment::Name;
use crate::eval::{EvalDepthGuard, SPECIAL_FORMS};
use crate::utils::is_reserved_binding_name;
use crate::{Env, Lambda, LispContext, LispExp, data_to_form, expand_macro, form_to_data};
use std::collections::BTreeMap;
use std::sync::Arc;

/// How deep forms and expansions can be in one another, as in what is read.
const MAX_DEPTH: usize = 256;

/// How many forms a kernel can have, and all those of a unit. A kernel twice as
/// large can take four times as long to compile, and nothing interrupts that:
/// with so many forms it is less than a second.
const MAX_FORMS: usize = 2000;
const MAX_UNIT_FORMS: usize = 20_000;

/// Why there is no expansion.
enum Stop {
    /// It cannot be compiled, for this reason.
    Refused(String),
    /// A macro failed, or there is no more fuel or stack. The interpreter will
    /// come to the same, and say it.
    Failed,
}

pub(super) struct Expansion<T: LispContext> {
    /// The kernel to compile, and after it all those that it reaches; or why
    /// it cannot be.
    pub(super) sources: Result<Vec<Source<T>>, String>,
    /// The names that decided it.
    pub(super) uses: Vec<Use<T>>,
}

/// What to compile for ROOT. `None`: it cannot be known now.
pub(super) fn expand<T: LispContext>(root: &Arc<Lambda<T>>, ctx: &T) -> Option<Expansion<T>> {
    let mut found = Found {
        ctx,
        kernels: vec![root.clone()],
        uses: Vec::new(),
        forms: 0,
    };
    let frames = ctx.call_frame_depth();
    let sources = match found.sources() {
        Ok(sources) => Ok(sources),
        Err(Stop::Refused(why)) => Err(why),
        Err(Stop::Failed) => {
            // Those of a macro that failed stay, for a backtrace.
            ctx.truncate_call_frames(frames);
            return None;
        }
    };
    let uses = found.uses;
    Some(Expansion { sources, uses })
}

struct Found<'c, T: LispContext> {
    ctx: &'c T,
    /// In the order of the unit.
    kernels: Vec<Arc<Lambda<T>>>,
    uses: Vec<Use<T>>,
    /// How many there are in the bodies that are expanded.
    forms: usize,
}

impl<T: LispContext> Found<'_, T> {
    fn sources(&mut self) -> Result<Vec<Source<T>>, Stop> {
        let mut sources: Vec<Source<T>> = Vec::new();
        while let Some(lambda) = self.kernels.get(sources.len()).cloned() {
            let Some(kernel) = &lambda.kernel else {
                unreachable!("only kernels are added");
            };
            let mut body = Body {
                found: self,
                env: &lambda.env,
                calls: BTreeMap::new(),
                forms: 0,
            };
            let expanded = lambda.body.iter().map(|e| body.expand(e, 0));
            let expanded = expanded.collect::<Result<_, _>>()?;
            let Body { calls, forms, .. } = body;
            sources.push(Source {
                name: kernel.name.clone(),
                params: lambda.params.clone(),
                signature: kernel.signature.clone(),
                body: expanded,
                calls,
            });
            self.forms += forms;
            if self.forms > MAX_UNIT_FORMS {
                return Err(too_large());
            }
        }
        Ok(sources)
    }

    /// The index in the unit of the kernel LAMBDA, which is added if it is new.
    fn index_of(&mut self, lambda: Arc<Lambda<T>>) -> usize {
        let known = self.kernels.iter().position(|k| Arc::ptr_eq(k, &lambda));
        known.unwrap_or_else(|| {
            self.kernels.push(lambda);
            self.kernels.len() - 1
        })
    }
}

/// The body of a kernel, whose names are those of ENV.
struct Body<'f, 'c, T: LispContext> {
    found: &'f mut Found<'c, T>,
    env: &'f Arc<Env<T>>,
    /// As in [`Source`].
    calls: BTreeMap<Name, Option<usize>>,
    /// How many were expanded.
    forms: usize,
}

fn too_large() -> Stop {
    Stop::Refused("it is too large, or too deep".into())
}

/// `(aset VECTOR INDEX VALUE)` in the forms that `lower.rs` knows, for which it
/// writes into the vector too. The reader makes no names like these.
fn assignment<T: LispContext>(vector: &Name, index: &LispExp<T>, value: &LispExp<T>) -> LispExp<T> {
    let symbol = |name: &str| LispExp::symbol(name.into());
    let (at, new) = (symbol(" index"), symbol(" value"));
    let vector = LispExp::Symbol(vector.clone());
    let binding =
        |name: &LispExp<T>, value: &LispExp<T>| LispExp::form(vec![name.clone(), value.clone()]);
    let changed = vec![
        symbol("vector-set"),
        vector.clone(),
        at.clone(),
        new.clone(),
    ];
    LispExp::form(vec![
        symbol("let*"),
        LispExp::form(vec![binding(&at, index), binding(&new, value)]),
        LispExp::form(vec![symbol("setq"), vector, LispExp::form(changed)]),
        new,
    ])
}

impl<T: LispContext> Body<'_, '_, T> {
    /// E, which is code, with the macros expanded.
    fn expand(&mut self, e: &LispExp<T>, depth: usize) -> Result<LispExp<T>, Stop> {
        // What a macro made is still data.
        let e = &match e {
            LispExp::Cons(_) => {
                data_to_form(e).map_err(|_| Stop::Refused("a macro made no form".into()))?
            }
            _ => e.clone(),
        };
        let LispExp::Form(form) = e else {
            return Ok(e.clone());
        };
        let Some((LispExp::Symbol(head), args)) = form.split_first() else {
            return Ok(e.clone());
        };
        self.forms += 1;
        if depth > MAX_DEPTH || self.forms > MAX_FORMS {
            return Err(too_large());
        }
        let ctx = self.found.ctx;
        let _depth = EvalDepthGuard::enter(ctx).map_err(|_| Stop::Failed)?;
        ctx.consume_fuel(1).map_err(|_| Stop::Failed)?;

        let mut parts = vec![form[0].clone()];
        match (head.as_str(), args) {
            ("let" | "let*", [LispExp::Form(bindings), body @ ..]) => {
                let bindings = bindings.iter().map(|e| self.after(1, e, depth));
                parts.push(LispExp::form(bindings.collect::<Result<_, _>>()?));
                self.all(body, depth, &mut parts)?;
            }
            ("dotimes", [spec, body @ ..]) => {
                parts.push(self.after(1, spec, depth)?);
                self.all(body, depth, &mut parts)?;
            }
            ("cond", clauses) => {
                for clause in clauses {
                    parts.push(self.after(0, clause, depth)?);
                }
            }
            ("setq", pairs) => {
                for pair in pairs.chunks(2) {
                    parts.push(pair[0].clone());
                    self.all(&pair[1..], depth, &mut parts)?;
                }
            }
            ("aset", [LispExp::Symbol(vector), index, value])
                if !is_reserved_binding_name(vector) =>
            {
                return self.expand(&assignment(vector, index, value), depth + 1);
            }
            ("if" | "when" | "unless" | "and" | "or" | "progn" | "while", _)
            | ("let" | "let*" | "dotimes", _) => self.all(args, depth, &mut parts)?,
            (special, _) if SPECIAL_FORMS.contains(&special) => {
                return Err(Stop::Refused(format!("`{special}' is not compiled")));
            }
            _ => {
                if let Some(LispExp::Lambda(expander)) = self.env.macro_binding(head) {
                    self.depend(head, Some(&expander));
                    let args: Vec<_> = args.iter().map(form_to_data).collect();
                    let expansion =
                        expand_macro(&expander, &args, ctx).map_err(|_| Stop::Failed)?;
                    return self.expand(&expansion, depth + 1);
                }
                self.resolve(head)?;
                self.all(args, depth, &mut parts)?;
            }
        }
        Ok(LispExp::form(parts))
    }

    /// Expand FORMS, which are all code, INTO.
    fn all(
        &mut self,
        forms: &[LispExp<T>],
        depth: usize,
        into: &mut Vec<LispExp<T>>,
    ) -> Result<(), Stop> {
        for e in forms {
            into.push(self.expand(e, depth + 1)?);
        }
        Ok(())
    }

    /// E, which is not code itself, but whose elements are, after so many.
    fn after(&mut self, count: usize, e: &LispExp<T>, depth: usize) -> Result<LispExp<T>, Stop> {
        let LispExp::Form(form) = e else {
            return Ok(e.clone());
        };
        let (names, code) = form.split_at(count.min(form.len()));
        let mut parts = names.to_vec();
        self.all(code, depth, &mut parts)?;
        Ok(LispExp::form(parts))
    }

    /// Find what HEAD calls, which is no macro. A primitive is for `lower.rs`
    /// to judge; but not under another name, which it would take for its own.
    fn resolve(&mut self, head: &Name) -> Result<(), Stop> {
        if self.calls.contains_key(head) {
            return Ok(());
        }
        let callee = match kernel_named(head, self.env) {
            Some(lambda) => {
                self.depend(head, Some(&lambda));
                Some(self.found.index_of(lambda))
            }
            None if matches!(self.env.function(head), Some(LispExp::Primitive { .. })) => None,
            None => {
                self.depend(head, None);
                return Err(Stop::Refused(format!("`{head}' is not a kernel")));
            }
        };
        self.calls.insert(head.clone(), callee);
        Ok(())
    }

    fn depend(&mut self, name: &Name, on: Option<&Arc<Lambda<T>>>) {
        let env = Arc::downgrade(self.env);
        let uses = &mut self.found.uses;
        let known = |old: &Use<T>| old.name == *name && old.env.ptr_eq(&env);
        if !uses.iter().any(known) {
            uses.push(Use {
                name: name.clone(),
                env,
                was: on.map(Arc::downgrade),
            });
        }
    }
}
