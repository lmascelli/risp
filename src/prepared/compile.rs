//! From the text of a closure to its nodes.
use super::slots::{Locals, Position};
use super::{Code, Prepared, Target, Use, callee_of, expander_of};
use crate::environment::Name;
use crate::eval::{SPECIAL_FORMS, parse_let_binding};
use crate::expansions;
use crate::lispexp::canonical;
use crate::utils::is_reserved_binding_name;
use crate::{Env, Lambda, LispContext, LispExp, LispVec, form_to_data, parse_lambda_params};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

/// How deep nodes can be in one another: what is deeper is left to the
/// interpreter, which measures the stack at each step, as a run does not.
const MAX_DEPTH: usize = 64;

/// An operation that a run does by itself on operands of the usual types. On
/// any others it calls the primitive, which knows what to say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum One {
    Increment,
    Decrement,
    Not,
    /// `Not`, of an operand that cannot come to redefine it: its truth alone
    /// is asked for, and nothing has to be left for another `not`.
    NotTest,
    Car,
    Cdr,
    IsCons,
    IsString,
    IsNumber,
    IsSymbol,
    Length,
    Floor,
}

/// The same for two operands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Two {
    Add,
    Subtract,
    Multiply,
    Divide,
    Max,
    Min,
    Same,
    Equal,
    SameText,
    Compare(Order),
    Cons,
    Nth,
    Aref,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Order {
    Equal,
    Less,
    Greater,
    LessOrEqual,
    GreaterOrEqual,
}

impl One {
    /// Whether it makes a number of a number.
    #[inline(always)]
    pub(super) fn is_arithmetic(self) -> bool {
        matches!(self, Self::Increment | Self::Decrement | Self::Floor)
    }

    /// That number.
    #[inline(always)]
    pub(super) fn apply(self, n: f64) -> f64 {
        match self {
            Self::Increment => n + 1.0,
            Self::Decrement => n - 1.0,
            _ => n.floor() + 0.0,
        }
    }
}

impl Two {
    /// Whether it makes a number of two numbers.
    #[inline(always)]
    pub(super) fn is_arithmetic(self) -> bool {
        matches!(
            self,
            Self::Add | Self::Subtract | Self::Multiply | Self::Divide | Self::Max | Self::Min
        )
    }
}

