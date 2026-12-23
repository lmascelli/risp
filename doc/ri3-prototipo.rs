//! Prototype for RI-3: what a frame costs to build, to read and to drop,
//! as risp main keeps it and as gc-risp could. No risp dependency: the
//! value is a stand-in with the same clone cost as a number or a string.
use std::cell::RefCell;
use std::collections::HashMap;
use std::hint::black_box;
use std::rc::Rc;
use std::sync::{Arc, RwLock};
use std::time::Instant;

#[derive(Clone)]
#[allow(dead_code)]
enum V {
    Num(f64),
    Str(Arc<String>),
}

// A: main today. Three RwLock<HashMap<String, V>> per frame, String keys.
#[allow(dead_code)]
struct EnvA {
    vars: RwLock<HashMap<String, V>>,
    funcs: RwLock<HashMap<String, V>>,
    macros: RwLock<HashMap<String, V>>,
    parent: Option<Arc<EnvA>>,
}
impl EnvA {
    fn child(parent: &Arc<EnvA>) -> Arc<EnvA> {
        Arc::new(EnvA {
            vars: RwLock::new(HashMap::new()),
            funcs: RwLock::new(HashMap::new()),
            macros: RwLock::new(HashMap::new()),
            parent: Some(parent.clone()),
        })
    }
    fn get(&self, name: &str) -> Option<V> {
        let mut env = self;
        loop {
            if let Some(v) = env.vars.read().unwrap().get(name).cloned() {
                return Some(v);
            }
            env = env.parent.as_deref()?;
        }
    }
}

// Interned symbol: compared by pointer.
type Sym = Arc<str>;

// B: interned keys, a small Vec per local frame with linear pointer search,
// still behind a RwLock (frames shared between threads, as on main).
// Functions and macros only in the global, so a frame is one table.
struct EnvB {
    vars: RwLock<Vec<(Sym, V)>>,
    parent: Option<Arc<EnvB>>,
}
struct GlobalB(RwLock<HashMap<usize, V>>);
impl EnvB {
    fn get(&self, name: &Sym, global: &GlobalB) -> Option<V> {
        let mut env = self;
        loop {
            if let Some((_, v)) = env.vars.read().unwrap().iter().rev().find(|(k, _)| Arc::ptr_eq(k, name)) {
                return Some(v.clone());
            }
            match env.parent.as_deref() {
                Some(p) => env = p,
                None => break,
            }
        }
        global.0.read().unwrap().get(&(Arc::as_ptr(name) as *const u8 as usize)).cloned()
    }
}

// C: as B, but the frame belongs to one runtime: Rc and RefCell, no lock.
struct EnvC {
    vars: RefCell<Vec<(Sym, V)>>,
    parent: Option<Rc<EnvC>>,
}
struct GlobalC(RefCell<HashMap<usize, V>>);
impl EnvC {
    fn get(&self, name: &Sym, global: &GlobalC) -> Option<V> {
        let mut env = self;
        loop {
            if let Some((_, v)) = env.vars.borrow().iter().rev().find(|(k, _)| Arc::ptr_eq(k, name)) {
                return Some(v.clone());
            }
            match env.parent.as_deref() {
                Some(p) => env = p,
                None => break,
            }
        }
        global.0.borrow().get(&(Arc::as_ptr(name) as *const u8 as usize)).cloned()
    }
}

// E: the proposal. A symbol is a u32 id into a process-wide table; a frame
// is a small Vec of (id, value) in one runtime; the globals are a Vec of
// cells indexed by id.
struct EnvE {
    vars: RefCell<Vec<(u32, V)>>,
    parent: Option<Rc<EnvE>>,
}
struct GlobalE(RefCell<Vec<Option<V>>>);
impl EnvE {
    fn get(&self, name: u32, global: &GlobalE) -> Option<V> {
        let mut env = self;
        loop {
            if let Some((_, v)) = env.vars.borrow().iter().rev().find(|(k, _)| *k == name) {
                return Some(v.clone());
            }
            match env.parent.as_deref() {
                Some(p) => env = p,
                None => break,
            }
        }
        global.0.borrow().get(name as usize)?.clone()
    }
}