impl Order {
    #[inline(always)]
    pub(super) fn holds(self, a: f64, b: f64) -> bool {
        match self {
            Self::Equal => a == b,
            Self::Less => a < b,
            Self::Greater => a > b,
            Self::LessOrEqual => a <= b,
            Self::GreaterOrEqual => a >= b,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Known {
    One(One),
    Two(Two),
    Plain,
}

/// Primitives that a run does without calling them.
const OPERATIONS: [(&str, Known); 30] = [
    ("1+", Known::One(One::Increment)),
    ("1-", Known::One(One::Decrement)),
    ("not", Known::One(One::Not)),
    ("null", Known::One(One::Not)),
    ("car", Known::One(One::Car)),
    ("cdr", Known::One(One::Cdr)),
    ("consp", Known::One(One::IsCons)),
    ("stringp", Known::One(One::IsString)),
    ("numberp", Known::One(One::IsNumber)),
    ("symbolp", Known::One(One::IsSymbol)),
    ("length", Known::One(One::Length)),
    ("floor", Known::One(One::Floor)),
    ("+", Known::Two(Two::Add)),
    ("-", Known::Two(Two::Subtract)),
    ("*", Known::Two(Two::Multiply)),
    ("/", Known::Two(Two::Divide)),
    ("max", Known::Two(Two::Max)),
    ("min", Known::Two(Two::Min)),
    ("eq", Known::Two(Two::Same)),
    ("eql", Known::Two(Two::Same)),
    ("equal", Known::Two(Two::Equal)),
    ("string=", Known::Two(Two::SameText)),
    ("=", Known::Two(Two::Compare(Order::Equal))),
    ("<", Known::Two(Two::Compare(Order::Less))),
    (">", Known::Two(Two::Compare(Order::Greater))),
    ("<=", Known::Two(Two::Compare(Order::LessOrEqual))),
    (">=", Known::Two(Two::Compare(Order::GreaterOrEqual))),
    ("cons", Known::Two(Two::Cons)),
    ("nth", Known::Two(Two::Nth)),
    ("aref", Known::Two(Two::Aref)),
];

/// Primitives that ignore the scope they are given and never call Lisp: a run
/// calls them without lending its variables, nor showing their call frame
/// unless they fail.
const PLAIN: [&str; 73] = [
    "%",
    "abs",
    "always",
    "append",
    "assoc",
    "assq",
    "atom",
    "butlast",
    "caar",
    "cadr",
    "car-safe",
    "cdar",
    "cddr",
    "cdr-safe",
    "ceiling",
    "concat",
    "copy-sequence",
    "delete",
    "delete-dups",
    "delq",
    "deref",
    "downcase",
    "elt",
    "format",
    "gethash",
    "identity",
    "ignore",
    "intern",
    "last",
    "list",
    "listp",
    "make-atom",
    "make-hash-table",
    "make-string",
    "make-vector",
    "map-contains-key",
    "map-elt",
    "map-insert",
    "mapp",
    "member",
    "memq",
    "mod",
    "nconc",
    "nreverse",
    "nthcdr",
    "number-sequence",
    "number-to-string",
    "puthash",
    "remhash",
    "remove",
    "reset",
    "reverse",
    "round",
    "seq-elt",
    "seq-subseq",
    "split-string",
    "string-empty-p",
    "string-join",
    "string-prefix-p",
    "string-replace",
    "string-search",
    "string-suffix-p",
    "string-to-number",
    "string-trim",
    "string<",
    "substring",
    "symbol-name",
    "take",
    "truncate",
    "upcase",
    "vector",
    "vectorp",
    "zerop",
];

/// What is known of a primitive, by its address. A name could be that of
/// another function by now, or of a host's own; and two primitives have one
/// address only when the compiler found that they are the same.
static KNOWN: RwLock<BTreeMap<usize, Known>> = RwLock::new(BTreeMap::new());

/// Take note of where the primitives just installed in ENV are.
pub(crate) fn know_primitives<T: LispContext>(env: &Env<T>) {
    let operations = OPERATIONS.iter().copied();
    let plain = PLAIN.iter().map(|name| (*name, Known::Plain));
    let mut found = Vec::new();
    for (name, known) in operations.chain(plain) {
        if let Some(LispExp::Primitive(primitive)) = env.get_function(name) {
            found.push((primitive.pointer as usize, known));
        }
    }
    let table = KNOWN.read().unwrap_or_else(PoisonError::into_inner);
    if found.iter().all(|(address, _)| table.contains_key(address)) {
        return;
    }
    drop(table);
    let mut table = KNOWN.write().unwrap_or_else(PoisonError::into_inner);
    for (address, known) in found {
        table.entry(address).or_insert(known);
    }
}

fn known(address: usize) -> Option<Known> {
    let table = KNOWN.read().unwrap_or_else(PoisonError::into_inner);
    table.get(&address).copied()
}

/// Where a variable is.
pub(super) enum Place {
    Slot(usize),
    /// In a scope around the closure, to be found by name.
    Outside(Name),
}

/// A form to be left to the interpreter.
pub(super) struct Form<T: LispContext> {
    pub(super) form: LispExp<T>,
    pub(super) at: Position,
    /// Whether it calls a macro that has no expansion yet, and that will have
    /// one after this.
    pub(super) expands: bool,
}

pub(super) struct Call<T: LispContext> {
    pub(super) name: Name,
    pub(super) target: Target<T>,
    /// The operands, unless a node that does an operation has them.
    pub(super) args: Vec<Node<T>>,
    /// The call as it is written, in case `name` no longer means `target`.
    pub(super) form: Form<T>,
    /// How many slots the callee took the last time, to make the arguments in
    /// a vector that has room for them.
    pub(super) room: AtomicUsize,
}

impl<T: LispContext> Call<T> {
    pub(super) fn expect_slots(&self, code: &Code<T>) {
        self.room.store(code.slots, Ordering::Relaxed);
    }
}

/// A `lambda`: all of the closure but its scope.
pub(super) struct Template<T: LispContext> {
    pub(super) params: Vec<Name>,
    pub(super) optionals: Vec<Name>,
    pub(super) rest: Option<Name>,
    pub(super) body: Vec<LispExp<T>>,
    /// The code that all the closures made here share.
    pub(super) prepared: Prepared<T>,
    pub(super) at: Position,
}

pub(super) struct Clause<T: LispContext> {
    pub(super) test: Node<T>,
    pub(super) body: Vec<Node<T>>,
}

pub(super) struct Handler<T: LispContext> {
    pub(super) condition: LispExp<T>,
    pub(super) body: Vec<Node<T>>,
}

/// A binding of `let` or `let*`; one without a value binds to nil.
pub(super) struct Binding<T: LispContext> {
    pub(super) slot: usize,
    pub(super) value: Option<Node<T>>,
}

/// Forms to evaluate in turn.
type Body<T> = Vec<Node<T>>;

/// What a run evaluates. Each node is one step of the interpreter, and costs
/// one unit of fuel, but `Form`, which pays for itself.
///
/// With a tag of its own, and not one to be worked out from a field, as every
/// step starts by reading it.
#[repr(u8)]
pub(super) enum Node<T: LispContext> {
    Constant(LispExp<T>),
    Local(usize),
    Variable(Name),
    /// A step whose value is that of another.
    Then(Box<Node<T>>),
    /// The same for the call of a macro and its expansion. The call itself is
    /// for when the macro is another by now.
    Macro(Box<(Node<T>, Form<T>)>),
    Set(Box<(Place, Node<T>)>),
    SetAll(Vec<(Place, Node<T>)>),
    Store(Box<(Place, Body<T>, Node<T>)>),
    /// The test, what follows when it is true, and what when it is not.
    If(Box<(Node<T>, Body<T>, Body<T>)>),
    Cond(Vec<Clause<T>>),
    And(Body<T>),
    Or(Body<T>),
    Progn(Body<T>),
    /// Evaluate all, and return the one at this index.
    Prog(usize, Body<T>),
    While(Box<While<T>>),
    Let(Vec<Binding<T>>, Body<T>),
    /// `let*`. The flag says that a value may be a closure, or be given the
    /// scope, and so see the variables that are bound after it.
    LetSeq(bool, Vec<Binding<T>>, Body<T>),
    Dolist(Box<Loop<T>>),
    Dotimes(Box<Loop<T>>),
    Vector(Body<T>),
    Closure(Box<Template<T>>),
    UnwindProtect(Box<(Node<T>, Body<T>)>),
    Catch(Box<(Node<T>, Body<T>)>),
    ConditionCase(Option<usize>, Box<Node<T>>, Vec<Handler<T>>),
    /// An operation. The number is that of the steps of its operands, if it is
    /// done on a view of them and nothing has to run for that, as
    /// [`Node::in_view`] and [`Node::computed`] tell. Otherwise it is zero, and
    /// they are evaluated in turn.
    One(One, u32, Box<(Node<T>, Call<T>)>),
    Two(Two, u32, Box<(Node<T>, Node<T>, Call<T>)>),
    Call(Box<Call<T>>),
    Form(Box<Form<T>>),
}

impl<T: LispContext> Node<T> {
    /// Whether nothing is called here but primitives that call nothing.
    fn runs_no_lisp(&self) -> bool {
        match self {
            Self::Constant(_) | Self::Local(_) | Self::Variable(_) => true,
            Self::One(_, _, parts) => parts.0.runs_no_lisp(),
            Self::Two(_, _, parts) => parts.0.runs_no_lisp() && parts.1.runs_no_lisp(),
            Self::And(nodes) | Self::Or(nodes) => nodes.iter().all(Self::runs_no_lisp),
            Self::Call(call) => {
                matches!(call.target, Target::Plain(_)) && call.args.iter().all(Self::runs_no_lisp)
            }
            _ => false,
        }
    }

    /// How many steps it is, if its value is where a run can look at it: in the
    /// code, in one of its variables, or in a list that is there.
    fn in_view(&self) -> Option<u32> {
        match self {
            Self::Constant(_) | Self::Local(_) => Some(1),
            Self::One(One::Car | One::Cdr, steps, _) | Self::Two(Two::Nth, steps, _)
                if *steps > 0 =>
            {
                Some(steps + 1)
            }
            _ => None,
        }
    }

    /// The same if its value, when it is a number, comes of such values alone,
    /// or of variables around the closure.
    fn computed(&self) -> Option<u32> {
        match self {
            Self::Variable(_) => Some(1),
            Self::One(one, steps, _) if one.is_arithmetic() && *steps > 0 => Some(steps + 1),
            Self::Two(two, steps, _)
                if (two.is_arithmetic() || *two == Two::Aref) && *steps > 0 =>
            {
                Some(steps + 1)
            }
            _ => self.in_view(),
        }
    }
}

/// The steps of both operands, if both are known.
fn both(a: Option<u32>, b: Option<u32>) -> Option<u32> {
    Some(a? + b?)
}

pub(super) struct While<T: LispContext> {
    pub(super) test: Node<T>,
    pub(super) body: Body<T>,
    pub(super) spot: Spot<T>,
}

/// `dolist` or `dotimes`.
pub(super) struct Loop<T: LispContext> {
    pub(super) slot: usize,
    pub(super) over: Node<T>,
    pub(super) body: Body<T>,
    pub(super) result: Option<Node<T>>,
    pub(super) spot: Spot<T>,
}

/// Where a loop is: all it takes to resolve it again by itself, while it runs.
pub(super) struct Spot<T: LispContext> {
    form: LispExp<T>,
    at: Position,
    scope: Vec<(Name, usize)>,
    next: usize,
    depth: usize,
    /// Whether it calls a macro that has no expansion yet.
    pub(super) expands: bool,
    /// How many turns it makes with code that could be better: twice as many
    /// each time.
    pub(super) patience: u32,
}

/// How many turns a loop makes with macros that wait for their expansion, or
/// with calls of what was redefined, before it is resolved again.
const TURNS_BEFORE: u32 = 1;

/// Whether there is a loop in FORMS, but for the closures that they make.
pub(super) fn has_loop<T: LispContext>(forms: &[LispExp<T>], depth: usize) -> bool {
    depth < MAX_DEPTH
        && forms.iter().any(|form| match form {
            LispExp::Form(items) => match items.first() {
                Some(LispExp::Symbol(head)) => match head.as_str() {
                    "while" | "dolist" | "dotimes" => true,
                    "quote" | "backquote" | "function" | "lambda" | "fiber" => false,
                    "defun" | "defmacro" | "defkernel" => false,
                    _ => has_loop(&items[1..], depth + 1),
                },
                _ => has_loop(items, depth + 1),
            },
            _ => false,
        })
}

/// Resolve the body of LAMBDA, with the functions and macros that its scope
/// had when `epoch` was the number of the last change.
pub(super) fn compile<T: LispContext>(
    lambda: &Lambda<T>,
    epoch: u64,
    patience: u32,
    ctx: &T,
) -> Code<T> {
    let mut compiler = Compiler::new(&lambda.env, ctx);
    let params = lambda.params.iter().chain(&lambda.optionals);
    for name in params.chain(&lambda.rest) {
        let slot = compiler.reserve(1);
        compiler.declare(name, slot);
    }
    let body = compiler.nodes(&lambda.body);
    compiler.code(body, epoch, patience)
}

/// Resolve FORM, which is in no prepared closure, to evaluate it once in ENV.
pub(super) fn compile_form<T: LispContext>(
    form: &LispExp<T>,
    env: &Arc<Env<T>>,
    epoch: u64,
    ctx: &T,
) -> Code<T> {
    let mut compiler = Compiler::new(env, ctx);
    let body = vec![compiler.node(form)];
    compiler.code(body, epoch, 0)
}

/// Resolve the loop at SPOT again, in ENV. LOCALS are those of the code that
/// it was in: their slots and positions remain what they are.
pub(super) fn compile_again<T: LispContext>(
    spot: &Spot<T>,
    locals: &Locals,
    env: &Arc<Env<T>>,
    epoch: u64,
    ctx: &T,
) -> Code<T> {
    let mut compiler = Compiler {
        locals: locals.clone(),
        at: spot.at,
        scope: spot.scope.clone(),
        next: spot.next,
        slots: spot.next,
        depth: spot.depth,
        patience: spot.patience.saturating_mul(2),
        ..Compiler::new(env, ctx)
    };
    let body = vec![compiler.node(&spot.form)];
    compiler.code(body, epoch, 0)
}

struct Compiler<'l, T: LispContext> {
    env: &'l Arc<Env<T>>,
    expansions_are_kept: bool,
    uses: Vec<Use<T>>,
    /// Where each name is in `uses`.
    used: HashMap<Name, usize>,
    locals: Locals,
    /// What is visible, by name, from the scope of the form being compiled.
    at: Position,
    /// The variables of that scope that are bound by now, innermost last. In
    /// the values of a `let*`, `at` sees more.
    scope: Vec<(Name, usize)>,
    /// The first free slot, and how many were ever taken.
    next: usize,
    slots: usize,
    depth: usize,
    /// How many nodes so far lend the scope to something.
    lends: usize,
    /// How many of them wait for the expansion of a macro.
    expands: usize,
    /// That of the next loop.
    patience: u32,
}

impl<'l, T: LispContext> Compiler<'l, T> {
    fn new(env: &'l Arc<Env<T>>, ctx: &T) -> Self {
        Self {
            env,
            expansions_are_kept: ctx.cache_macro_expansions(),
            uses: Vec::new(),
            used: HashMap::new(),
            locals: Locals::default(),
            at: 0,
            scope: Vec::new(),
            next: 0,
            slots: 0,
            depth: 0,
            lends: 0,
            expands: 0,
            patience: TURNS_BEFORE,
        }
    }

    fn code(self, body: Vec<Node<T>>, epoch: u64, patience: u32) -> Code<T> {
        Code {
            body,
            slots: self.slots,
            locals: Arc::new(self.locals),
            uses: self.uses,
            epoch: AtomicU64::new(epoch),
            improvable: AtomicBool::new(false),
            patience,
            next: OnceLock::new(),
        }
    }

    fn reserve(&mut self, count: usize) -> usize {
        let first = self.next;
        self.next += count;
        self.slots = self.slots.max(self.next);
        first
    }

    /// Make NAME visible to all that is not resolved.
    fn show(&mut self, name: &Name, slot: usize) {
        self.at = self.locals.declare(name.clone(), slot, self.at);
    }

    fn declare(&mut self, name: &Name, slot: usize) {
        let name = canonical(name.clone());
        self.show(&name, slot);
        self.scope.push((name, slot));
    }

    fn place(&self, name: &Name) -> Place {
        let name = canonical(name.clone());
        let mut scope = self.scope.iter().rev();
        match scope.find(|(bound, _)| Arc::ptr_eq(bound, &name)) {
            Some((_, slot)) => Place::Slot(*slot),
            None => Place::Outside(name),
        }
    }

    /// The spot of the loop FORM, before anything in it is resolved.
    fn spot(&mut self, form: &LispExp<T>) -> Spot<T> {
        Spot {
            form: form.clone(),
            at: self.at,
            scope: self.scope.clone(),
            next: self.next,
            depth: self.depth - 1,
            expands: false,
            patience: std::mem::replace(&mut self.patience, TURNS_BEFORE),
        }
    }

    fn form(&mut self, form: &LispExp<T>, expands: bool) -> Form<T> {
        Form {
            form: form.clone(),
            at: self.at,
            expands,
        }
    }

    fn nodes(&mut self, forms: &[LispExp<T>]) -> Vec<Node<T>> {
        forms.iter().map(|form| self.node(form)).collect()
    }

    fn node(&mut self, exp: &LispExp<T>) -> Node<T> {
        let (at, bound, next) = (self.at, self.scope.len(), self.next);
        self.depth += 1;
        let node = if self.depth > MAX_DEPTH {
            None
        } else {
            self.resolved(exp)
        };
        self.depth -= 1;
        self.at = at;
        self.scope.truncate(bound);
        self.next = next;
        node.unwrap_or_else(|| {
            self.lends += 1;
            Node::Form(Box::new(self.form(exp, false)))
        })
    }

    /// The node for EXP, or `None` for the interpreter to evaluate it.
    fn resolved(&mut self, exp: &LispExp<T>) -> Option<Node<T>> {
        let form = match exp {
            LispExp::Symbol(name) if is_reserved_binding_name(name) => {
                return Some(Node::Constant(exp.clone()));
            }
            LispExp::Symbol(name) => {
                return Some(match self.place(name) {
                    Place::Slot(slot) => Node::Local(slot),
                    Place::Outside(name) => Node::Variable(name),
                });
            }
            LispExp::Form(form) => form,
            LispExp::Vector(items) => return Some(Node::Vector(self.nodes(items))),
            LispExp::Cons(_) | LispExp::Map(_) => return None,
            _ => return Some(Node::Constant(exp.clone())),
        };
        match form.split_first() {
            None => Some(Node::Constant(LispExp::nil())),
            Some((LispExp::Symbol(head), args)) if SPECIAL_FORMS.contains(&head.as_str()) => {
                self.special(exp, head, args)
            }
            Some((LispExp::Symbol(head), args)) => Some(self.call(head, exp, form, args)),
            Some(_) => None,
        }
    }

    /// The special form EXP, unless it is malformed or one of the rare ones.
    fn special(&mut self, exp: &LispExp<T>, head: &Name, args: &[LispExp<T>]) -> Option<Node<T>> {
        let expands = self.expands;
        Some(match (head.as_str(), args) {
            ("quote", [data]) => Node::Constant(data.clone()),
            ("function", [LispExp::Cons(_)]) => return None,
            ("function", [LispExp::Form(form)]) => match form.split_first() {
                Some((LispExp::Symbol(name), rest)) if name.as_str() == "lambda" => {
                    Node::Then(Box::new(self.closure(rest)?))
                }
                _ => Node::Constant(form_to_data(&args[0])),
            },
            ("function", [name]) => Node::Constant(form_to_data(name)),
            ("lambda", _) => self.closure(args)?,
            ("if", [test, then, other @ ..]) => {
                let test = self.node(test);
                let then = vec![self.node(then)];
                Node::If(Box::new((test, then, self.nodes(other))))
            }
            ("when", [test, body @ ..]) => {
                Node::If(Box::new((self.node(test), self.nodes(body), vec![])))
            }
            ("unless", [test, body @ ..]) => {
                Node::If(Box::new((self.node(test), vec![], self.nodes(body))))
            }
            ("cond", clauses) => {
                let mut made = Vec::with_capacity(clauses.len());
                for clause in clauses {
                    let LispExp::Form(clause) = clause else {
                        return None;
                    };
                    let (test, body) = clause.split_first()?;
                    made.push(Clause {
                        test: self.node(test),
                        body: self.nodes(body),
                    });
                }
                Node::Cond(made)
            }
            ("and", []) => Node::Constant(LispExp::t()),
            ("or", []) => Node::Constant(LispExp::nil()),
            ("and", _) => Node::And(self.nodes(args)),
            ("or", _) => Node::Or(self.nodes(args)),
            ("progn", _) => Node::Progn(self.nodes(args)),
            ("prog1", [_, ..]) => Node::Prog(0, self.nodes(args)),
            ("prog2", [_, _, ..]) => Node::Prog(1, self.nodes(args)),
            ("while", [test, body @ ..]) => {
                let mut spot = self.spot(exp);
                let test = self.node(test);
                let body = self.nodes(body);
                spot.expands = self.expands > expands;
                Node::While(Box::new(While { test, body, spot }))
            }
            ("setq", [_, ..]) => {
                let mut sets = Vec::with_capacity(args.len() / 2);
                for pair in args.chunks(2) {
                    let [LispExp::Symbol(name), value] = pair else {
                        return None;
                    };
                    if is_reserved_binding_name(name) {
                        return None;
                    }
                    sets.push((self.place(name), self.node(value)));
                }
                match <[_; 1]>::try_from(sets) {
                    Ok([set]) => Node::Set(Box::new(set)),
                    Err(sets) => Node::SetAll(sets),
                }
            }
            ("aset", [place, index, value]) => {
                let (name, path) = crate::store::place(place).ok()?;
                let place = self.place(name);
                let mut path: Vec<_> = path.into_iter().map(|index| self.node(index)).collect();
                path.push(self.node(index));
                Node::Store(Box::new((place, path, self.node(value))))
            }
            ("let", [bindings, body @ ..]) => {
                let bindings = self.bindings(bindings)?;
                let first = self.next;
                let mut made = Vec::with_capacity(bindings.len());
                for (name, value) in bindings {
                    // The scope of the values is the one around: none of the
                    // slots that are taken here has a name yet.
                    let value = value.map(|value| self.node(value));
                    let slot = self.reserve(1);
                    made.push((name, Binding { slot, value }));
                }
                debug_assert!(made.first().is_none_or(|(_, b)| b.slot == first));
                for (name, binding) in &made {
                    self.declare(name, binding.slot);
                }
                let made = made.into_iter().map(|(_, binding)| binding).collect();
                Node::Let(made, self.nodes(body))
            }
            ("let*", [bindings, body @ ..]) => {
                let bindings = self.bindings(bindings)?;
                let names: Vec<_> = bindings
                    .iter()
                    .map(|(name, _)| canonical((*name).clone()))
                    .collect();
                if (1..names.len()).any(|i| names[..i].contains(&names[i])) {
                    return None;
                }
                // They are all in one scope: a closure that is a value here
                // sees those that are bound later, itself among them.
                let first = self.reserve(names.len());
                for (slot, name) in (first..).zip(&names) {
                    self.show(name, slot);
                }
                let lends = self.lends;
                let mut made = Vec::with_capacity(names.len());
                for ((slot, name), (_, value)) in (first..).zip(names).zip(bindings) {
                    let value = value.map(|value| self.node(value));
                    made.push(Binding { slot, value });
                    self.scope.push((name, slot));
                }
                Node::LetSeq(self.lends > lends, made, self.nodes(body))
            }
            ("dolist" | "dotimes", [LispExp::Form(spec), body @ ..]) => {
                let (name, over, result) = match &spec[..] {
                    [LispExp::Symbol(name), over] => (name, over, None),
                    [LispExp::Symbol(name), over, result] => (name, over, Some(result)),
                    _ => return None,
                };
                if is_reserved_binding_name(name) {
                    return None;
                }
                let spot = self.spot(exp);
                let over = self.node(over);
                let slot = self.reserve(1);
                self.declare(name, slot);
                let mut made = Box::new(Loop {
                    slot,
                    over,
                    body: self.nodes(body),
                    result: result.map(|result| self.node(result)),
                    spot,
                });
                made.spot.expands = self.expands > expands;
                match head.as_str() {
                    "dolist" => Node::Dolist(made),
                    _ => Node::Dotimes(made),
                }
            }
            ("unwind-protect", [body, cleanups @ ..]) => {
                Node::UnwindProtect(Box::new((self.node(body), self.nodes(cleanups))))
            }
            ("catch", [tag, body @ ..]) => {
                Node::Catch(Box::new((self.node(tag), self.nodes(body))))
            }
            ("condition-case", [variable, body, handlers @ ..]) => {
                let variable = match variable {
                    nil if nil.is_nil() => None,
                    LispExp::Symbol(name) if !is_reserved_binding_name(name) => Some(name),
                    _ => return None,
                };
                let body = self.node(body);
                let slot = variable.map(|name| {
                    let slot = self.reserve(1);
                    self.declare(name, slot);
                    slot
                });
                let mut made = Vec::with_capacity(handlers.len());
                for handler in handlers {
                    let LispExp::Form(clause) = handler else {
                        return None;
                    };
                    let (condition, body) = clause.split_first()?;
                    made.push(Handler {
                        condition: condition.clone(),
                        body: self.nodes(body),
                    });
                }
                Node::ConditionCase(slot, Box::new(body), made)
            }
            _ => return None,
        })
    }

    /// The names of `let`, each with the form of its value.
    #[expect(clippy::type_complexity, reason = "one name and its form")]
    fn bindings<'e>(
        &self,
        bindings: &'e LispExp<T>,
    ) -> Option<Vec<(&'e Name, Option<&'e LispExp<T>>)>> {
        match bindings {
            LispExp::Form(bindings) => bindings
                .iter()
                .enumerate()
                .map(|(index, binding)| parse_let_binding(binding, index).ok())
                .collect(),
            nil if nil.is_nil() => Some(Vec::new()),
            _ => None,
        }
    }

    fn closure(&mut self, args: &[LispExp<T>]) -> Option<Node<T>> {
        let (params, body) = args.split_first()?;
        let (params, optionals, rest) = parse_lambda_params(params).ok()?;
        self.lends += 1;
        Some(Node::Closure(Box::new(Template {
            params,
            optionals,
            rest,
            body: body.to_vec(),
            prepared: Prepared::default(),
            at: self.at,
        })))
    }

    /// Note that the closure calls NAME, and return the macro it is.
    fn look_up(&mut self, name: &Name) -> (usize, Option<Arc<Lambda<T>>>) {
        let name = canonical(name.clone());
        if let Some(&index) = self.used.get(&name) {
            let expander = &self.uses[index].expander;
            return (index, expander.as_ref().and_then(std::sync::Weak::upgrade));
        }
        let expander = expander_of(&name, self.env);
        let target = match &expander {
            Some(_) => Target::Unknown,
            None => target_of(callee_of(&name, self.env)),
        };
        let index = self.uses.len();
        self.used.insert(name.clone(), index);
        self.uses.push(Use {
            name,
            expander: expander.as_ref().map(Arc::downgrade),
            target,
        });
        (index, expander)
    }

    fn call(
        &mut self,
        head: &Name,
        exp: &LispExp<T>,
        form: &Arc<LispVec<T>>,
        args: &[LispExp<T>],
    ) -> Node<T> {
        let (index, expander) = self.look_up(head);
        if let Some(expander) = expander {
            let kept = self.expansions_are_kept;
            self.lends += 1;
            return match kept.then(|| expansions::get(form, &expander)).flatten() {
                Some(expansion) => {
                    let expansion = self.node(&expansion);
                    Node::Macro(Box::new((expansion, self.form(exp, false))))
                }
                None => {
                    self.expands += usize::from(kept);
                    Node::Form(Box::new(self.form(exp, kept)))
                }
            };
        }
        let mut args = self.nodes(args);
        let target = self.uses[index].target.copy();
        let operation = match &target {
            Target::Plain(pointer) => known(*pointer as usize),
            _ => {
                self.lends += 1;
                None
            }
        };
        let call = |args| Call {
            name: self.uses[index].name.clone(),
            target,
            args,
            form: Form {
                form: exp.clone(),
                at: self.at,
                expands: false,
            },
            room: AtomicUsize::new(0),
        };
        match (operation, args.len()) {
            (Some(Known::One(one)), 1) => {
                let arg = args.remove(0);
                let one = match one {
                    One::Not if arg.runs_no_lisp() => One::NotTest,
                    one => one,
                };
                let steps = match one {
                    _ if one.is_arithmetic() => arg.computed(),
                    // It is not in a view of its operand.
                    One::Length => None,
                    _ => arg.in_view(),
                };
                Node::One(one, steps.unwrap_or(0), Box::new((arg, call(vec![]))))
            }
            (Some(Known::Two(two)), 2) => {
                let (second, first) = (args.remove(1), args.remove(0));
                let steps = match two {
                    // It needs its operands, and not a view of them.
                    Two::Cons => None,
                    Two::Aref => both(first.in_view(), second.computed()),
                    Two::Compare(_) => both(first.computed(), second.computed()),
                    _ if two.is_arithmetic() => both(first.computed(), second.computed()),
                    _ => both(first.in_view(), second.in_view()),
                };
                let steps = steps.unwrap_or(0);
                Node::Two(two, steps, Box::new((first, second, call(vec![]))))
            }
            _ => Node::Call(Box::new(call(args))),
        }
    }
}

impl<T: LispContext> Target<T> {
    fn copy(&self) -> Self {
        match self {
            Self::Closure(lambda) => Self::Closure(lambda.clone()),
            Self::Plain(pointer) => Self::Plain(*pointer),
            Self::Primitive(pointer) => Self::Primitive(*pointer),
            Self::Native(native) => Self::Native(native.clone()),
            Self::Unknown => Self::Unknown,
        }
    }
}

fn target_of<T: LispContext>(function: Option<LispExp<T>>) -> Target<T> {
    match function {
        Some(LispExp::Lambda(lambda)) => Target::Closure(Arc::downgrade(&lambda)),
        Some(LispExp::Primitive(primitive)) => match known(primitive.pointer as usize) {
            Some(_) => Target::Plain(primitive.pointer),
            None => Target::Primitive(primitive.pointer),
        },
        Some(LispExp::Native(native)) => Target::Native(native),
        _ => Target::Unknown,
    }
}