// D: lexical addresses resolved when the closure is made: (depth, index).
struct EnvD {
    vars: RefCell<Vec<V>>,
    parent: Option<Rc<EnvD>>,
}
impl EnvD {
    fn get(&self, depth: usize, index: usize) -> V {
        let mut env = self;
        for _ in 0..depth {
            env = env.parent.as_deref().unwrap();
        }
        env.vars.borrow()[index].clone()
    }
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn time(iters: usize, mut f: impl FnMut()) -> f64 {
    let mut samples = Vec::new();
    for _ in 0..9 {
        let t = Instant::now();
        for _ in 0..iters {
            f();
        }
        samples.push(t.elapsed().as_secs_f64() * 1e9 / iters as f64);
    }
    median(samples)
}

fn main() {
    const N: usize = 200_000;
    let names: Vec<String> = (0..2000).map(|i| format!("global-name-{i}")).collect();
    let syms: Vec<Sym> = names.iter().map(|n| Arc::from(n.as_str())).collect();
    let params = ["a", "b", "c"];
    let psyms: Vec<Sym> = params.iter().map(|&p| Arc::from(p)).collect();
    let lets: Vec<Sym> = ["l1", "l2", "l3", "l4", "l5", "l6"].iter().map(|&p| Arc::from(p)).collect();

    // Roots with 2000 globals.
    let root_a = Arc::new(EnvA {
        vars: RwLock::new(names.iter().map(|n| (n.clone(), V::Num(1.0))).collect()),
        funcs: RwLock::new(HashMap::new()),
        macros: RwLock::new(HashMap::new()),
        parent: None,
    });
    let global_b = GlobalB(RwLock::new(syms.iter().map(|s| (Arc::as_ptr(s) as *const u8 as usize, V::Num(1.0))).collect()));
    let global_c = GlobalC(RefCell::new(syms.iter().map(|s| (Arc::as_ptr(s) as *const u8 as usize, V::Num(1.0))).collect()));
    let root_b = Arc::new(EnvB { vars: RwLock::new(Vec::new()), parent: None });
    let root_c = Rc::new(EnvC { vars: RefCell::new(Vec::new()), parent: None });
    let global_e = GlobalE(RefCell::new((0..2010).map(|_| Some(V::Num(1.0))).collect()));
    let root_e = Rc::new(EnvE { vars: RefCell::new(Vec::new()), parent: None });
    let pids: [u32; 3] = [2000, 2001, 2002];
    let mut deep_e = root_e.clone();
    let root_d = Rc::new(EnvD { vars: RefCell::new(vec![V::Num(1.0)]), parent: None });

    // Six nested lets of one binding each, as in the plan's depth 6 row.
    let mut deep_a = root_a.clone();
    let mut deep_b = root_b.clone();
    let mut deep_c = root_c.clone();
    let mut deep_d = root_d.clone();
    for (i, l) in lets.iter().enumerate() {
        let a = EnvA::child(&deep_a);
        a.vars.write().unwrap().insert(l.to_string(), V::Num(i as f64));
        deep_a = a;
        deep_b = Arc::new(EnvB { vars: RwLock::new(vec![(l.clone(), V::Num(i as f64))]), parent: Some(deep_b) });
        deep_c = Rc::new(EnvC { vars: RefCell::new(vec![(l.clone(), V::Num(i as f64))]), parent: Some(deep_c) });
        deep_e = Rc::new(EnvE { vars: RefCell::new(vec![(2003 + i as u32, V::Num(i as f64))]), parent: Some(deep_e) });
        deep_d = Rc::new(EnvD { vars: RefCell::new(vec![V::Num(i as f64)]), parent: Some(deep_d) });
    }
    let global = &names[1234];
    let gsym = &syms[1234];

    for round in 0..3 {
        println!("round {round}");
        // 1. A call with three arguments: build the frame, read each
        //    parameter once, drop the frame.
        let call_a = time(N, || {
            let f = EnvA::child(&root_a);
            for (p, v) in params.iter().zip([1.0, 2.0, 3.0]) {
                f.vars.write().unwrap().insert(p.to_string(), V::Num(v));
            }
            for p in params {
                black_box(f.get(p));
            }
        });
        let call_b = time(N, || {
            let mut vars = Vec::with_capacity(3);
            for (p, v) in psyms.iter().zip([1.0, 2.0, 3.0]) {
                vars.push((p.clone(), V::Num(v)));
            }
            let f = Arc::new(EnvB { vars: RwLock::new(vars), parent: Some(root_b.clone()) });
            for p in &psyms {
                black_box(f.get(p, &global_b));
            }
        });
        let call_c = time(N, || {
            let mut vars = Vec::with_capacity(3);
            for (p, v) in psyms.iter().zip([1.0, 2.0, 3.0]) {
                vars.push((p.clone(), V::Num(v)));
            }
            let f = Rc::new(EnvC { vars: RefCell::new(vars), parent: Some(root_c.clone()) });
            for p in &psyms {
                black_box(f.get(p, &global_c));
            }
        });
        let call_e = time(N, || {
            let mut vars = Vec::with_capacity(3);
            for (&p, v) in pids.iter().zip([1.0, 2.0, 3.0]) {
                vars.push((p, V::Num(v)));
            }
            let f = Rc::new(EnvE { vars: RefCell::new(vars), parent: Some(root_e.clone()) });
            for &p in &pids {
                black_box(f.get(p, &global_e));
            }
        });
        let call_d = time(N, || {
            let f = Rc::new(EnvD { vars: RefCell::new(vec![V::Num(1.0), V::Num(2.0), V::Num(3.0)]), parent: Some(root_d.clone()) });
            for i in 0..3 {
                black_box(f.get(0, i));
            }
        });
        println!("  call, 3 args       A {call_a:6.1}  B {call_b:6.1}  C {call_c:6.1}  E {call_e:6.1}  D {call_d:6.1} ns");

        // 2. A global read from under six lets.
        let deep_ga = time(N, || {
            black_box(deep_a.get(global));
        });
        let deep_gb = time(N, || {
            black_box(deep_b.get(gsym, &global_b));
        });
        let deep_gc = time(N, || {
            black_box(deep_c.get(gsym, &global_c));
        });
        let deep_ge = time(N, || {
            black_box(deep_e.get(1234, &global_e));
        });
        let deep_gd = time(N, || {
            black_box(deep_d.get(6, 0));
        });
        println!("  global, depth 6    A {deep_ga:6.1}  B {deep_gb:6.1}  C {deep_gc:6.1}  E {deep_ge:6.1}  D {deep_gd:6.1} ns");

        // 3. The outermost let's variable from under the other five.
        let l1a = time(N, || {
            black_box(deep_a.get("l1"));
        });
        let l1b = time(N, || {
            black_box(deep_b.get(&lets[0], &global_b));
        });
        let l1c = time(N, || {
            black_box(deep_c.get(&lets[0], &global_c));
        });
        let l1e = time(N, || {
            black_box(deep_e.get(2003, &global_e));
        });
        let l1d = time(N, || {
            black_box(deep_d.get(5, 0));
        });
        println!("  local, depth 5     A {l1a:6.1}  B {l1b:6.1}  C {l1c:6.1}  E {l1e:6.1}  D {l1d:6.1} ns");
    }
    println!(
        "sizes: EnvA {} B, EnvB {} B, EnvC {} B, EnvD {} B (plus the tables)",
        std::mem::size_of::<EnvA>(),
        std::mem::size_of::<EnvB>(),
        std::mem::size_of::<EnvC>(),
        std::mem::size_of::<EnvD>()
    );
}
