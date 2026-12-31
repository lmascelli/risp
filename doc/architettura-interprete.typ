#import "style.typ": *

#show: preamble.with(
  title: "L'interprete Lisp di rsedit",
  subtitle: [Come funziona, dal testo al valore --- manuale per lo sviluppatore],
)

#set text(lang: "it")

// Le figure di questo manuale disegnano il codice in linea piccolo, così una
// casella può nominare un tipo e restare leggibile.
#let canvas = canvas.with(code-size: 7.4pt)
// Nelle celle strette il testo giustificato apre spazi enormi tra le parole.
#show table: set par(justify: false)

// Un estratto di codice: l'etichetta dice da dove viene. Gli estratti sono
// semplificati (commenti tolti, generici abbreviati), mai inventati: ogni riga
// corrisponde a una riga del sorgente indicato.
#let estratto(origine, corpo) = block(breakable: false, above: 0.9em, below: 0.9em)[
  #text(size: 8pt, fill: dim)[da #raw(origine) --- estratto semplificato]
  #v(-0.45em)
  #code-block-size.update(7.8pt)
  #corpo
  #code-block-size.update(9pt)
]

// Un rimando a una scheda del vecchio rapporto sui problemi; l'Appendice A di
// doc/todo.txt dice in quale scheda RISP-NN e confluita.
#let rapporto(id) = text(size: 0.85em, fill: warm)[(→ #id)]

#outline(depth: 2, indent: auto)

// ===========================================================================
= Introduzione
// ===========================================================================

Questo manuale spiega come funziona Risp, l'interprete Lisp il cui sorgente
vive in `src/`. Segue un'espressione dal testo sorgente fino al valore e, a
ogni tappa, descrive le strutture che attraversa, l'algoritmo che le
trasforma e il motivo per cui l'algoritmo è fatto così. È scritto per chi deve
modificare l'interprete, estenderlo o incorporarlo in un altro programma.

L'interprete è #emph[agnostico rispetto al contesto]. Non conosce buffer,
finestre, tasti o file: ogni suo tipo è generico su un parametro
`T: LispContext`, e l'editor è soltanto uno dei `T` possibili. Il manuale
compagno, #emph[L'editor di rsedit] (`architettura-editor.typ`, nel repository
di rsedit), descrive l'altro lato del confine. Il documento `lisp-fibers.typ` approfondisce la
storia e le scelte di progetto delle fiber; qui se ne descrive il meccanismo.

#key[
  Il confine è verificato, non solo dichiarato: Risp è un crate a sé, che non
  dipende da rsedit, quindi un suo file che nominasse un tipo dell'editor non
  compilerebbe. Tutto ciò che questo manuale dice vale per qualunque host
  incorpori l'interprete, compreso il contesto vuoto `()` usato dai test.
]

== Come leggere questo manuale

Il @panoramica dà il quadro d'insieme: i file, le quattro strutture portanti e
il viaggio di un'espressione, con due esempi seguiti passo per passo. I capitoli
dal @modello-dati al @thread descrivono ciascun meccanismo nell'ordine in cui
un'espressione lo incontra: i dati, il lettore, gli ambienti, il valutatore, gli
errori, le fiber, il carburante, i thread. Gli ultimi capitoli sono di
riferimento: il contratto con l'host, le primitive di base, le differenze da
Emacs Lisp e le ricette per estendere l'interprete.

Gli estratti di codice sono presi dal sorgente e semplificati: commenti tolti,
parametri generici abbreviati, rami di errore ripetitivi riassunti. Ogni riga di
un estratto corrisponde a una riga del file indicato sopra di esso.

== Comportamento e difetti

Questo manuale descrive il comportamento #emph[attuale] del codice, anche dove
quel comportamento è un difetto. I difetti sono descritti, con la loro
riproduzione e una correzione proposta, nelle schede RISP-NN di
`doc/todo.txt`. Un rimando come #rapporto("INT-6") nomina una scheda del
vecchio #emph[Rapporto sui problemi del codice], che non esiste più:
l'Appendice A di `doc/todo.txt` dice in quale scheda RISP-NN è confluita.
Quando il difetto viene corretto, si aggiorna la descrizione qui e si toglie
il rimando.

== Convenzioni

- I nomi in `monospazio` sono identificatori del codice: tipi e funzioni Rust
  (`eval_step`), primitive e forme Lisp (`condition-case`), file (`eval.rs`).
  I percorsi sono relativi a `src/`.
- «Forma» indica sempre un pezzo di #emph[codice]; «valore» o «dato» un
  risultato. La distinzione ha una controparte precisa nei tipi
  (@sintassi-dati).
- Nei diagrammi le caselle grigie sono dati, quelle bianche sono funzioni o
  passi, quelle azzurre appartengono all'host, quelle rosate sono errori.

// ===========================================================================
= Panoramica <panoramica>
// ===========================================================================

== I file e i livelli

#ref-table(
  columns: (auto, 1fr),
  header: ([File], [Contenuto]),
  [`lib.rs`], [Dichiarazione dei moduli e superficie pubblica del crate (@esporta); con la feature `mimalloc`, l'allocatore (@allocatore).],
  [`context.rs`], [Il trait `LispContext`: il contratto con l'host (@contratto).],
  [`lispexp.rs`], [`LispExp`, il tipo di ogni valore e di ogni forma; l'obarray dei simboli; uguaglianza e stampa.],
  [`types.rs`], [`ConsCell`, `Lambda`, `SharedAtom`, `Frame`, `FiberState`, `SharedFiber`, `LispPrimitive`.],
  [`parser.rs`], [Il lettore: lexer a stati e parser con una pila esplicita (@lettore); `form_to_data`.],
  [`printer.rs`], [`write_readable`: la stampa che il lettore rilegge in un valore uguale.],
  [`json.rs`], [`parse_json` e `write_json`, anch'essi con una pila esplicita.],
  [`source_map.rs`], [`SourceMap` e `Location`: la posizione nel testo di ogni forma letta.],
  [`environment.rs`], [`Env`: variabili, funzioni, macro e proprietà dei simboli (@ambienti).],
  [`eval.rs`], [Il valutatore: trampolino, forme speciali, chiamate, sospensioni (@valutatore).],
  [`prepared/`], [Le chiusure preparate: i nomi risolti una volta sola (@preparate). `compile.rs` legge il corpo, `run.rs` lo esegue, `slots.rs` tiene le variabili, `mod.rs` decide quando.],
  [`store.rs`], [Il posto che `aset` cambia, e come (@aset).],
  [`error.rs`], [`EvalError`: errori e uscite non locali (@errori).],
  [`utils.rs`], [Arità, grammatica dei parametri, legame degli argomenti, conversione dati → forme, mappatura errori → condizioni.],
  [`fuel.rs`], [Il meccanismo del carburante (@carburante). Non dipende da nulla e il valutatore non lo usa direttamente: serve all'host per implementare `consume_fuel`.],
  [`handshake.rs`], [`bootstrap_vm`: crea l'ambiente radice, installa le primitive e verifica che l'interprete funzioni.],
  [`module/`], [Il confine con i moduli scritti in C, con tutto il codice `unsafe` della libreria salvo quello dei kernel (@moduli-c, @unsafe-kernel): `table.rs`, la tabella che ricevono; `mod.rs`, le loro chiamate; `loader.rs`, come si caricano e si scollegano; `loaded.rs`, che cosa tengono in comune le funzioni di un modulo; `library.rs`, le librerie del sistema. L'intestazione per C, `include/risp_module.h`, la scrive `build.rs`: stanno accanto a `src/`.],
  [`kernel/`], [I kernel, le funzioni con i tipi dichiarati di `defkernel` (@kernel): in `mod.rs` la loro firma e `kernel-status`; in `native/`, con la feature `native-kernels`, il loro codice macchina.],
  [`base/`], [Le 157 primitive indipendenti dall'host, in sedici moduli, e le sette macro del preludio (@primitive-base).],
  [`tests/`], [I test dell'interprete, eseguiti con il contesto `()`.],
)

I file formano livelli: ognuno usa quelli sotto di sé e mai quelli sopra. La
figura è ricavata dalle righe `use` dei sorgenti; una freccia significa «usa».
Le dipendenze che scavalcano un livello non sono disegnate: `handshake.rs`, per
esempio, chiama direttamente anche `eval` e `Parser`.

#canvas(height: 6.3cm)[
  #node(4.6cm, 0.4cm, 9.0cm, 0.7cm, [`handshake.rs` --- la radice, le primitive, la verifica])
  #node(11.4cm, 0.4cm, 3.4cm, 0.7cm, [`module/` --- C])
  #node(6.6cm, 1.6cm, 13.0cm, 0.7cm, [`base/` --- 157 primitive di base e 7 macro], fill: paper)
  #node(4.9cm, 2.8cm, 9.6cm, 0.7cm, [`eval.rs` --- il valutatore])
  #node(11.6cm, 2.8cm, 3.0cm, 0.7cm, [`parser.rs`])
  #node(1.65cm, 4.0cm, 3.1cm, 0.7cm, [`environment.rs`])
  #node(5.0cm, 4.0cm, 2.4cm, 0.7cm, [`utils.rs`])
  #carrow((3.8cm, 4.0cm), (3.2cm, 4.0cm))
  #node(8.05cm, 4.0cm, 2.9cm, 0.7cm, [`error.rs`])
  #node(6.6cm, 5.3cm, 13.0cm, 0.75cm, [`lispexp.rs` · `types.rs` · `context.rs` --- i tipi, che si nominano a vicenda], fill: paper)
  #carrow((4.6cm, 0.75cm), (4.6cm, 1.25cm))
  #carrow((11.4cm, 0.75cm), (11.4cm, 1.25cm))
  #carrow((4.9cm, 1.95cm), (4.9cm, 2.45cm))
  #carrow((11.6cm, 1.95cm), (11.6cm, 2.45cm))
  #carrow((2.6cm, 3.15cm), (1.65cm, 3.65cm))
  #carrow((5.0cm, 3.15cm), (5.0cm, 3.65cm))
  #carrow((7.2cm, 3.15cm), (8.05cm, 3.65cm))
  #carrow((1.65cm, 4.35cm), (1.65cm, 4.92cm))
  #carrow((5.0cm, 4.35cm), (5.0cm, 4.92cm))
  #carrow((8.05cm, 4.35cm), (8.05cm, 4.92cm))
  #carrow((11.6cm, 3.15cm), (11.6cm, 4.92cm))
  #node(14.9cm, 2.8cm, 2.4cm, 0.7cm, [`fuel.rs`], stroke-colour: dim)
  #note(13.75cm, 3.3cm)[nessuna dipendenza;\ lo usa l'host]
]

== Le quattro strutture portanti

Quasi tutto l'interprete è il gioco di quattro tipi. Conviene conoscerli prima
di leggere qualunque altra cosa.

#ref-table(
  columns: (2.6cm, 1fr, 1fr),
  header: ([Tipo], [Che cos'è], [Chi lo crea e chi lo consuma]),
  [`LispExp<T>`], [Ogni valore e ogni pezzo di codice: numeri, simboli, stringhe, liste, chiusure, primitive, atomi, fiber (@modello-dati).], [Lo crea il lettore (dal testo) o una primitiva (a tempo di esecuzione); lo consuma il valutatore.],
  [`Env<T>`], [Una catena di tabelle che associa nomi a valori, in tre spazi dei nomi separati (@ambienti).], [Lo crea `bootstrap_vm` (la radice) e ogni chiamata, `let`, ciclo o fiber (un anello figlio); lo consultano il valutatore e le primitive.],
  [`EvalError<T>`], [Il ramo `Err` di ogni valutazione: un errore, un `throw` o una sospensione (@errori).], [Lo producono le forme e le primitive; lo fermano `catch`, `condition-case`, `resume`, oppure arriva all'host.],
  [`T: LispContext`], [L'host: chi paga il carburante, tiene la pila delle chiamate e riceve la diagnostica (@contratto).], [Lo fornisce l'host; il valutatore lo riceve per riferimento a ogni passo.],
)

== Il percorso di un'espressione

Un programma attraversa sempre le stesse tappe. La figura le mostra con il
tipo che passa dall'una all'altra.

#canvas(height: 6.7cm)[
  #node(3.4cm, 0.4cm, 4.2cm, 0.7cm, [testo sorgente (`&str`)], fill: paper)
  #carrow((3.4cm, 0.75cm), (3.4cm, 1.2cm))
  #node(3.4cm, 1.6cm, 4.2cm, 0.8cm, [`Parser`: lexer + parser])
  #arrow((3.4cm, 2.0cm), (3.4cm, 2.45cm), label: [`next()`], label-dx: 5pt, label-dy: -5pt)
  #node(3.4cm, 2.85cm, 4.2cm, 0.8cm, [`LispExp::Form` (sintassi)], fill: paper)
  #arrow((3.4cm, 3.25cm), (3.4cm, 3.75cm), label: [`eval`], label-dx: 5pt, label-dy: -5pt)
  #node(3.4cm, 4.2cm, 4.2cm, 0.9cm, [*valutatore*\ trampolino di `eval_step`])
  #carrow((2.4cm, 4.65cm), (2.0cm, 5.4cm))
  #carrow((4.4cm, 4.65cm), (4.8cm, 5.4cm))
  #node(2.0cm, 5.9cm, 2.6cm, 0.9cm, [`Ok(LispExp)`\ un valore], fill: paper)
  #node(4.8cm, 5.9cm, 2.6cm, 0.9cm, [`Err(EvalError)`\ errore o salto], fill: warm.lighten(85%))

  #node(12.2cm, 0.5cm, 6.2cm, 0.8cm, [`base/`: le primitive di base], fill: paper)
  #carrow((12.2cm, 0.9cm), (12.2cm, 1.95cm), label: [installate da `bootstrap_vm`], dx: 2.0cm)
  #node(12.2cm, 2.45cm, 6.2cm, 1.0cm, [`Env`: catena di tabelle\ variabili · funzioni · macro · proprietà])
  #carrow((12.2cm, 3.85cm), (12.2cm, 2.95cm), label: [registra le sue primitive], dx: 1.9cm, colour: accent)
  #node(12.2cm, 4.35cm, 6.2cm, 1.0cm, [`T: LispContext` (l'host)\ carburante · pila delle chiamate · diagnostica], fill: accent.lighten(85%))
  #carrow((5.5cm, 3.95cm), (9.1cm, 2.6cm), label: [cerca e lega i nomi], dy: -8pt)
  #carrow((5.5cm, 4.45cm), (9.1cm, 4.45cm), label: [`consume_fuel(1)` a ogni passo], dy: -7pt, colour: accent)
]

- Il #emph[lettore] (`Parser`) produce un albero di `LispExp`. Le liste del
  codice sono `LispExp::Form`, cioè vettori, non catene di cons
  (@sintassi-dati).
- Il #emph[valutatore] (`eval`) riduce l'albero in un ciclo, il trampolino, che
  esegue le chiamate in coda senza consumare lo stack di Rust (@trampolino).
- L'#emph[ambiente] (`Env`) è una catena di tabelle: ogni chiamata di funzione
  e ogni `let` ne aggiunge un anello (@ambienti).
- Il #emph[contesto] è l'host. Il valutatore lo chiama a ogni passo per far
  pagare il carburante, e in pochi altri punti per la pila delle chiamate, le
  pulizie e i nuovi thread (@contratto). Le primitive dell'host non passano dal
  contesto: l'host le registra nella stessa radice delle primitive di base, e
  il valutatore le trova per nome come tutte le altre.
- Il risultato è un `Result`. Il ramo `Err` porta sia gli errori sia le uscite
  non locali --- `throw`, `signal` e `yield` --- perché in Rust srotolare lo
  stack si fa propagando un `Err` con `?` (@errori).

Il punto d'ingresso per un host è quindi sempre lo stesso:

```rust
let env = bootstrap_vm(&ctx)?;                 // ambiente radice + primitive
let ast = Parser::new("(+ 1 2)").next()?;      // testo -> LispExp
let value = eval(&ast, env.clone(), &ctx)?;    // LispExp -> valore
```

== Primo esempio: una chiamata a una primitiva

Il diagramma di sequenza segue la valutazione di `(+ 1 (* 2 3))`. Il tempo
scorre verso il basso; le frecce continue sono chiamate, quelle tratteggiate
risposte.

#canvas(height: 9.7cm)[
  #lane(1.5cm, 0.0cm, 9.6cm, [`eval`])
  #lane(5.2cm, 0.0cm, 9.6cm, [`eval_step_permitted`], w: 3.4cm)
  #lane(8.9cm, 0.0cm, 9.6cm, [`Env`])
  #lane(11.7cm, 0.0cm, 9.6cm, [`ctx` (l'host)], fill: accent.lighten(85%))
  #lane(14.6cm, 0.0cm, 9.6cm, [primitiva `+`])

  #msg(1.5cm, 5.2cm, 1.2cm, [`(+ 1 (* 2 3))`])
  #msg(5.2cm, 11.7cm, 1.7cm, [`consume_fuel(1)`], colour: accent)
  #msg(5.2cm, 8.9cm, 2.2cm, [`get_macro("+")`])
  #msg(8.9cm, 5.2cm, 2.65cm, [`None`], dash: "dashed")
  #seq-note(5.4cm, 2.85cm)[`+` non è una forma speciale né una macro:\ si valutano gli argomenti, da sinistra]
  #msg(5.2cm, 1.5cm, 3.8cm, [`eval(1)`])
  #msg(1.5cm, 5.2cm, 4.25cm, [`Ok(1)`], dash: "dashed")
  #msg(5.2cm, 1.5cm, 4.8cm, [`eval((* 2 3))`])
  #seq-note(0.15cm, 5.0cm)[stesso percorso,\ un livello più giù]
  #msg(1.5cm, 5.2cm, 5.85cm, [`Ok(6)`], dash: "dashed")
  #msg(5.2cm, 8.9cm, 6.35cm, [`get_function("+")`])
  #msg(8.9cm, 5.2cm, 6.8cm, [`Primitive`], dash: "dashed")
  #msg(5.2cm, 11.7cm, 7.3cm, [`push_call_frame("+")`], colour: accent)
  #msg(5.2cm, 14.6cm, 7.8cm, [`pointer(&[1, 6], env, ctx)`])
  #msg(14.6cm, 5.2cm, 8.25cm, [`Ok(7)`], dash: "dashed")
  #msg(5.2cm, 11.7cm, 8.75cm, [`pop_call_frame()`], colour: accent)
  #msg(5.2cm, 1.5cm, 9.25cm, [`Done(7)`], dash: "dashed")
]

Il ciclo di `eval` riceve `Done(7)` e restituisce `Ok(7)`. Ogni passo di
`eval_step_permitted` costa un'unità di carburante, e qui i passi sono cinque:
la forma esterna, `1`, la forma interna, `2` e `3`. Le teste `+` e `*` non si
valutano: sono nomi cercati nello spazio delle funzioni. Un simbolo in testa a
una forma non è mai una variabile.

== Secondo esempio: una funzione ricorsiva in coda

La funzione seguente calcola il fattoriale con un accumulatore. La chiamata
ricorsiva è l'ultima cosa che il ramo «altrimenti» dell'`if` fa, cioè è in
#emph[posizione di coda].

```lisp
(defun fatt (n acc)
  (if (= n 0) acc (fatt (- n 1) (* n acc))))
(fatt 3 1)   ; => 6
```

La tabella segue il ciclo di `eval` (il trampolino, @trampolino) durante la
valutazione di `(fatt 3 1)`. Ogni riga è un giro del ciclo: la forma corrente,
l'ambiente in cui va valutata e ciò che il passo restituisce.

#ref-table(
  columns: (0.9cm, 4.1cm, 1.6cm, 1fr),
  header: ([N.], [Forma corrente], [Amb.], [Esito del passo]),
  [1], [`(fatt 3 1)`], [radice], [argomenti valutati (3, 1); nuovo ambiente E1 figlio della radice con `n=3`, `acc=1`; il corpo ha una sola forma, quindi `TailCall((if …), E1)`],
  [2], [`(if (= n 0) acc (fatt …))`], [E1], [la condizione è falsa: `TailCall((fatt (- n 1) (* n acc)), E1)`],
  [3], [`(fatt (- n 1) (* n acc))`], [E1], [argomenti 2 e 3; E2 figlio della #emph[radice] con `n=2`, `acc=3`; `TailCall((if …), E2)`],
  [4], [`(if …)`], [E2], [`TailCall((fatt …), E2)`],
  [5], [`(fatt …)`], [E2], [E3 con `n=1`, `acc=6`; `TailCall((if …), E3)`],
  [6, 7], [`(if …)`, `(fatt …)`], [E3], [E4 con `n=0`, `acc=6`; `TailCall((if …), E4)`],
  [8], [`(if (= n 0) acc …)`], [E4], [la condizione è vera: `TailCall(acc, E4)`],
  [9], [`acc`], [E4], [`Done(6)`: il ciclo restituisce `Ok(6)`],
)

Il ciclo non cresce: ogni chiamata in coda #emph[sostituisce] la coppia
(forma, ambiente) corrente invece di aggiungere un frame allo stack di Rust.
Gli ambienti E1…E4 non si annidano l'uno nell'altro: ognuno è figlio
dell'ambiente in cui `fatt` è stata #emph[definita], la radice (@scope). Gli
argomenti, invece, sono valutati con chiamate ricorsive a `eval`, perché il
loro valore serve prima della chiamata: è la differenza tra una ricorsione in
coda, che non consuma stack, e una che non lo è (@trampolino).

== Gli invarianti su cui si regge tutto

Sei regole attraversano tutto il codice. Ogni scelta descritta nei capitoli
successivi ne è una conseguenza.

+ *Il codice è `Form`, i dati sono `Cons`.* Il lettore produce vettori,
  perché il valutatore accede alle liste di codice per posizione; i valori sono
  catene di celle, perché `car` e `cdr` devono costare O(1) (@sintassi-dati).
+ *Clonare non copia.* Ogni contenitore sta dietro un `Arc`: il valutatore
  clona forme, valori e ambienti a ogni passo, e ogni clone costa un incremento
  di un contatore.
+ *Un passo, un'unità di carburante.* Il valutatore paga all'ingresso di ogni
  passo, prima di sapere che cosa farà (@carburante).
+ *Errori, salti e sospensioni sono tutti `Err`.* Lo srotolamento dello stack
  è affidato a `?`, e nessuna funzione intermedia deve sapere che cosa la sta
  attraversando (@errori).
+ *Nessun lock resta preso mentre gira codice Lisp.* La ricerca negli ambienti
  prende un lock alla volta; `resume` toglie la pila della fiber e rilascia il
  lock prima di eseguirla.
+ *L'interprete non conosce l'host.* Tutto ciò che dipende dall'host passa
  dai metodi di `LispContext` o dalle primitive che l'host registra.

// ===========================================================================
= Il modello dei dati <modello-dati>
// ===========================================================================

== `LispExp`, il tipo di tutto

Ogni valore e ogni pezzo di codice è un `LispExp<T>`. Il parametro `T` è il
contesto: compare qui perché alcune varianti (lambda, primitive, fiber)
racchiudono codice che, eseguito, avrà bisogno dell'host.

#estratto("lispexp.rs")[
```rust
#[non_exhaustive]
pub enum LispExp<T: LispContext> {
    Form(Arc<Vec<LispExp<T>>>),          // sintassi: ciò che produce il lettore
    Cons(Arc<ConsCell<T>>),              // dati: una cella di lista
    Vector(Arc<Vec<LispExp<T>>>),
    Map(Arc<HashMap<String, LispExp<T>>>),
    Number(f64),
    Symbol(Arc<String>),                 // internato nell'obarray
    String(Arc<String>),
    Lambda(Arc<Lambda<T>>),
    Primitive(Arc<Primitive<T>>),        // un puntatore a fn e la sua docstring
    Native(Arc<Native<T>>),              // una Fn con uno stato, e la sua docstring
    Atom(SharedAtom<T>),                 // Arc<RwLock<LispExp<T>>>
    HashTable(SharedHashTable<T>),       // Arc<RwLock<HashTable<T>>>
    Fiber(SharedFiber<T>),               // Arc<RwLock<FiberState<T>>>
}
```
]

L'enumerazione è `#[non_exhaustive]`: una variante nuova non rompe gli ospiti,
che in un `match` su `LispExp` devono avere un ramo `_`.

#ref-table(
  columns: (auto, auto, 1fr),
  header: ([Variante], [Contenuto], [Note]),
  [`Form`], [`Arc<Vec<LispExp>>`], [Un nodo di #emph[sintassi]: ciò che il lettore produce e `eval` smista. Mai un valore a tempo di esecuzione.],
  [`Cons`], [`Arc<ConsCell>`], [Una lista di #emph[dati]. Termina in `nil` (lista propria) o in altro (lista puntata).],
  [`Vector`], [`Arc<Vec<LispExp>>`], [`[a b c]`. Valutare un vettore ne valuta gli elementi.],
  [`Map`], [`Arc<HashMap<String, LispExp>>`], [`{chiave valore ...}`. Chiavi simbolo o stringa, conservate come testo; valutarla ne valuta i valori. L'ordine di inserimento non è conservato: la stampa e le primitive seguono l'ordine delle chiavi.],
  [`Number`], [`f64`], [L'unico tipo numerico. Si stampa come intero quando lo è (`3`, non `3.0`).],
  [`Symbol`], [`Arc<String>`, internato], [Due simboli con lo stesso nome condividono lo stesso `Arc`.],
  [`String`], [`Arc<String>`], [Immutabile; clonarla costa un incremento del contatore.],
  [`Lambda`], [`Arc<Lambda>`], [Una chiusura: parametri, corpo e ambiente catturato. Sono `Lambda` anche le funzioni di `defun` e le macro.],
  [`Primitive`], [`Arc<Primitive>`], [Una funzione scritta in Rust: `pointer`, il puntatore a `fn`, e `doc`.],
  [`Native`], [`Arc<Native>`], [Una funzione dell'host che porta con sé uno stato, come quelle dei moduli in C (@moduli-c): `callback` e `doc`.],
  [`Atom`], [`SharedAtom`], [Un contenitore mutabile di un valore; attraversa i thread.],
  [`HashTable`], [`SharedHashTable`], [Una tabella hash mutabile, di `make-hash-table`: `puthash` la modifica sul posto, senza copiarla come fa `map-insert` con una mappa. Confronta le chiavi con `eq`, `eql` o `equal`; l'hash di `equal` legge al più 32 nodi e 64 byte per stringa, così una chiave lunga o ciclica costa quanto una corta. Le voci restano nell'ordine del primo inserimento; `maphash` percorre quelle presenti quando comincia. Attraversa i thread come un atomo.],
  [`Fiber`], [`SharedFiber`], [Un programma sospendibile (@fiber).],
)

=== Un valore sta in due parole <due-parole>

Ogni variante ha un campo solo, di una parola: con l'etichetta un `LispExp`
occupa 16 byte. Il valutatore sposta valori di continuo, negli argomenti, negli
slot e nelle risposte, e due parole una funzione le restituisce nei registri
(@preparate). Per questo `Primitive` e `Native` tengono i loro campi dietro un
`Arc`: messi nella variante porterebbero a 32 byte ogni valore, anche un
numero. Una variante nuova deve rispettare la misura, che `prepared_tests`
controlla.

== Clonare non copia

Tutti i contenitori stanno dietro un `Arc`: clonare un `LispExp` non copia mai
i dati, incrementa un contatore. Per questo il valutatore può clonare forme e
valori a ogni passo senza preoccuparsi del costo. La figura mostra due
variabili che condividono la stessa lista e una forma che nomina una delle due.

#canvas(height: 3.6cm)[
  #node(1.2cm, 0.5cm, 1.6cm, 0.6cm, [`a`], fill: paper)
  #node(1.2cm, 1.5cm, 1.6cm, 0.6cm, [`b`], fill: paper)
  #node(4.6cm, 1.0cm, 1.5cm, 0.6cm, [1 | •])
  #node(6.9cm, 1.0cm, 1.5cm, 0.6cm, [2 | •])
  #node(9.2cm, 1.0cm, 1.5cm, 0.6cm, [3 | `nil`])
  #carrow((2.0cm, 0.5cm), (3.85cm, 0.9cm))
  #carrow((2.0cm, 1.5cm), (3.85cm, 1.1cm))
  #carrow((5.2cm, 1.0cm), (6.15cm, 1.0cm))
  #carrow((7.5cm, 1.0cm), (8.45cm, 1.0cm))
  #node(12.9cm, 1.0cm, 3.8cm, 0.6cm, [`Form[car, b]`], fill: paper)
  #note(10.4cm, 1.75cm)[la forma contiene il simbolo `b`, non la lista:\ è codice, e `b` sarà cercato quando la forma è valutata]
  #note(0.2cm, 2.5cm)[`(setq a '(1 2 3))` · `(setq b a)`: un solo `Arc<ConsCell>` per cella, condiviso. Nessuna copia.\ `(eq a b)` è vero perché è la stessa cella; `(equal a b)` lo sarebbe anche per due copie distinte.]
]

La condivisione è sicura perché le liste sono #emph[immutabili]: non esistono
`setcar` né `setcdr`, e nessuna primitiva modifica una cella esistente. Le
primitive che «cambiano» una lista (`append`, `reverse`, `add-to-list`) ne
costruiscono una nuova. I contenitori che si possono modificare sul posto, agli
occhi di chiunque li tenga, sono l'atomo e la tabella hash, che per questo hanno
un lock. `aset` non fa eccezione: cambia una variabile, non un vettore (@aset).

== Costruire e scorrere le liste

Tre costruttori creano liste di dati, e tutti piegano un vettore #emph[da
destra], perché una lista si costruisce dalla coda verso la testa:

#estratto("lispexp.rs")[
```rust
pub fn proper_list(items: Vec<LispExp<T>>) -> LispExp<T> {
    items.into_iter().rev()
        .fold(LispExp::nil(), |cdr, car| LispExp::cons(car, cdr))
}
pub fn improper_list(items: Vec<LispExp<T>>, tail: LispExp<T>) -> LispExp<T> {
    items.into_iter().rev().fold(tail, |cdr, car| LispExp::cons(car, cdr))
}
```
]

#canvas(height: 2.6cm)[
  #node(1.6cm, 0.5cm, 2.6cm, 0.6cm, [`vec![1, 2, 3]`], fill: paper)
  #note(3.2cm, 0.25cm)[`rev()` → 3, 2, 1]
  #node(1.6cm, 1.9cm, 1.6cm, 0.6cm, [`nil`])
  #carrow((2.45cm, 1.9cm), (3.55cm, 1.9cm), label: [3], dy: -7pt)
  #node(4.6cm, 1.9cm, 1.9cm, 0.6cm, [3 | `nil`])
  #carrow((5.6cm, 1.9cm), (6.7cm, 1.9cm), label: [2], dy: -7pt)
  #node(8.1cm, 1.9cm, 2.6cm, 0.6cm, [2 | (3)])
  #carrow((9.45cm, 1.9cm), (10.55cm, 1.9cm), label: [1], dy: -7pt)
  #node(12.3cm, 1.9cm, 3.2cm, 0.6cm, [1 | (2 3)])
  #note(7.0cm, 0.25cm)[ogni passo della piega: `cons(elemento, accumulato)`]
]

Per scorrere una lista ci sono due modi. `iter()` restituisce un `ConsIter`
che produce i `car` uno alla volta e si ferma al primo `cdr` che non è una
cella: una lista puntata viene vista come il suo prefisso proprio. `split_list()`
raccoglie invece `(elementi, coda finale)`, e la coda dice se la lista era
propria (`nil`) o puntata. Chi deve distinguere i due casi, come `data_to_form`
o la stampa, usa `split_list`.

== `nil`, `t` e la verità

`nil` e `t` sono simboli. Il loro `Arc` è conservato in una `OnceLock`, per cui
`LispExp::nil()` e `LispExp::t()` non toccano mai un lock: il valutatore
costruisce `nil` all'uscita di quasi ogni forma, e non deve pagare l'obarray.

#estratto("lispexp.rs")[
```rust
pub fn is_nil(&self) -> bool {
    match self {
        LispExp::Symbol(s) => s.as_str() == "nil",
        LispExp::Form(l) => l.is_empty(),     // la forma vuota ()
        _ => false,
    }
}
pub fn is_truthy(&self) -> bool { !self.is_nil() }
```
]

È falso soltanto `nil`, insieme alla forma vuota `()`; tutto il resto, compresi
`0` e la stringa vuota, è vero. I simboli che iniziano con `:` (le
#emph[keyword]) valgono sé stessi, come `nil` e `t`, senza bisogno di essere
legati: il valutatore li riconosce prima di cercare la variabile (@smistamento).

== L'obarray <obarray>

L'obarray è la tabella dei nomi dei simboli: `intern(nome)` restituisce
l'#emph[unico] `Arc<String>` per quel nome, così due simboli vivi con lo stesso
nome sono lo stesso puntatore e non occupano due volte la memoria. `eq` sui
simboli confronta comunque i nomi (`Arc` lo fa partendo dal puntatore): non
dipende dall'identità dell'allocazione.

#estratto("lispexp.rs")[
```rust
pub fn intern(name: String) -> Arc<String> {
    // il caso comune: un lock di lettura e il nome c'è già
    if let Some(found) = obarray().read().unwrap().get(&name) {
        return found.clone();
    }
    // solo la prima volta che un nome compare: il lock di scrittura
    let mut table = obarray().write().unwrap();
    if table.names.len() >= table.sweep_at && !table.names.contains_key(&name) {
        table.names.retain(|_, held| Arc::strong_count(held) > 1);
        table.sweep_at = (table.names.len() * 2).max(OBARRAY_MIN_SWEEP);
    }
    table.names
        .entry(name.clone())
        .or_insert_with(|| Arc::new(name))
        .clone()
}
```
]

La tabella è una `static` del processo, condivisa da tutti gli interpreti e da
tutti i thread. Può esserlo perché contiene soltanto nomi e mai un `LispExp`:
Rust non ammette `static` generiche, e una tabella che contenesse valori
dovrebbe essere generica su `T`. Per lo stesso motivo le #emph[proprietà] dei
simboli non stanno nel simbolo ma nell'ambiente radice (@proprieta). Nel ramo di
scrittura, `entry(...).or_insert_with` gestisce anche il caso in cui un altro
thread abbia inserito lo stesso nome tra il rilascio del lock di lettura e
l'acquisizione di quello di scrittura: vince il primo, e tutti ricevono il suo
`Arc`.

Un nome che nessun valore usa più non resta nella tabella per sempre: quando la
tabella raggiunge `sweep_at` nomi, l'inserimento di un nome nuovo toglie prima
quelli il cui `Arc` ha un solo proprietario, la tabella stessa. Sotto il lock
di scrittura nessuno può prenderne un riferimento nuovo, quindi il conto non
può risalire durante il controllo. Poi la soglia diventa il doppio dei nomi
rimasti, almeno 1024: come per il `SourceMap`, il costo delle pulizie si
distribuisce sugli inserimenti. Un programma che genera molti simboli unici
non fa quindi crescere la tabella oltre il doppio di quelli vivi. Un nome
internato di nuovo dopo la pulizia è un'altra allocazione, ma lo stesso
simbolo; le proprietà e i legami stanno nelle tabelle degli ambienti, con il
nome come chiave, e non ne risentono. `nil` e `t` restano nelle loro
`OnceLock` e non vengono mai tolti #rapporto("RISP-33").

== Uguaglianza <uguaglianza>

Il linguaggio ha due nozioni di uguaglianza, e il codice Rust ne ha una terza
su cui la seconda si appoggia.

=== `PartialEq` per `LispExp`

È scritto a mano, variante per variante:

#ref-table(
  columns: (3.2cm, 1fr),
  header: ([Coppia], [Quando sono uguali]),
  [`Cons`, `Cons`], [Confronto strutturale, #emph[iterativo] sia lungo i `cdr` sia dentro i `car`: le coppie ancora da confrontare stanno su una pila esplicita, quindi né una lista lunga né una annidata consumano lo stack. Due celle che sono lo stesso `Arc` sono uguali senza riscorrerle (`Arc::ptr_eq`, utile per una coda condivisa); il primo elemento diverso dà `false`.],
  [`Lambda`, `Lambda`], [Solo se sono la stessa chiusura (`Arc::ptr_eq`). Due chiusure scritte uguali sono diverse: confrontarle strutturalmente vorrebbe dire confrontare gli ambienti catturati.],
  [`Form`, `Vector`, `Map`], [Confronto strutturale degli elementi, sulla stessa pila esplicita.],
  [`Number`], [`f64 ==`: quindi `NaN` non è uguale nemmeno a sé stesso.],
  [`Symbol`, `String`], [Confronto del testo.],
  [`Atom`], [Stesso `Arc` (`SharedAtom` confronta con `Arc::ptr_eq`).],
  [`Fiber`], [Stessa fiber: `SharedFiber` confronta l'`Arc` condiviso (`Arc::ptr_eq`), quindi due copie dello stesso valore sono uguali.],
  [`Primitive`], [Stesso puntatore a funzione.],
  [`Native`], [Stessa chiusura Rust (`Arc::ptr_eq` sul callback).],
  [`ThreadHandle`], [Stesso thread (`Arc::ptr_eq`), come per `eq`.],
  [varianti diverse], [Mai uguali: `(1 2)` come `Form` e come `Cons` sono diversi.],
)

=== `eq`, `eql` ed `equal`

#ref-table(
  columns: (2.4cm, 1fr),
  header: ([Primitiva], [Semantica]),
  [`equal`], [È `PartialEq`: il confronto strutturale profondo descritto sopra.],
  [`eq`, `eql`], [Identità. Numeri e simboli si confrontano per valore; `nil` con `nil` (in entrambe le forme, simbolo e `()`); forme, cons, vettori, mappe e stringhe sono `eq` solo se sono #emph[la stessa] allocazione (`Arc::ptr_eq`). Lo stesso vale per lambda, atomi, fiber, thread e funzioni native; due primitive sono `eq` se hanno lo stesso puntatore a funzione (`fn_addr_eq`). Un oggetto confrontato con sé stesso è quindi sempre `eq`: `(eq f f)` vale `t` anche per una fiber.],
  [`=`, `<`, …], [Solo numeri; accettano un numero qualunque di argomenti e controllano l'intera catena (`compare_chain`).],
)

#ref-table(
  columns: (1fr, auto, auto),
  header: ([Espressione], [`eq`], [`equal`]),
  [`1` e `1.0`], [`t`], [`t`],
  [`'a` e `'a`], [`t`], [`t`],
  [`"ab"` e `"ab"` lette separatamente], [`nil`], [`t`],
  [`(list 1 2)` e `(list 1 2)`], [`nil`], [`t`],
  [`x` e `x`, con `x` una lista], [`t`], [`t`],
  [una forma vuota costruita in Rust (`LispExp::form(vec![])`) e `nil`], [`t`], [`nil`: la forma vuota e il simbolo `nil` sono varianti diverse #rapporto("INT-18")],
)

== Stampa

`Debug` è scritto a mano e produce sintassi Lisp: è ciò che finisce nell'area
dei messaggi, nei log e nei risultati di `M-:`.

#ref-table(
  columns: (2.4cm, 1fr),
  header: ([Variante], [Come si stampa]),
  [`Form`, `Cons`], [`(a b c)`; una lista puntata `(a b . c)`. Le due rappresentazioni si stampano allo stesso modo: la distinzione è interna.],
  [`Vector`, `Map`], [`[a b]`, `{chiave valore}`.],
  [`Number`], [Come intero se è finito, intero e in valore assoluto sotto $10^15$ (`3`, `-42`); altrimenti con il formato di `f64` (`1.5`, `1e300`, `inf`).],
  [`String`], [Tra virgolette, con gli escape di Rust: `"a\nb"`.],
  [`Lambda`], [`#<lambda (x &optional y &rest z)>`.],
  [`Primitive`, `Atom`], [`#<primitive>`, `#<atom>`. L'atomo non mostra il contenuto: è l'unico valore che può contenere sé stesso, e stamparlo potrebbe non finire.],
  [`Fiber`], [`#<fiber>`, `#<fiber done>`, oppure `#<fiber running>` se il lock è occupato (la stampa usa `try_read` e non aspetta).],
)

`lisp_display` (in `base/mod.rs`) è invece la conversione «per le persone»,
usata da `format` con `%s`, da `message` e da `insert`: una stringa è il suo
testo senza virgolette, un simbolo il suo nome, un numero passa da
`format_number`, tutto il resto come lo stampa `Debug`. `format_number` stampa
come intero ogni numero finito e intero, senza la soglia di $10^15$ di `Debug`
#rapporto("INT-14").

== Liberare una lista lunga

Una lista di un milione di elementi è una catena di un milione di `Arc`.
Lasciata alla distruzione automatica, ogni cella libererebbe la propria coda
dentro il proprio `drop`, e la profondità della ricorsione sarebbe la lunghezza
della lista: lo stack si esaurirebbe e il processo terminerebbe. `ConsCell`,
`LispVec` (il contenuto di `Form` e `Vector`) e `LispMap` hanno quindi un
`Drop` che stacca i figli strutturali e li libera in un ciclo, `drain`. Lo
stesso fanno `SharedAtom`, il contenitore di un atomo, ed `Env`, l'ambiente:

#estratto("types.rs")[
```rust
fn drop_cons<T: LispContext>(cell: &mut ConsCell<T>) {
    let car = take_container(&mut cell.car);
    match (car, take_container(&mut cell.cdr)) {
        (None, None) => {}
        (None, Some(LispExp::Cons(next))) | (Some(LispExp::Cons(next)), None) => {
            if let Some((car, cdr)) = release_cells(next) {
                drain(Cursor::Pair(car, cdr));
            }
        }
        (car, cdr) => drain(Cursor::Pair(car, cdr)),
    }
}
// in drain, per ogni figlio strutturale:
let child = match value {
    LispExp::Cons(cell) => {
        release_cells(cell).map(|(car, cdr)| Cursor::Pair(car, cdr))
    }
    LispExp::Form(items) | LispExp::Vector(items) => Arc::into_inner(items)
        .map(|mut owned| Cursor::Values(std::mem::take(&mut owned.0).into_iter())),
    LispExp::Map(map) => Arc::into_inner(map)
        .map(|mut owned| Cursor::Entries(std::mem::take(&mut owned.0).into_values())),
    LispExp::Atom(mut atom) => atom_contents(&mut atom).map(|v| Cursor::Pair(Some(v), None)),
    LispExp::Lambda(lambda) => Arc::into_inner(lambda)
        .map(|Lambda { body, env, .. }| Cursor::Closure(body.into_iter(), Some(env))),
    // un ambiente raggiunto da una chiusura o da un figlio
    Owned::Scope(env) => Arc::into_inner(env).map(|mut env| scope_parts(&mut env)),
    _ => None,
};
```
]

`Arc::into_inner` riesce solo per l'ultimo proprietario: un figlio che qualcun
altro tiene vivo resta a lui, e il ciclo passa oltre. I genitori non finiti
aspettano su una pila; il primo sta in una variabile, così una catena semplice
o un contenitore piatto non allocano nulla. Una lista di numeri, simboli,
stringhe o coppie di questi, o di liste che ha anche qualcun altro, non passa
nemmeno dalla pila: `release_cells` ne libera le celle una dopo l'altra, e si
ferma alla prima il cui `car` ha altri valori da liberare.

#canvas(height: 2.9cm)[
  #node(1.5cm, 0.6cm, 1.8cm, 0.6cm, [cella 1], fill: warm.lighten(85%))
  #node(4.3cm, 0.6cm, 1.8cm, 0.6cm, [cella 2])
  #node(7.1cm, 0.6cm, 1.8cm, 0.6cm, [cella 3])
  #node(9.9cm, 0.6cm, 1.8cm, 0.6cm, [cella 4])
  #carrow((2.4cm, 0.6cm), (3.4cm, 0.6cm), colour: dim, dash: "dashed")
  #carrow((5.2cm, 0.6cm), (6.2cm, 0.6cm), colour: dim, dash: "dashed")
  #carrow((8.0cm, 0.6cm), (9.0cm, 0.6cm))
  #node(13.6cm, 1.5cm, 2.8cm, 0.6cm, [`b` (un'altra variabile)], fill: paper)
  #carrow((12.2cm, 1.5cm), (10.6cm, 0.9cm))
  #note(0.2cm, 1.5cm)[`drop` della cella 1: stacca la 2 (unico proprietario)\ e la libera, stacca la 3 e la libera; la 4 è tenuta viva\ da `b`: `Arc::into_inner` dà `None` e il ciclo si ferma]
]

Il ciclo scende nei `car` come nei `cdr`, e dentro vettori e mappe: una
lista annidata nei `car` (ogni elemento è la lista successiva) si libera senza
ricorsione. Scende anche negli oggetti runtime: un atomo di cui è l'ultimo
proprietario cede il valore; una chiusura cede il corpo e l'ambiente che ha
catturato; un ambiente cede variabili, funzioni, macro e il padre
(`scope_parts`). Così si liberano senza ricorsione anche un atomo che contiene
un atomo, una catena di ambienti figli e una catena di chiusure, ognuna
catturata nell'ambiente della successiva, come quella che costruisce
`(setq f (let ((g f)) (lambda () g)))` in un ciclo: le prove di
`stack_safety_tests.rs` ne liberano centomila anelli in un thread da 2 MiB.

Restano fuori le fiber, i thread, le funzioni native e le continuazioni, e un
atomo verso cui esiste un riferimento debole: `Arc::get_mut` non lo cede, e il
suo valore si libera con il `drop` ordinario. Le proprietà dei simboli stanno
solo nella radice e non formano catene. Il `Drop` di `Env` ha un costo per
l'API: i campi pubblici di un `Env` non si possono più estrarre per
spostamento (`let Env { variables, .. } = env` non compila); si leggono e si
modificano come prima, attraverso i lock.

== Da dove viene la memoria <allocatore>

Ogni cella è un pezzo di memoria per conto suo, e Risp lo chiede
all'allocatore del programma. Con la feature `mimalloc` è `lib.rs` a dire qual
è, con `#[global_allocator]`: viene da mimalloc allora la memoria di tutto il
programma, non solo quella di Risp. Un programma ha un allocatore solo, e con
quello di un host che dichiara il suo il compilatore si ferma: a scegliere è
l'host, e per questo la feature è spenta per default. Così, inoltre, Risp resta
senza dipendenze e si compila senza un compilatore C, che mimalloc vuole.

#ref-table(
  columns: (1fr, auto, auto),
  header: ([300.000 liste di due numeri, su Linux], [allocatore del sistema], [mimalloc]),
  [glibc, un thread solo], [90 ms], [93 ms],
  [glibc, e un secondo thread che dorme], [114 ms], [94 ms],
  [musl, un thread solo], [120 ms], [94 ms],
  [musl, e un secondo thread che dorme], [137 ms], [94 ms],
)

glibc ha una strada più breve per il programma con un thread solo, e un host che
ne ha altri, come un editor, la perde. A programma fermo mimalloc prende mezzo
MB in più. La memoria liberata musl la rende subito al sistema, e glibc la
tiene; mimalloc la rende appena il programma torna a chiederne, e delle 300.000
liste, 59 MB, ne restano 4. `no_thp`, in `Cargo.toml`, toglie le pagine da 2 MB,
che mimalloc chiede subito a Linux e che raddoppiano la memoria di un programma
che non fa niente. I test che contano le allocazioni
(`tests/perf/allocations.rs`) hanno un allocatore loro, anche con la feature
accesa.

== Sintassi e dati: `Form` contro `Cons` <sintassi-dati>

La distinzione più importante del modello è tra le liste che sono #emph[codice]
e quelle che sono #emph[dati].

#canvas(height: 4.4cm)[
  #node(2.6cm, 0.6cm, 4.2cm, 0.8cm, [`(+ 1 (* 2 3))` nel sorgente], fill: paper)
  #arrow((2.6cm, 1.0cm), (2.6cm, 1.75cm), label: [lettore], label-dx: 5pt, label-dy: -5pt)
  #node(2.6cm, 2.25cm, 4.2cm, 0.9cm, [`Form[+, 1, Form[*, 2, 3]]`\ vettori: accesso per indice])
  #note(0.4cm, 3.1cm)[ciò che `eval` smista: la testa\ è `list[0]`, gli argomenti `list[1..]`]

  #node(12.2cm, 0.6cm, 4.4cm, 0.8cm, [`'(1 2 3)` oppure `(list 1 2 3)`], fill: paper)
  #arrow((12.2cm, 1.0cm), (12.2cm, 1.75cm), label: [`quote` / primitive], label-dx: 5pt, label-dy: -5pt)
  #node(10.6cm, 2.25cm, 1.1cm, 0.7cm, [1 | •])
  #node(12.2cm, 2.25cm, 1.1cm, 0.7cm, [2 | •])
  #node(13.8cm, 2.25cm, 1.1cm, 0.7cm, [3 | `nil`])
  #carrow((11.0cm, 2.25cm), (11.6cm, 2.25cm))
  #carrow((12.6cm, 2.25cm), (13.2cm, 2.25cm))
  #note(10.0cm, 3.1cm)[ciò che vedono `car`, `cdr`, `mapcar`:\ una catena di `ConsCell`]

  #carrow((4.8cm, 2.0cm), (9.9cm, 2.0cm), label: [lettore in modo `Data` (sotto `quote`) o `form_to_data`], dy: -8pt)
  #carrow((9.9cm, 2.55cm), (4.8cm, 2.55cm), label: [`data_to_form` (quando un dato viene valutato)], dy: 8pt, colour: accent)
]

Il lettore produce `Form` perché il valutatore accede alle liste di codice per
posizione: un vettore rende immediati `list[0]` e `list[1..]`. Le liste
#emph[valori] sono catene di `Cons`, come in ogni Lisp: `car` e `cdr` costano
O(1) e le code si possono condividere. Due funzioni convertono da una
rappresentazione all'altra.

=== `form_to_data`

Il comportamento, scritto in forma ricorsiva; `parser.rs` fa la stessa visita
con una pila esplicita di `Task`, così una forma profonda non consuma lo
stack:

```rust
pub fn form_to_data<T: LispContext>(exp: &LispExp<T>) -> LispExp<T> {
    match exp {
        LispExp::Form(items) =>
            LispExp::proper_list(items.iter().map(form_to_data).collect()),
        LispExp::Vector(items) =>
            LispExp::vec(items.iter().map(form_to_data).collect()),
        LispExp::Map(m) =>
            LispExp::map(m.iter().map(|(k, v)| (k.clone(), form_to_data(v))).collect()),
        other => other.clone(),
    }
}
```

Il lettore non ne ha bisogno: sotto un `'` legge già in modo `Data`
(@lettore), quindi `'(1 (2 3))` è una catena di cons quando `quote` la
restituisce, e la conversione non si ripete a ogni valutazione. La usa la
chiamata di una macro, che riceve i suoi argomenti come dati, ed è esportata
per l'host. Una lista puntata è già una `Cons` e passa invariata.

=== `data_to_form`

Anche qui il comportamento in forma ricorsiva; `utils.rs` visita liste e
vettori con una pila esplicita:

```rust
pub(super) fn data_to_form<T>(exp: &LispExp<T>) -> Result<LispExp<T>, EvalError<T>> {
    match exp {
        LispExp::Cons(_) => {
            let (items, tail) = exp.split_list();
            if !tail.is_nil() { return Err(EvalError::UnvalidFunctionCall); }
            // (quote X) costruita a mano: X deve restare un dato
            if items.len() == 2
                && matches!(&items[0], LispExp::Symbol(s) if s.as_str() == "quote")
            {
                return Ok(LispExp::form(vec![items[0].clone(), items[1].clone()]));
            }
            let mut form = Vec::with_capacity(items.len());
            for item in &items { form.push(data_to_form(item)?); }
            Ok(LispExp::form(form))
        }
        LispExp::Vector(items) => /* stessa cosa, elemento per elemento */,
        other => Ok(other.clone()),
    }
}
```

Fa il percorso inverso quando un #emph[dato] viene valutato: `(eval (list '+ 1 2))`
e ogni espansione di macro, che produce dati, passano da qui. Tre dettagli:

- una lista puntata non può diventare codice e dà `UnvalidFunctionCall`;
- `(quote X)` costruita a mano viene ricostruita senza convertire `X`, perché
  `quote` deve restituire `X` come dato; convertirlo lo trasformerebbe in
  sintassi, e `quote` restituirebbe un nodo `Form` come valore;
- le mappe non vengono convertite: i loro valori restano dati.

#caution[
  Una primitiva che restituisce una lista a Lisp deve usare
  `LispExp::proper_list` (dati), mai `LispExp::form` (sintassi). `LispExp::form`
  è riservato al lettore, alle espansioni di macro e a `data_to_form`. Vale
  anche al contrario: `(funcall '(lambda (x) x) 3)` non funziona, perché una
  lista citata è un dato e non una chiusura; una chiusura nasce solo valutando
  la forma `lambda`.
]

== Le strutture di `types.rs` <tipi>

#ref-table(
  columns: (auto, 1fr),
  header: ([Tipo], [Ruolo]),
  [`ConsCell { car, cdr }`], [Una cella di lista; `Drop` iterativo lungo i `cdr`.],
  [`ConsIter`], [L'iteratore restituito da `iter()`: tiene un cursore (`LispExp`) e produce i `car` finché il cursore è una `Cons`.],
  [`Lambda`], [`params` (obbligatori), `optionals` (`&optional`), `rest` (`&rest`), `body: Vec<LispExp>`, `env: Arc<Env>` catturato, `doc: Option<Arc<String>>`. È la funzione di `defun`, la chiusura di `lambda` e la macro di `defmacro`: cambiano solo lo spazio dei nomi in cui viene legata e il modo in cui è chiamata.],
  [`SharedAtom`], [`Arc<RwLock<LispExp>>`. Si confronta per identità.],
  [`Frame`], [Un blocco sospeso di una fiber: `Body { forms, from, env }` (il resto di un corpo) o `While { condition, forms, from, env }` (il resto di un'iterazione, poi il ciclo).],
  [`FiberState`], [`pending: Vec<Frame>` (il più interno per primo) e `is_done`.],
  [`SharedFiber`], [`Arc<RwLock<FiberState>>`: più thread possono avere la stessa fiber, uno solo la esegue.],
  [`LispPrimitive<T>`], [`fn(&[LispExp<T>], Arc<Env<T>>, &T) -> Result<LispExp<T>, EvalError<T>>`. Riceve gli argomenti già valutati, l'ambiente del #emph[chiamante] e il contesto.],
)

#canvas(height: 3.3cm)[
  #node(4.0cm, 1.55cm, 7.6cm, 2.7cm, [], fill: white)
  #note(0.4cm, 0.35cm)[*`Lambda`*, costruita da]
  #note(0.4cm, 0.72cm)[`(defun f (a &optional b &rest c) "doc" ...)`]
  #note(0.6cm, 1.17cm)[`params`: `["a"]` · `optionals`: `["b"]` · `rest`: `Some("c")`]
  #note(0.6cm, 1.57cm)[`body`: le forme dopo la docstring]
  #note(0.6cm, 1.97cm)[`doc`: `Some("doc")`]
  #note(0.6cm, 2.37cm)[`env`: l'ambiente in cui `defun` è stata valutata]
  #node(12.9cm, 2.45cm, 4.6cm, 0.8cm, [`Env` di definizione\ (di solito la radice)], fill: paper)
  #carrow((7.8cm, 2.45cm), (10.6cm, 2.45cm), label: [cattura], dy: -7pt)
  #note(8.3cm, 0.4cm)[ogni chiamata crea `Env::new_child(&lambda.env)`:\ lo scope è quello della definizione, non del chiamante]
]

// ===========================================================================
= Il lettore <lettore>
// ===========================================================================

Il lettore trasforma il testo in un albero di `LispExp`. È fatto di due parti
che collaborano: un #emph[lexer] a stati, che legge un carattere alla volta e
produce #emph[token], e un #emph[parser] che legge i token e costruisce le
espressioni con una pila esplicita di frame, senza ricorsione in Rust: un testo
molto annidato non consuma lo stack, e oltre `MAX_READ_DEPTH` = 256 frame
aperti la lettura si ferma con `TooDeep`. Il limite si cambia con
`Parser::with_max_depth`; l'host lo sceglie per le primitive che leggono con
`LispContext::read_depth_limit` (@contratto). Entrambe stanno in `parser.rs`, nella struttura
`Parser`.

== L'interfaccia

```rust
let mut parser = Parser::new(testo);     // non legge ancora nulla
let prima = parser.next()?;              // la prima espressione completa
let seconda = parser.next()?;            // la successiva, e così via
// alla fine del testo: Err(ParserError::VoidExp)
```

`next()` restituisce #emph[una] espressione completa per chiamata. Chi deve
leggere un file intero può chiamarla in un ciclo finché riceve `VoidExp`,
oppure avvolgere il testo in `(progn …)` e leggere una sola espressione, che è
ciò che fa `eval_file` nell'editor. `eval-string` legge e valuta soltanto la
prima espressione della stringa.

== Lo stato del `Parser`

#estratto("parser.rs")[
```rust
pub struct Parser<'source> {
    source: Peekable<Chars<'source>>, // i caratteri, uno di anticipo
    token: String,                    // il token in costruzione
    current_token: Token,             // il token di anticipo del parser
    parens_stack: Vec<Token>,         // le aperture non ancora chiuse
    lexer_state: ParserLexerState,    // dove si trova il lexer in un token
    located: Option<Located>,         // la SourceMap da riempire, se c'è
    current_end: (u32, u32),          // dove finisce il token di anticipo
    root_mode: Mode,                  // Code, o Data per Parser::for_data
}
```
]

#ref-table(
  columns: (3.2cm, 1fr),
  header: ([Token], [Testo che lo produce]),
  [`LParen`, `RParen`], [`(` e `)`],
  [`LSquared`, `RSquared`], [`[` e `]`],
  [`LBracket`, `RBracket`], [`{` e `}`],
  [`Quote`, `BackQuote`], [`'` e #raw("`")],
  [`SharpQuote`], [`#'`, cioè un `#` isolato seguito dall'apice],
  [`Comma`, `CommaAt`], [`,` e `,@`],
  [`Dot`], [un `.` isolato],
  [`Number(f64)`, `String`, `Symbol`], [gli atomi],
  [`Void`], [la fine dei token (prodotto da `advance_token`, non dal lexer)],
  [`Uninitialized`], [lo stato iniziale di `current_token`, prima della prima lettura],
)

== Il lexer

`next_token` guarda il carattere successivo con `peek()`, decide che cosa fare
in base allo stato corrente e, nella maggior parte dei casi, lo consuma con
`next()` in fondo al ciclo. Quando un carattere chiude il token in corso senza
farne parte --- una parentesi dopo un simbolo, per esempio --- lo stato torna a
`Default` #emph[senza] consumarlo: la chiamata successiva lo troverà di nuovo e
lo tratterà come il primo carattere di un nuovo token.

#canvas(height: 7.6cm)[
  #node(8.1cm, 0.5cm, 2.6cm, 0.8cm, [`Default`], fill: paper)

  #node(1.2cm, 2.6cm, 2.2cm, 0.8cm, [`InComment`])
  #node(3.7cm, 2.6cm, 2.2cm, 0.8cm, [`InSymbol`])
  #node(6.2cm, 2.6cm, 2.2cm, 0.8cm, [`InString`])
  #node(8.8cm, 2.6cm, 2.2cm, 0.8cm, [`InNumber`])
  #node(12.0cm, 2.6cm, 3.4cm, 0.8cm, [`InNumberSignStart`])
  #node(15.3cm, 2.6cm, 2.4cm, 0.8cm, [`InDotStart`])

  #carrow((7.0cm, 0.8cm), (1.6cm, 2.2cm), label: [`;`], dx: -10pt)
  #carrow((7.3cm, 0.9cm), (3.9cm, 2.2cm), label: [altro], dx: -12pt)
  #carrow((7.8cm, 0.9cm), (6.4cm, 2.2cm), label: [`"`], dx: -6pt)
  #carrow((8.3cm, 0.9cm), (8.7cm, 2.2cm), label: [cifra], dx: 12pt)
  #carrow((9.0cm, 0.8cm), (11.6cm, 2.2cm), label: [`+` `-`], dx: 10pt)
  #carrow((9.4cm, 0.6cm), (15.0cm, 2.2cm), label: [`.`], dx: 10pt)

  #node(6.2cm, 4.5cm, 2.6cm, 0.8cm, [`InStringSlash`])
  #carrow((5.8cm, 3.0cm), (5.8cm, 4.1cm), label: [`\`], dx: -8pt)
  #carrow((6.6cm, 4.1cm), (6.6cm, 3.0cm), label: [escape], dx: 16pt)

  #node(11.6cm, 4.5cm, 3.2cm, 0.8cm, [`InNumberAfterDot`])
  #carrow((9.0cm, 3.0cm), (10.8cm, 4.1cm), label: [`.`], dx: -8pt)
  #carrow((11.8cm, 3.0cm), (11.7cm, 4.1cm), label: [`.`], dx: 7pt)
  #carrow((15.2cm, 3.0cm), (12.6cm, 4.1cm), label: [cifra], dx: 14pt)

  #node(9.2cm, 5.9cm, 3.2cm, 0.8cm, [`InNumberExponent`])
  #carrow((8.6cm, 3.0cm), (8.6cm, 5.5cm), label: [`e`], dx: -8pt)
  #carrow((11.0cm, 4.9cm), (10.2cm, 5.5cm), label: [`e`], dx: 8pt)

  #note(0.2cm, 6.8cm)[Ogni stato torna a `Default` quando emette il suo token. Da `InNumberSignStart` una cifra porta a `InNumber`; dagli stati dei numeri\ una lettera porta a `InSymbol` (`1+`, `->`, `1.5a`, `1e3x`). La tabella sotto è il riferimento completo.]
]

#ref-table(
  columns: (3.7cm, 1fr),
  header: ([Stato], [Carattere letto → azione]),
  [`Default`], [spazio, tab, `\n`, `\r` → si salta · `;` → `InComment` · `'` → `Quote` · #raw("`") → `BackQuote` · `,` → `Comma`, oppure `CommaAt` se seguita da `@` · `(` `[` `{` → empila l'apertura su `parens_stack` e la emette · `)` `]` `}` → disimpila: se l'apertura corrisponde emette la chiusura, altrimenti `UnbalancedRParen` (o `…RSquared`, `…RBracket`) · `"` → `InString` · `+` `-` → `InNumberSignStart` · cifra → `InNumber` · `.` → `InDotStart` · altro → `InSymbol`],
  [`InComment`], [`\n` → `Default` · ogni altro carattere si salta],
  [`InSymbol`], [spazio, tab, `\n`, `\r` → emette `Symbol` e consuma il separatore · parentesi di ogni tipo, `"`, `'`, #raw("`"), `,` → emette `Symbol` senza consumare, e il carattere comincia il token seguente; se il simbolo accumulato è solo `#` e il carattere è `'`, li consuma ed emette `SharpQuote` · `;` → emette `Symbol`, poi `InComment` · altro → si accumula],
  [`InString`], [`"` → emette `String` · `\` → `InStringSlash` · altro → si accumula, a capo compreso],
  [`InStringSlash`], [`\"` e `\\` → il carattere · `\n`, `\t`, `\r` → a capo, tab, ritorno · `\e` → ESC · `\0` → NUL · ogni altro `\x` → si accumulano #emph[entrambi] i caratteri; poi `InString`],
  [`InNumber`], [cifra → si accumula · `.` → `InNumberAfterDot` · `e` `E` → `InNumberExponent` · separatore, parentesi o `;` → converte con `str::parse::<f64>` ed emette `Number`, o `NumberParseError` se il valore non è finito · altro → `InSymbol`],
  [`InNumberSignStart`], [cifra → `InNumber` · `.` → `InNumberAfterDot` · separatore, parentesi o `;` → emette `Symbol("+")` o `Symbol("-")` · altro → `InSymbol`],
  [`InNumberAfterDot`], [cifra → si accumula · `e` `E`, se c'è già una cifra → `InNumberExponent` · separatore, parentesi o `;` → converte ed emette `Number`, o `NumberParseError` se il valore non è finito · lettera dopo una cifra → `InSymbol` · altro → `NumberParseError`],
  [`InNumberExponent`], [cifra → si accumula · `+` `-` subito dopo la `e` → si accumula · separatore, parentesi o `;` → converte: un valore finito emette `Number`, uno fuori scala `NumberParseError`, un esponente incompleto (`1e`, `1e+`) `Symbol` · `.` → `NumberParseError` · altro → `InSymbol`],
  [`InDotStart`], [cifra → `InNumberAfterDot` · separatore, parentesi o `;` → emette `Dot` · altro → `InSymbol`],
  [fine dell'input], [`Default`, `InComment` → nessun token · `InSymbol`, `InNumberSignStart` → emette `Symbol` e torna in `Default`, così la fine non produce altri token · `InNumber`, `InNumberAfterDot`, `InNumberExponent` → converte come davanti a un separatore · `InDotStart` → emette `Dot` · `InString`, `InStringSlash` → `UnclosedString`],
)

Da queste regole discendono le convenzioni che contano quando si scrive Lisp
per rsedit:

#ref-table(
  columns: (auto, 1fr),
  header: ([Elemento], [Regola]),
  [Delimitatori], [Spazio, tabulazione, `\n`, `\r`, parentesi di ogni tipo; `;` apre un commento fino a fine riga anche attaccato a un simbolo (`foo;commento`). Anche `"`, `'`, #raw("`") e `,` chiudono un simbolo e cominciano il token seguente: `a'b` è il simbolo `a` seguito da `'b`.],
  [Numeri], [Cifre con un punto facoltativo, eventualmente precedute da `+` o `-`, e un esponente facoltativo, `e` o `E` con un segno facoltativo e delle cifre: `42`, `-3`, `+5`, `1.5`, `.5`, `5.`, `1e3`, `2.5E-3`. Un numero seguito da lettere diventa un simbolo (`1+`, `1.5a`, `1e3x`), come un esponente senza cifre (`1e`, `1e+`). Un valore troppo grande per un `f64` (`1e309`) è un `NumberParseError`; uno troppo piccolo vale `0`. Un secondo punto è un errore: `1.2.3`, `1e2.3`. Solo un punto in testa comincia un numero: `..5` è un simbolo, come in Emacs.],
  [`+`, `-`], [Da soli, o seguiti da lettere, sono simboli (`+`, `-`, `->`, `-foo`); seguiti da cifre, o da un punto e cifre, sono numeri.],
  [Stringhe], [Escape riconosciuti: `\"`, `\\`, `\n`, `\t`, `\r`, `\e` (ESC), `\0`. Ogni altro `\x` resta com'è, backslash compreso: così le espressioni regolari possono usare `\b`, `\s`, `\.` con un solo backslash.],
  [Simboli], [Qualunque sequenza di caratteri che non siano delimitatori: `*scratch*`, `C-x`, `string=`, `&rest`, `:keyword`.],
)

== Il parser

Il parser tiene un solo token di anticipo, `current_token`, e lo sostituisce con
il successivo chiamando `advance_token`, che trasforma la fine dei token in
`Token::Void`. La grammatica, in forma compatta:

```text
espr    ::= atomo | lista | vettore | mappa
          | "'" espr | "`" espr | "," espr | ",@" espr
lista   ::= "(" espr* ")"  |  "(" espr+ "." espr ")"
vettore ::= "[" espr* "]"
mappa   ::= "{" (chiave espr)* "}"         chiave ::= simbolo | stringa
atomo   ::= numero | stringa | simbolo
```

Le regole non sono funzioni che si chiamano a vicenda. `next` chiama
`read_next`, che tiene una pila di `ReadFrame`, uno per ogni contenitore o
prefisso aperto, e un valore pronto, `ready`, da consegnare al frame in cima:

#estratto("parser.rs")[
```rust
enum Kind<T> {
    List { items: Vec<LispExp<T>>, tail: Tail<T>, opened: Option<(u32, u32)> },
    Vector(Vec<LispExp<T>>),
    Map { items: HashMap<String, LispExp<T>>, key: Option<String> },
    Prefix(&'static str),     // quote, function, backquote, unquote(-splicing)
}
struct ReadFrame<T> { mode: Mode, kind: Kind<T> }   // Mode: Code, Data, Template
```
]

Il ciclo di `read_next` fa una cosa per giro:

- se c'è un valore pronto e la pila è vuota, è l'espressione letta e
  `read_next` la restituisce; se la pila non è vuota, il valore va al frame in
  cima: un elemento in più di una lista o di un vettore, il valore della
  chiave in attesa di una mappa, la coda dopo il punto di una lista puntata.
  Un prefisso si chiude subito: diventa `(quote valore)` e cede il posto;
- un atomo (simbolo, stringa, numero) diventa il valore pronto;
- un'apertura o un prefisso spinge un frame nuovo, se la pila non ha già 256
  frame (`TooDeep` altrimenti);
- una chiusura toglie il frame in cima e lo trasforma nel suo valore. Le
  chiusure sbilanciate le ferma prima il lexer, che tiene le aperture in
  `parens_stack` (`UnbalancedRParen` e simili); una chiusura che trova in cima
  un prefisso, come in `'(a ')`, è `UnexpectedToken`.

Il modo del frame decide che cosa diventa una lista. In modo `Code` è una
`Form`; in modo `Data` una catena di `Cons`. Un frame figlio eredita il modo
dal padre, tranne in tre casi: sotto `quote` in codice si passa a `Data`, sotto
`backquote` a `Template`, sotto `unquote` e `unquote-splicing` si torna a
`Code`. Sotto `function`, il prefisso di `#'`, il modo resta quello del
padre: `#'(lambda (x) x)` in codice resta una `Form`, che `function` valuta.
Dentro `Data` non si esce più. Il lettore produce quindi direttamente i
dati citati, senza una conversione successiva.

Un token che non può cominciare un'espressione dà `UnexpectedToken`: un `.`
fuori dalla coda di una lista, o una chiusura subito dopo un prefisso come in
`'(a ')`.

=== Liste, vettori e mappe

Un frame di lista tiene in `tail` lo stato della coda: `Proper` finché non
arriva un punto, `Missing` subito dopo il punto, `Value` quando la coda è
stata letta. Un punto è ammesso solo in una lista con almeno un elemento e
senza un altro punto; dopo la coda deve venire la `)`, altrimenti la lista è
`MalformedDottedList`. Alla chiusura una lista normale diventa una `Form` (o
una catena di `Cons` in modo `Data`); una lista puntata `(a b . c)` diventa
sempre una catena di `Cons` che termina in `c`, perché non è codice
valutabile. Se il lettore registra le posizioni, alla chiusura di una `Form`
annota nella `SourceMap` dove si apre e dove si chiude.

Un frame di vettore raccoglie gli elementi e basta. Un frame di mappa alterna
due fasi: quando non ha una chiave in attesa accetta solo un simbolo o una
stringa (`InvalidMapKey` altrimenti) e ne conserva il #emph[testo]; poi legge
un'espressione qualsiasi come valore, e una `}` al posto del valore è
`MapKeyMissingValue`. Due chiavi uguali tengono l'ultimo valore.

=== Un esempio completo

La tabella segue la lettura di `'(a [1 2] "s")`: per ogni token, che cosa
succede e la pila dei frame dopo il passo, dal fondo alla cima.

#ref-table(
  columns: (2.2cm, 1fr, 4.6cm),
  header: ([Token], [Che cosa succede], [Pila dopo il passo]),
  [`Quote`], [Spinge un prefisso; la radice è in modo `Code`.], [`Prefix(quote)` Code],
  [`LParen`], [Sotto `quote` il modo passa a `Data`: spinge una lista.], [… · `List` Data],
  [`Symbol a`], [Valore pronto, consegnato alla lista.], [… · `List[a]`],
  [`LSquared`], [Spinge un vettore, in modo `Data` come il padre.], [… · `List[a]` · `Vector`],
  [`Num 1`, `Num 2`], [Due valori, consegnati al vettore.], [… · `Vector[1, 2]`],
  [`RSquared`], [Toglie il vettore; `[1 2]` va alla lista.], [… · `List[a, [1 2]]`],
  [`String`], [`"s"` va alla lista.], [… · `List[a, [1 2], "s"]`],
  [`RParen`], [Toglie la lista: in modo `Data` diventa la catena di `Cons` `(a [1 2] "s")`. Il prefisso la riceve e si chiude in `Form[quote, ●]`, perché il prefisso è in modo `Code`.], [vuota: `read_next` restituisce la forma],
)

Il token `Void` della fine non viene letto: dopo la `RParen` la pila è vuota e
il valore pronto è il risultato. Resta in `current_token` per la chiamata
successiva, che restituirà `VoidExp`.

=== Gli errori del lettore

#ref-table(
  columns: (4.8cm, 1fr),
  header: ([`ParserError`], [Quando]),
  [`UnbalancedRParen`, `…RSquared`, `…RBracket`], [Una chiusura che non corrisponde all'ultima apertura sulla `parens_stack`, o una chiusura senza aperture: `)`, `(]`, `[}`.],
  [`UnclosedList`, `UnclosedVector`, `UnclosedMap`], [Il testo finisce prima della chiusura, anche subito dopo un simbolo o dentro un commento: `(a`, `(a ;c`.],
  [`UnclosedString`], [Il testo finisce dentro una stringa.],
  [`NumberParseError(testo)`], [Il testo di un numero ha un valore fuori scala per un `f64` (`1e309`), o un punto di troppo (`1.2.3`, `1e2.3`). Il lettore salta il resto del numero fino al delimitatore successivo, e la lettura riprende da lì.],
  [`UnexpectedToken(testo)`], [Un token fuori posto: un punto all'inizio di una lista `( . a)` o subito prima della chiusura `(a . )` dà `UnexpectedToken(".")`; una chiusura subito dopo un prefisso, `'(a ')`, dà `UnexpectedToken(")")`.],
  [`MalformedDottedList`], [Più di un elemento dopo il punto: `(a . b c)`, `(a . b . c)`.],
  [`TooDeep`], [Più contenitori o prefissi aperti insieme del limite: 256 (`MAX_READ_DEPTH`), o quello dato a `Parser::with_max_depth`.],
  [`InvalidMapKey`, `MapKeyMissingValue`], [Una chiave che non è un simbolo o una stringa; una chiave senza valore.],
  [`DanglingPrefix`], [Il testo finisce dopo un prefisso senza espressione: `'`, `#'`, #raw("`"), `,`, `,@`, anche dentro una lista (`(a '`).],
  [`VoidExp`], [Il testo è finito, al più dopo spazi e commenti, prima che cominci un'altra espressione: non è un errore vero, è il modo in cui chi legge in un ciclo capisce di aver letto tutto.],
)

`ParserError::is_incomplete()` è vera per le quattro `Unclosed…` e per
`DanglingPrefix`: il testo si è fermato #emph[dentro] un'espressione, e altro
testo potrebbe completarla. Una REPL la usa per chiedere un'altra riga invece
di segnalare un errore; `read` la traduce in `end-of-file`. L'enum è
`#[non_exhaustive]`: chi lo esamina con `match` deve avere un ramo di riserva,
così le varianti nuove non rompono l'host.

#caution[
  I prefissi `'` e #raw("`") sono trasformati dal lettore. Una virgola dentro
  una forma #emph[citata] (`',x`) è già un dato quando l'espansore del
  backquote la vede, e non viene espansa. Nel repository di rsedit, il
  commento in `defcommand` (`core/lisp/commands.lisp`) mostra come aggirare
  il problema.
]

=== Leggere dati e riscriverli

`Parser::for_data` crea un lettore che parte in modo `Data`, come se tutto il
testo fosse citato: ogni lista diventa una catena di `Cons` e non nasce nessuna
`Form`, nemmeno dentro vettori, mappe e liste puntate. È ciò che usa `read`.

`write_readable` (in `printer.rs`) fa il giro inverso: produce un testo che
`Parser::for_data` rilegge in un valore uguale per `equal`, oppure dice perché
non può (`Unreadable`). Lavora con una pila esplicita, come la stampa di
`Debug`, quindi una lista lunga non consuma stack. Le scelte:

- un numero si scrive con `Display` di `f64`, che non usa l'esponente e dà le
  cifre più brevi che si rileggono uguali; infiniti e NaN non hanno sintassi e
  sono rifiutati;
- una stringa usa solo gli escape che il lexer decodifica: `\"`, `\\`, `\n`,
  `\t`, `\r`, `\e`, `\0`; gli altri caratteri restano come sono;
- un simbolo si scrive com'è se il lexer, da solo, lo rilegge come lo stesso
  simbolo (`reads_as_symbol`, che non lo interna); altrimenti è rifiutato,
  perché il lettore non ha escape per i simboli: `a b`, `12`, `.`, il nome
  vuoto, un nome che contiene `;`, `"`, `'`, #raw("`") o `,`;
- una chiave di mappa segue la stessa prova, ma se fallisce si scrive come
  stringa, che il lettore accetta come chiave: le mappe sono sempre scrivibili;
- una `Form` si scrive come la lista che rappresenta e si rilegge come dati;
- contenitori annidati oltre i 256 livelli del lettore danno `TooDeep`;
  `prin1-to-string` e `readablep` usano invece il limite dell'host,
  `read_depth_limit`, lo stesso con cui legge `read`;
- lambda, primitive, funzioni native, atomi, fiber e thread non hanno
  sintassi: `Unreadable::Value` li restituisce come parte colpevole.

=== JSON

`json.rs` legge e scrive JSON senza dipendenze, con lo stesso schema a pila
esplicita: un array annidato centomila volte non consuma stack. La
corrispondenza è fissa:

#ref-table(
  columns: (3.4cm, 1fr),
  header: ([JSON], [Valore Lisp]),
  [oggetto], [mappa; una chiave ripetuta tiene l'ultimo valore],
  [array], [vettore],
  [stringa], [stringa; `\u` con le coppie surrogate, una surrogata sola è un errore],
  [numero], [`f64`; un numero fuori scala (`1e400`) è un errore],
  [`true`], [`t`],
  [`false`, `null`], [i simboli `false` e `null`, mai `nil`],
)

`parse_json` restituisce `JsonError` con il messaggio, la riga e la colonna
(da 1, in caratteri) e la posizione (da 0, in caratteri), calcolate solo
quando c'è un errore. `write_json` scrive JSON compatto con le chiavi ordinate:
gli interi fino a $2^53$ senza parte decimale, gli altri numeri con le cifre
più brevi che si rileggono uguali; nelle stringhe sfuggono solo `"`, `\` e i
caratteri di controllo. Restituisce la prima parte che non ha significato
JSON: `nil`, un altro simbolo, una lista, un numero non finito, una funzione.

// ===========================================================================
= Gli ambienti <ambienti>
// ===========================================================================

Un ambiente associa nomi a valori. È l'unico posto in cui un simbolo acquista un
significato: valutare `x` vuol dire cercare `x` in un ambiente, chiamare `(f 1)`
vuol dire cercare `f` in un ambiente.

== La struttura di `Env`

#estratto("environment.rs")[
```rust
pub struct Env<T: LispContext> {
    variables:  Table<T>,
    functions:  Table<T>,
    macros:     Table<T>,
    properties: Option<Box<PropertyTable<T>>>,  // solo nella radice
    parent:     Option<Arc<Env<T>>>,
}

struct Table<T: LispContext> {
    filter:  AtomicU64,                // un bit per ogni nome legato qui
    entries: RwLock<Entries<T>>,       // lista fino a 8 legami, poi tabella hash
}
```
]

Un ambiente ha #emph[tre spazi dei nomi] separati, come Emacs Lisp: un simbolo
può essere insieme una variabile, una funzione e una macro senza che i tre
legami interferiscano. `(setq sq 5)` e `(defun sq () 6)` convivono: `sq` vale
5 e `(sq)` vale 6. Una macro non è una funzione: `funcall` e `functionp` non la
vedono. Ogni tabella ha il proprio `RwLock`, così due thread possono leggere lo
stesso ambiente insieme e una scrittura blocca una sola tabella.

I campi sono privati: un ospite usa i metodi, e `parent()` per risalire la
catena. Le chiavi sono i nomi #emph[internati] dei simboli (@obarray),
confrontati per allocazione e non per testo: nessun hash di stringa, nessuna
copia del nome. Un anello con pochi legami, come quasi ogni chiamata e ogni
`let`, li tiene in una lista; oltre otto, e sempre nella radice, la lista
diventa una tabella hash indicizzata dall'indirizzo del nome.

Gli ambienti formano una catena verso la radice. Ci sono due costruttori:

- `Env::new_root()` crea la radice, l'unico ambiente con la tabella delle
  proprietà; la crea `bootstrap_vm`, una volta per interprete;
- `Env::new_child(&genitore)` crea un anello vuoto, senza tabella delle
  proprietà. Viene chiamato a ogni `let*`, in ogni `dolist` e `dotimes`, nel
  gestore di `condition-case`, in una fiber e in uno `spawn`. Una chiamata di
  funzione e un `let` costruiscono invece l'anello già pieno, con la lista dei
  legami e il filtro calcolati prima, senza prendere alcun lock.

#canvas(height: 5.6cm)[
  #node(3.0cm, 0.6cm, 5.6cm, 1.15cm, [*radice* (`bootstrap_vm`)\ primitive, `defun` e `defvar` globali,\ tabella delle proprietà], fill: paper)
  #node(3.0cm, 2.6cm, 5.6cm, 0.9cm, [chiamata a `f`: `new_child(&f.env)`\ parametri di `f`])
  #node(3.0cm, 4.4cm, 5.6cm, 0.9cm, [`(let ((x 1)) ...)` dentro `f`\ `x`])
  #arrow((3.0cm, 2.15cm), (3.0cm, 1.2cm), label: [`parent`], label-dx: 5pt, label-dy: -5pt)
  #arrow((3.0cm, 3.95cm), (3.0cm, 3.05cm), label: [`parent`], label-dx: 5pt, label-dy: -5pt)

  #node(11.8cm, 1.3cm, 6.6cm, 1.5cm, [*ricerca* (`get_variable`, `get_function`, `get_macro`):\ dal più interno verso la radice; il lock di ogni\ anello è rilasciato prima di passare al genitore], fill: accent.lighten(90%))
  #node(11.8cm, 3.7cm, 6.6cm, 1.5cm, [*scrittura*: `set_variable` lega #emph[qui];\ `update_variable` aggiorna il legame più vicino;\ `set_root_variable` lega nella radice], fill: accent.lighten(90%))
  #carrow((8.5cm, 4.3cm), (5.9cm, 4.4cm), colour: accent)
  #carrow((8.5cm, 1.3cm), (5.9cm, 1.0cm), colour: accent)
]

== La ricerca

Le tre ricerche sono la stessa funzione, parametrizzata sullo spazio dei nomi:

#estratto("environment.rs")[
```rust
fn find(&self, namespace: Namespace, name: &Name) -> Option<LispExp<T>> {
    let bit = filter_bit(name);
    let mut env = self;
    loop {
        // Un bit spento: il nome non è mai stato legato qui, nessun lock.
        if let Some(found) = env.table(namespace).get(name, bit) {
            return Some(found);                    // il lock è già rilasciato qui
        }
        env = env.parent.as_deref()?;              // radice superata: None
    }
}
```
]

Il filtro è una parola di 64 bit per tabella, letta senza lock: ogni nome
legato accende un bit, scelto dall'indirizzo del nome. Una ricerca che trova
il proprio bit spento passa all'anello successivo con una sola lettura; solo
un bit acceso porta a prendere il lock e a scorrere la lista. I bit si
accendono sotto il lock di scrittura e non si spengono mai, quindi chi vede il
bit acceso vede anche il legame una volta preso il lock di lettura. La radice
ha di solito tutti i bit accesi, e la sua tabella hash risponde con un accesso.

Il ciclo è iterativo e prende #emph[un lock alla volta]: il lock di lettura di
un anello viene rilasciato, alla fine dell'istruzione, prima che si passi al
genitore. Tenere un lock su tutta la catena insieme imporrebbe un ordine di
acquisizione che il resto dell'editor non rispetta, e un thread che scrive in un
anello esterno potrebbe bloccarsi contro uno che legge da un anello interno.
Il valore trovato è clonato, cioè restituito come un nuovo `Arc` sullo stesso
dato: chi lo riceve non tiene nulla dell'ambiente.

Un simbolo costruito da un ospite con `LispExp::Symbol(Arc::new(..))` ha il
testo giusto in un'allocazione che non è quella internata. Le chiavi sono
tutte internate, quindi un legame trovato prova che il nome lo è; solo dopo una
ricerca fallita si controlla il nome, e se non è internato si ripete la ricerca
con quello internato. Il controllo costa un confronto per i nomi che il thread
ha già visto, perché ne tiene 256 in una tabella locale; un legame nuovo
scambia allo stesso modo un nome non internato con quello internato. I metodi
che ricevono il nome come testo, come `get_variable(&str)`, cercano il nome
internato senza aggiungerlo: un nome che nessuno ha internato non è legato.

== La scrittura

Ci sono tre modi di scrivere una variabile, e le forme speciali scelgono quale
usare (@come-lega):

#ref-table(
  columns: (4.6cm, 1fr),
  header: ([Metodo], [Che cosa fa]),
  [`set_variable(n, v)`], [Lega `n` nell'ambiente #emph[su cui è chiamato], anche se un anello esterno ha già un legame con lo stesso nome: il nuovo legame lo nasconde.],
  [`update_variable(n, v)`], [Cerca il legame più vicino e lo sostituisce, restituendo `true`; se nessun anello lo ha, non fa nulla e restituisce `false`. È un ciclo lungo la catena, come la ricerca: prende il lock di scrittura di un anello, sostituisce il valore se c'è il nome, e lo rilascia prima di passare al genitore. Il valore precedente viene liberato dopo aver rilasciato il lock.],
  [`set_root_variable(n, v)`], [Risale fino alla radice e lega lì.],
)

`set_function` e `set_macro` legano sempre nell'anello su cui sono chiamati.

== Come lega ciascuna forma <come-lega>

#ref-table(
  columns: (auto, 1fr),
  header: ([Forma], [Dove scrive]),
  [`setq`], [`update_variable`: aggiorna il legame esistente più vicino. Se non ne trova, crea il legame #emph[nella radice] (`set_root_variable`), come una variabile globale. Restituisce l'ultimo valore assegnato.],
  [`let`], [Valuta tutti i valori nell'ambiente esterno, poi li lega in un figlio nuovo.],
  [`let*`], [Lega uno alla volta nel figlio, così ogni valore vede i precedenti.],
  [`defvar`], [Lega nell'ambiente #emph[corrente] solo se la variabile non è visibile da lì. La docstring, se c'è, va sempre nelle proprietà del simbolo.],
  [`defconst`], [Come `defvar`, ma assegna sempre.],
  [`defun`, `defmacro`], [Legano nell'ambiente corrente, nello spazio delle funzioni o delle macro.],
  [`dolist`, `dotimes`], [Creano un figlio con la variabile del ciclo e la aggiornano a ogni giro.],
  [parametri di una chiamata], [`bind_lambda_args` lega con `set_variable` nell'ambiente nuovo della chiamata.],
  [`add-to-list`, `append-to-list`, `remove-from-list`], [`update_variable`: aggiornano il legame visibile più vicino, nell'anello che lo possiede. La variabile deve già esistere e contenere una lista, altrimenti è un errore.],
)

`setq` e le primitive sulle liste aggiornano quindi il legame dove si trova,
anche se è in un anello esterno, e un `setq` su un nome mai legato crea una
variabile globale. Le altre forme scrivono nell'ambiente #emph[in cui sono
valutate], e ciò che fanno dentro il corpo di una funzione resta locale alla
chiamata: `defun`, `defvar` e `defmacro` eseguiti dentro una funzione
definiscono nomi visibili solo durante quella chiamata.

Per definire funzioni e variabili globali, `defun` e `defvar` vanno quindi
valutati a livello di file, dove l'ambiente corrente è la radice. È così che
funzionano, nel repository di rsedit, i moduli in `core/lisp/`.

== Lo scope è lessicale <scope>

Una `Lambda` ricorda l'ambiente in cui è stata creata, e la sua chiamata crea un
figlio di #emph[quell']ambiente, non di quello del chiamante. Le variabili
globali sono visibili ovunque perché stanno nella radice, in cima a ogni
catena. Il test `test_lexical_vs_dynamic_scoping` fissa la scelta.

```lisp
(setq x 10)
(defun get-x () x)
(let ((x 99)) (get-x))   ; => 10 in rsedit, 99 in Emacs con scope dinamico
```

Il valore `10` si spiega seguendo le catene: il corpo di `get-x` viene valutato
in un figlio dell'ambiente di #emph[definizione], la radice, e da lì la ricerca
di `x` non passa mai dall'anello del `let`.

#canvas(height: 4.2cm)[
  #node(2.6cm, 0.5cm, 4.6cm, 0.75cm, [radice: `k`, `funcall`, ...], fill: paper)
  #node(2.6cm, 1.85cm, 4.6cm, 0.75cm, [`let`: `n = 0 → 1 → 2`])
  #node(2.6cm, 3.3cm, 4.6cm, 0.75cm, [chiamata della chiusura])
  #arrow((2.6cm, 1.47cm), (2.6cm, 0.88cm), label: [`parent`], label-dx: 5pt, label-dy: -5pt)
  #arrow((2.6cm, 2.92cm), (2.6cm, 2.23cm), label: [`parent`], label-dx: 5pt, label-dy: -5pt)
  #node(11.3cm, 1.85cm, 7.4cm, 0.75cm, [`Lambda { env: ●, body: (setq n (+ n 1)) }`])
  #carrow((7.6cm, 1.85cm), (4.9cm, 1.85cm), label: [`env`], dy: -7pt)
  #note(7.6cm, 2.6cm)[`(setq k (let ((n 0)) (lambda () (setq n (+ n 1)))))`\ `(funcall k) (funcall k)` → `2`: la chiusura aggiorna\ la `n` del `let`, che sopravvive finché la chiusura vive]
]

La figura mostra il caso opposto, una chiusura che #emph[vuole] vedere un
ambiente diverso dalla radice. La chiusura tiene in vita l'anello del `let`
attraverso il proprio campo `env`, e ogni chiamata ne crea un figlio:
`(setq n …)` risale la catena con `update_variable` e trova la `n` del `let`.
L'anello vive finché vive la chiusura: è il conteggio dei riferimenti degli
`Arc` a decidere quando liberarlo. Se l'anello contiene a sua volta la chiusura
(per esempio perché la si è assegnata a una variabile dello stesso `let`), i
due si tengono in vita a vicenda #rapporto("INT-6").

== Le proprietà dei simboli <proprieta>

`put` e `get` leggono e scrivono una tabella `simbolo → chiave → valore` che
esiste soltanto nella radice. Da qualunque anello, `property_owner` risale la
catena fino al primo ambiente che ha la tabella:

#estratto("environment.rs")[
```rust
fn property_owner(&self) -> &Env<T> {
    let mut env = self;
    loop {
        if env.properties.is_some() { return env; }
        match env.parent.as_deref() { Some(p) => env = p, None => return env }
    }
}
```
]

Le proprietà sono quindi globali e non hanno scope: una proprietà impostata
dentro un `let` resta dopo. L'editor le usa per i dati che appartengono a un
nome, per esempio la larghezza del tab di un modo, `(put 'rust-mode 'tab-width 4)`.
La docstring di una variabile è la proprietà `variable-documentation`
(la costante `VARIABLE_DOCUMENTATION`), letta da `variable-doc`.

== Letture tipizzate ed elenchi di nomi

Due metodi esistono perché l'host legge spesso impostazioni da Lisp:

- `number_at_least(nome, minimo)` restituisce il numero solo se è finito e
  almeno `minimo`, così una stringa, un negativo o un infinito non arrivano mai
  a `Duration::from_secs_f64`;
- `flag(nome, default)` distingue #emph[non legata] da `nil`: un modulo che non
  si è caricato non deve poter spegnere una funzionalità per omissione.

`variable_names`, `function_names` e `macro_names` raccolgono le chiavi di
ogni anello, dal corrente alla radice, poi le ordinano e tolgono i duplicati:
è ciò che restituiscono `all-variables`, `all-functions` e `all-macros`, e ciò
su cui si basa il completamento di `M-x` nell'editor.

// ===========================================================================
= Il valutatore <valutatore>
// ===========================================================================

Il valutatore sta in `eval.rs` ed è fatto di cinque funzioni che si chiamano
in quest'ordine: `eval` (il ciclo), `eval_step` (il permesso di sospendersi),
`eval_step_permitted` (il carburante e lo smistamento per tipo),
`eval_special_form_or_call_step` (le forme speciali) ed
`eval_macro_or_function_call_step` (le chiamate). Ognuna restituisce un
`EvalStep`: o un valore finito, o la forma successiva da valutare.

```rust
enum EvalStep<T: LispContext> {
    Done(LispExp<T>),                   // il passo ha prodotto il valore
    TailCall(LispExp<T>, Arc<Env<T>>),  // resta da valutare questa forma, qui
}
```

== Il trampolino <trampolino>

#estratto("eval.rs")[
```rust
pub fn eval<T: LispContext>(exp: &LispExp<T>, env: Arc<Env<T>>, ctx: &T)
    -> Result<LispExp<T>, EvalError<T>>
{
    let mut current_exp = exp.clone();
    let mut current_env = env;
    loop {
        match eval_step(&current_exp, current_env.clone(), ctx)? {
            EvalStep::Done(result) => return Ok(result),
            EvalStep::TailCall(next_exp, next_env) => {
                current_exp = next_exp;
                current_env = next_env;
            }
        }
    }
}
```
]

Un passo che sa che il proprio risultato è il valore di un'altra forma non la
valuta: la restituisce come `TailCall`, e il ciclo la valuta al giro
successivo, #emph[nello stesso frame Rust]. Così una chiamata in coda non
consuma stack (lo si è visto con `fatt` nel @panoramica).

#canvas(height: 6.5cm)[
  #node(2.0cm, 1.15cm, 3.2cm, 0.8cm, [`eval(exp, env, ctx)`], fill: paper)
  #carrow((2.0cm, 1.55cm), (2.0cm, 2.3cm))
  #node(2.0cm, 2.75cm, 3.2cm, 0.9cm, [`eval_step`\ prende il permesso di `yield`])
  #carrow((3.6cm, 2.75cm), (5.6cm, 2.75cm))
  #node(8.0cm, 2.75cm, 4.6cm, 0.9cm, [`eval_step_permitted`\ `consume_fuel(1)`, smista per tipo])
  #carrow((8.0cm, 3.2cm), (8.0cm, 4.1cm))
  #node(8.0cm, 4.65cm, 4.6cm, 1.0cm, [atomi, simboli, vettori, mappe →\ forme speciali → macro → funzioni])
  #carrow((10.3cm, 4.65cm), (12.4cm, 3.75cm))
  #carrow((10.3cm, 4.95cm), (12.4cm, 5.55cm))
  #node(14.2cm, 3.45cm, 3.2cm, 0.8cm, [`Done(valore)`], fill: paper)
  #node(14.0cm, 5.65cm, 3.6cm, 0.8cm, [`TailCall(forma, env)`], fill: accent.lighten(85%))
  #segment((15.8cm, 5.65cm), (16.3cm, 5.65cm), colour: accent)
  #segment((16.3cm, 5.65cm), (16.3cm, 0.35cm), colour: accent)
  #segment((16.3cm, 0.35cm), (2.0cm, 0.35cm), colour: accent)
  #carrow((2.0cm, 0.35cm), (2.0cm, 0.75cm), colour: accent)
  #note(8.6cm, 0.0cm, colour: accent)[il ciclo riparte con la nuova coppia]
  #carrow((14.2cm, 3.05cm), (14.2cm, 1.75cm))
  #note(13.0cm, 1.3cm)[`return Ok(valore)`]
]

Ogni altra valutazione annidata --- gli argomenti di una chiamata, le
condizioni, le forme non finali di un corpo --- chiama `eval` ricorsivamente, e
quindi apre un nuovo frame Rust. La tabella elenca tutte le posizioni di coda.

#ref-table(
  columns: (1fr, 1fr),
  header: ([In posizione di coda (`TailCall`)], [Valutato con una chiamata ricorsiva]),
  [l'ultima forma di `progn`, `let`, `let*`, `when`, `unless`, di una clausola di `cond`, del corpo di una funzione o di una chiusura chiamata in testa a una forma], [le forme precedenti di quei corpi],
  [i due rami di `if`], [la condizione di `if`, i test di `cond`],
  [l'ultima forma di `and` e di `or`], [le forme precedenti],
  [l'espansione di una macro], [il corpo della macro che produce l'espansione],
  [un dato valutato (`Cons`, dopo `data_to_form`)], [gli argomenti di ogni chiamata],
  [l'ultima forma di un gestore di `condition-case`], [la forma protetta di `condition-case`, il corpo di `catch` e di `unwind-protect`, ogni forma di `while`, `dolist`, `dotimes`, `prog1`, `prog2`],
  [una forma con una forma in testa, riscritta con il valore della testa], [la testa stessa],
)

#key[
  Una ricorsione in coda non consuma stack: una funzione che si richiama in
  coda 200 000 volte termina normalmente. Una ricorsione #emph[non] in coda
  consuma uno o più frame Rust per livello, e la limita lo stack, non il
  carburante: il passo più esterno di un thread annota la propria posizione
  sullo stack nativo e il budget di `LispContext::eval_stack_budget`, e un
  passo annidato che partirebbe oltre quel budget fallisce con
  `EvalDepthExceeded` invece di esaurire lo stack. Il budget predefinito è
  512 KiB in release e 1,5 MiB in debug, dove un livello costa circa 40 KB
  invece di 2; un thread creato da `spawn` riceve uno stack pari al budget più
  2 MiB.
  `catch`, `condition-case` (sulla forma protetta) e `unwind-protect` valutano
  il corpo dentro il proprio frame, perché devono esserci quando l'errore
  risale, e quindi non sono trasparenti alla chiamata in coda.
]

== Il permesso di sospendersi

`eval_step` esiste per un solo motivo: gestire il permesso di `yield`, una
variabile per thread che dice se la valutazione che sta per cominciare è in una
posizione da cui una fiber può essere sospesa e ripresa (@fiber).

#estratto("eval.rs")[
```rust
fn eval_step<T: LispContext>(exp: &LispExp<T>, env: Arc<Env<T>>, ctx: &T)
    -> Result<EvalStep<T>, EvalError<T>>
{
    let permitted = take_yield_permission();       // lo prende e lo azzera
    let _depth = EvalDepthGuard::enter(ctx)?;      // il controllo dello stack
    let step = eval_step_permitted(exp, env, ctx, permitted);
    // una chiamata in coda continua la stessa istruzione: il permesso passa
    if permitted && matches!(step, Ok(EvalStep::TailCall(..))) {
        grant_yield_permission();
    }
    step
}
```
]

Il permesso è #emph[consumato] all'inizio di ogni passo: qualunque valutazione
annidata dentro quel passo parte senza. È #emph[restituito] quando il passo
finisce con una chiamata in coda, perché la forma che continua è la stessa
istruzione. Le posizioni che concedono il permesso sono poche e sono descritte
nel @fiber.

== Lo smistamento per tipo <smistamento>

`eval_step_permitted` addebita un'unità di carburante, prima di qualunque altra
cosa, e poi guarda la variante dell'espressione.

#estratto("eval.rs")[
```rust
ctx.consume_fuel(1)?;
match exp {
    String(_) | Number(_) | Atom(_) | Fiber(_) | Lambda(_) | Primitive { .. }
        => Ok(Done(exp.clone())),
    Symbol(s) => {
        if s == "nil" || s == "t" || s.starts_with(':') { return Ok(Done(exp.clone())); }
        env.get_variable(s).map(Done).ok_or(UnboundVariable(s.to_string()))
    }
    Cons(_) => Ok(TailCall(data_to_form(exp)?, env)),
    Form(list) if list.is_empty() => Ok(Done(LispExp::nil())),
    Form(list) => match &list[0] {
        Symbol(s) => eval_special_form_or_call_step(s, &list[1..], env, ctx, permitted),
        Form(_)   => /* valuta la testa, riscrivi la forma, TailCall */,
        Lambda(l) => /* chiama la chiusura direttamente */,
        _         => Err(UnvalidFunctionCall),
    },
    Vector(v) => /* valuta ogni elemento, Done(nuovo vettore) */,
    Map(m)    => /* valuta ogni valore, Done(nuova mappa) */,
}
```
]

#ref-table(
  columns: (auto, 1fr),
  header: ([Variante], [Valutazione]),
  [`String`, `Number`, `Atom`, `Fiber`, `Lambda`, `Primitive`], [Valgono sé stessi.],
  [`Symbol`], [`nil`, `t` e le keyword (`:nome`) valgono sé stessi, senza cercarli; altrimenti si cerca la variabile, oppure `UnboundVariable`.],
  [`Cons`], [Un dato valutato: si converte con `data_to_form` e si restituisce come `TailCall`, così la forma ottenuta passa di nuovo da qui.],
  [`Form` vuota], [`nil`.],
  [`Form` con testa simbolo], [Forma speciale, macro o chiamata di funzione.],
  [`Form` con testa `Form`], [La testa viene valutata e la forma riscritta con il valore al suo posto: `((lambda (x) (* x 2)) 21)` vale 42.],
  [`Form` con testa `Lambda`], [Chiamata diretta della chiusura: argomenti valutati, nuovo ambiente, frame `<lambda>` nella pila delle chiamate. Accade quando la riscrittura della riga precedente mette una chiusura in testa.],
  [`Form` con altra testa], [`UnvalidFunctionCall`: `(1 2 3)` non è una chiamata.],
  [`Vector`, `Map`], [Si valutano gli elementi o i valori; le chiavi di una mappa restano testo.],
)

== Le forme speciali

Quando la testa è un simbolo, `eval_special_form_or_call_step` confronta il nome
con le forme speciali, scritte direttamente nei rami del suo `match`. Gli
argomenti di una forma speciale arrivano #emph[non valutati]: è la forma a
decidere che cosa valutare, quando e in quale ambiente. La tabella è il
riferimento completo; la colonna «coda» dice quali sottoforme sono valutate
come chiamata in coda, la colonna `yield` se il corpo può sospendersi.

#ref-table(
  columns: (auto, 1fr, auto, auto),
  header: ([Forma], [Comportamento], [Coda], [`yield`]),
  [`quote`], [Restituisce l'argomento, già convertito in dato dal lettore.], [---], [---],
  [`function`], [`#'X` si legge `(function X)`. Un'espressione `(lambda ...)` diventa una chiusura sull'ambiente corrente, come la `lambda` stessa; ogni altro argomento è restituito come dato, come fa `quote`. Vuole un solo argomento.], [---], [---],
  [`backquote`], [Modello con `,` (un valore) e `,@` (gli elementi di una lista). Un solo livello.], [---], [no],
  [`if`], [`(if C ALLORA [ALTRIMENTI])`. Solo #emph[una] forma «altrimenti»: le successive sono ignorate.], [sì], [nei rami],
  [`cond`], [Clausole `(TEST CORPO...)`; senza corpo restituisce il valore del test.], [sì], [sì],
  [`and`, `or`], [Cortocircuito; `(and)` è `t`, `(or)` è `nil`.], [l'ultima], [l'ultima],
  [`when`, `unless`], [Corpo valutato come un `progn`.], [sì], [sì],
  [`progn`], [Valuta il corpo, restituisce l'ultima forma.], [sì], [sì],
  [`prog1`, `prog2`], [Restituiscono la prima o la seconda forma.], [no], [no],
  [`while`], [Ripete finché la condizione è vera. Restituisce il valore dell'ultima forma eseguita, `nil` se il corpo non gira mai.], [no], [sì],
  [`dolist`], [`(dolist (VAR LISTA [RISULTATO]) CORPO...)`.], [no], [no],
  [`dotimes`], [`(dotimes (VAR N [RISULTATO]) CORPO...)`, `VAR` da 0 a N−1.], [no], [no],
  [`setq`], [Coppie `NOME VALORE`; restituisce l'ultimo valore.], [no], [---],
  [`aset`], [`(aset POSTO INDICE VALORE)`: cambia il vettore che una variabile tiene (@aset). Restituisce `VALORE`.], [no], [---],
  [`let`, `let*`], [Legami in parallelo o in sequenza; `(let ())` è ammesso, `(let)` no.], [sì], [sì],
  [`defvar`, `defconst`], [`(defvar NOME [VALORE [DOC]])`; restituisce il simbolo.], [no], [---],
  [`defun`], [`(defun NOME PARAMETRI [DOC] CORPO...)`.], [---], [---],
  [`defkernel`], [`(defkernel NOME ((PARAMETRO TIPO)...) TIPO [DOC] CORPO...)`: una `defun` con i tipi (@kernel).], [---], [---],
  [`lambda`], [Crea una chiusura sull'ambiente corrente; non registra docstring.], [---], [---],
  [`defmacro`], [Come `defun`, docstring compresa, nello spazio delle macro.], [---], [---],
  [`catch`], [`(catch TAG CORPO...)`: intercetta i `throw` con lo stesso tag.], [no], [no],
  [`condition-case`], [`(condition-case VAR FORMA GESTORE...)`: intercetta gli errori.], [nel gestore], [no],
  [`unwind-protect`], [`(unwind-protect FORMA PULIZIA...)`: le pulizie girano sempre.], [no], [no],
  [`spawn`], [`(spawn (lambda () ...))`: esegue la chiusura su un nuovo thread.], [---], [---],
  [`fiber`], [`(fiber CORPO...)`: un programma sospendibile; `(fiber)` è già finito.], [---], [---],
  [`yield`], [`(yield [VALORE])`: sospende la fiber corrente.], [---], [---],
)

`throw`, `signal`, `resume`, `funcall`, `apply` ed `eval` non sono forme
speciali ma primitive: ricevono gli argomenti già valutati. Le sezioni seguenti
descrivono gli algoritmi delle forme raggruppate per funzione; `catch`,
`condition-case` e `unwind-protect` sono nel @errori, `fiber` e `yield` nel
@fiber, `spawn` nel @thread.

=== `aset`: scrivere in un vettore <aset>

Un vettore è un valore: chi lo riceve può tenerlo, anche in un altro thread, e
non se lo vedrà cambiare. `(aset v i x)` cambia perciò la #emph[variabile]: da lì
in poi `v` tiene un vettore con `x` al posto `i`, e chi aveva il vecchio ha
ancora il vecchio. È una forma speciale perché deve conoscere il nome. Il posto
è una variabile, oppure `(aref POSTO INDICE)`, cioè un vettore dentro un altro;
altrimenti non ci sarebbe nulla da cambiare, ed è un errore.

`store.rs` lavora con il lock dell'ambiente preso, sul valore dov'è legato
(`Env::change`). Se il contatore dell'`Arc` dice che nessun altro tiene il
vettore (`Arc::get_mut`), ci scrive dentro: costo costante. Altrimenti lo copia e
lega la copia, pagando un'unità di carburante per elemento; da quel momento la
variabile ne ha uno suo. Un ciclo che riempie un vettore lo copia quindi al più
una volta, mentre con `(setq v (vector-set v i x))` lo copierebbe a ogni giro.
Il vecchio valore è rilasciato a lock lasciato. Perché un valore già scartato non
conti come un altro possessore, il corpo di una funzione lascia andare il valore
di ogni forma prima di valutare la successiva.

In Emacs il cambiamento si vede da chiunque tenga il vettore. Qui una funzione
che riempie il vettore ricevuto deve restituirlo: `(setq v (riempi v))`.

=== Corpi: `progn` e `eval_body_step`

Un #emph[corpo] è una sequenza di forme di cui conta solo il valore
dell'ultima. `progn`, `let`, `let*`, `when`, `unless`, le clausole di `cond` e
il corpo di ogni funzione lo valutano con la stessa funzione:

#estratto("eval.rs")[
```rust
fn eval_body_step<T>(body: &[LispExp<T>], env: Arc<Env<T>>, ctx: &T, permitted: bool)
    -> Result<EvalStep<T>, EvalError<T>>
{
    let Some((last, leading)) = body.split_last() else {
        return Ok(EvalStep::Done(LispExp::nil()));      // corpo vuoto: nil
    };
    run_statements(&body[..leading.len()], 0, &env, ctx, permitted, LispExp::nil(),
                   |from| Frame::Body { forms: body.to_vec(), from, env: env.clone() })?;
    Ok(EvalStep::TailCall(last.clone(), env))           // l'ultima: in coda
}
```
]

Le forme tranne l'ultima sono #emph[istruzioni]: il loro valore si scarta.
`run_statements` le valuta una a una, concedendo a ciascuna il permesso di
sospendersi se il corpo lo aveva, e sa descrivere «il resto del corpo» se una
di esse fa `yield` (il terzo argomento è la funzione che costruisce quella
descrizione, @fiber). L'ultima forma non viene valutata qui: torna al
trampolino come `TailCall`.

#canvas(height: 2.8cm)[
  #node(1.4cm, 0.5cm, 2.2cm, 0.6cm, [`(progn`], fill: paper)
  #node(3.9cm, 0.5cm, 2.2cm, 0.6cm, [`f1`])
  #node(6.4cm, 0.5cm, 2.2cm, 0.6cm, [`f2`])
  #node(8.9cm, 0.5cm, 2.2cm, 0.6cm, [`f3)`], fill: accent.lighten(85%))
  #group(2.6cm, 1.15cm, 5.1cm, 1.3cm, [`run_statements`])
  #note(2.9cm, 1.45cm)[`eval(f1)`, poi `eval(f2)`; valori scartati;\ un `yield` qui produce un `Frame::Body`]
  #carrow((8.9cm, 0.85cm), (11.2cm, 1.75cm), colour: accent)
  #node(13.4cm, 1.75cm, 4.2cm, 0.65cm, [`TailCall(f3, env)` al trampolino], fill: accent.lighten(85%))
]

=== Condizionali: `if`, `cond`, `and`, `or`, `when`, `unless`

Tutti valutano le condizioni con `eval` ricorsiva e restituiscono come
`TailCall` la forma da cui dipende il risultato:

- `if` valuta `C`; se è vera restituisce `TailCall(ALLORA)`, altrimenti
  `TailCall(ALTRIMENTI)` o, se manca, `nil`. Senza condizione è
  `IfNoConditionProvided`, senza ramo «allora» `IfNoTrueBrach`;
- `cond` prova le clausole in ordine; alla prima con il test vero valuta il
  corpo con `eval_body_step`, o restituisce il valore del test se il corpo è
  vuoto. Una clausola che non è una lista non vuota è `CondInvalidClause`;
- `and` valuta tutte le forme tranne l'ultima e si ferma con `nil` alla prima
  falsa; `or` si ferma con il primo valore vero; in entrambi i casi l'ultima
  forma è una chiamata in coda;
- `when` e `unless` valutano la condizione e poi il corpo con `eval_body_step`.

=== Cicli: `while`, `dolist`, `dotimes`

`while` valuta prima la condizione: se è falsa restituisce `nil` senza toccare
il corpo. Poi le strade sono due. Se la forma #emph[non] ha il permesso di
sospendersi, gira un ciclo semplice: valuta le forme del corpo con `eval`,
ricorda il valore dell'ultima, rivaluta la condizione. Se ha il permesso,
passa a `run_while`, la stessa funzione che userà la ripresa di una fiber
sospesa a metà di un'iterazione:

#estratto("eval.rs")[
```rust
fn run_while<T>(condition: &LispExp<T>, forms: &[LispExp<T>], from: usize,
                env: &Arc<Env<T>>, ctx: &T, carried: LispExp<T>)
    -> Result<LispExp<T>, EvalError<T>>
{
    let frame_at = |from| Frame::While { condition: …, forms: …, from, env: … };
    // finisce l'iterazione in corso (da FROM), poi itera normalmente
    let mut last = run_statements(forms, from, env, ctx, true, carried, frame_at)?;
    loop {
        if eval(condition, env.clone(), ctx)?.is_nil() { return Ok(last); }
        last = run_statements(forms, 0, env, ctx, true, LispExp::nil(), frame_at)?;
    }
}
```
]

Tutte le forme del corpo di un `while` sono istruzioni, e quindi tutte
possono sospendersi; la condizione no. `while` non crea un ambiente nuovo.

`dolist` e `dotimes` sono più semplici. Valutano la lista o il conteggio,
creano un ambiente figlio con la variabile del ciclo, e per ogni elemento (o
ogni intero da 0 a N−1) aggiornano la variabile con `update_variable` e valutano
le forme del corpo con `eval`. La forma `RISULTATO`, se c'è, è valutata alla
fine nell'ambiente del ciclo, dove la variabile vale ancora l'ultimo elemento
(per `dolist`) o N−1 (0 se il ciclo non gira). Il conteggio di `dotimes` è
troncato a intero; una lista di `dolist` che non è una lista è
`WrongArgumentType`. Il ciclo di questi due costrutti è scritto in Rust e
addebita un'unità di carburante per iterazione, prima di aggiornare la
variabile, anche con il corpo vuoto: un `(dotimes (i 1e12))` si ferma quando
il budget finisce. Nessuna delle loro forme può sospendersi.

Questo è ciò che fa un ciclo; a farlo, se non può sospendersi, è di solito il
codice preparato (@preparate), in una funzione come al primo livello.

=== Legami: `setq`, `let`, `let*`, `defvar`, `defconst`

`setq` richiede un numero pari di argomenti (`SetqWrongNumberOfArgs`) e un
simbolo in ogni posizione dispari (`SetqSymbolRequired`). Per ogni coppia valuta
il valore e prova `update_variable`; se nessun anello ha la variabile, la crea
con `set_variable` nell'ambiente corrente. Le coppie sono assegnate in ordine,
quindi `(setq a 1 b a)` dà a `b` il nuovo valore di `a`.

`let` crea un figlio, valuta #emph[ogni] valore nell'ambiente #emph[esterno] e
lo lega nel figlio; poi valuta il corpo nel figlio. `let*` è identico, ma
valuta ogni valore nel figlio stesso, dove i legami precedenti sono già
visibili. Un legame è `(NOME FORMA)` oppure un `NOME` nudo, che vale `nil`
(`parse_let_binding`); ogni altra forma è `LetUnvalidBindingAt(indice)`.

```lisp
(let ((x 1)) (let  ((x 2) (y x)) y))   ; => 1: y vede la x esterna
(let ((x 1)) (let* ((x 2) (y x)) y))   ; => 2: y vede la x appena legata
```

`defvar` e `defconst` controllano la forma prima di toccare qualunque cosa (al
massimo tre argomenti, il primo un simbolo, la docstring una stringa), poi
mettono la docstring nelle proprietà del simbolo #emph[a ogni valutazione], e
infine assegnano: `defconst` sempre, `defvar` solo se `get_variable` non trova
la variabile. È questa regola che permette di ricaricare un modulo senza
perdere un valore che l'utente ha cambiato nel frattempo. Il valore è legato
nell'ambiente corrente.

=== Definizioni: `defun`, `lambda`, `defmacro`

Le tre forme costruiscono una `Lambda` e differiscono solo in ciò che ne fanno:
`lambda` la restituisce, `defun` la lega nello spazio delle funzioni,
`defmacro` in quello delle macro. In tutti e tre i casi l'ambiente catturato è
quello corrente. `defun` e `defmacro` leggono la definizione con la stessa
funzione, `parse_definition`, che serve anche al preludio (@preludio).
`defkernel` controlla e toglie i tipi, e poi passa di lì anche lei (@kernel).

La lista dei parametri è analizzata da `parse_lambda_params`, un piccolo
automa a quattro stati che smista i simboli in tre gruppi:

#canvas(height: 2.7cm)[
  #node(1.8cm, 1.0cm, 2.6cm, 0.7cm, [`Required`])
  #node(6.0cm, 1.0cm, 2.6cm, 0.7cm, [`Optional`])
  #node(10.2cm, 1.0cm, 2.6cm, 0.7cm, [`Rest`])
  #node(14.4cm, 1.0cm, 2.6cm, 0.7cm, [`RestDone`])
  #carrow((3.1cm, 1.0cm), (4.7cm, 1.0cm), label: [`&optional`], dy: -8pt)
  #carrow((7.3cm, 1.0cm), (8.9cm, 1.0cm), label: [`&rest`], dy: -8pt)
  #carrow((11.5cm, 1.0cm), (13.1cm, 1.0cm), label: [un nome], dy: -8pt)
  #segment((1.8cm, 1.35cm), (1.8cm, 1.85cm))
  #segment((1.8cm, 1.85cm), (10.2cm, 1.85cm))
  #carrow((10.2cm, 1.85cm), (10.2cm, 1.35cm))
  #note(4.2cm, 1.9cm)[`&rest` anche direttamente dagli obbligatori]
  #note(0.3cm, 0.1cm)[un nome → obbligatori]
  #note(4.9cm, 0.1cm)[un nome → facoltativi]
]

Un `&optional` fuori da `Required`, o un secondo `&rest`, è
`DefunMisplacedParamMarker`; un `&rest` senza nome dopo, o con più di un nome,
è `DefunRestMustHaveExactlyOneParam`; un parametro che non è un simbolo è
`DefunParamIsNotASymbol`. Un altro nome che comincia con `&`, come `&key` o
`&body`, è `DefunInvalidParameterName`: letto come un nome qualunque
prenderebbe in silenzio un argomento per sé.

`defun` considera docstring il terzo argomento solo se è una stringa #emph[e]
dopo di esso ci sono altre forme: `(defun f () "ciao")` è una funzione che
restituisce `"ciao"`. `defmacro` segue la stessa regola; `lambda` non
registra docstring.

== Chiamate di funzione e macro <chiamate>

Se il nome in testa non è una forma speciale, `eval_macro_or_function_call_step`
cerca prima una macro e poi una funzione.

#canvas(height: 6.4cm)[
  #node(8.1cm, 0.5cm, 5.4cm, 0.8cm, [`(nome arg1 arg2 ...)`], fill: paper)
  #carrow((8.1cm, 0.9cm), (8.1cm, 1.45cm))
  #node(8.1cm, 1.85cm, 5.4cm, 0.8cm, [`nome` è una forma speciale?])
  #carrow((10.8cm, 1.85cm), (11.85cm, 1.85cm), label: [sì], dy: -7pt)
  #node(14.0cm, 1.85cm, 4.2cm, 0.8cm, [ramo del `match`\ (argomenti non valutati)])
  #arrow((8.1cm, 2.25cm), (8.1cm, 2.85cm), label: [no], label-dx: 5pt, label-dy: -5pt)
  #node(8.1cm, 3.25cm, 5.4cm, 0.8cm, [`env.get_macro(nome)`?])
  #carrow((10.8cm, 3.25cm), (11.85cm, 3.25cm), label: [sì], dy: -7pt)
  #node(14.0cm, 3.25cm, 4.2cm, 1.0cm, [lega gli argomenti #emph[non valutati],\ valuta il corpo → `TailCall(espansione)`])
  #arrow((8.1cm, 3.65cm), (8.1cm, 4.25cm), label: [no], label-dx: 5pt, label-dy: -5pt)
  #node(8.1cm, 4.65cm, 5.4cm, 0.8cm, [valuta gli argomenti, `env.get_function(nome)`])
  #carrow((6.4cm, 5.05cm), (3.6cm, 5.75cm))
  #carrow((9.8cm, 5.05cm), (12.6cm, 5.75cm))
  #node(3.6cm, 6.05cm, 5.6cm, 0.6cm, [`Lambda`: nuovo `Env`, `bind_lambda_args`, `eval_body_step`], size: 8pt)
  #node(12.6cm, 6.05cm, 5.6cm, 0.6cm, [`Primitive`: `pointer(args, env, ctx)` → `Done`], size: 8pt)
  #note(0.2cm, 4.3cm)[nessuna delle due:\ `UndefinedFunction`]
]

=== Chiamare una funzione

#estratto("eval.rs")[
```rust
fn eval_function_call_step<T>(symbol: &str, args: &[LispExp<T>], env: Arc<Env<T>>,
                              ctx: &T, permitted: bool) -> Result<EvalStep<T>, EvalError<T>>
{
    let mut evaled_args = Vec::new();
    for arg in args { evaled_args.push(eval(arg, env.clone(), ctx)?); }  // da sinistra

    if let Some(func) = env.get_function(symbol) {
        ctx.push_call_frame(symbol);
        if let LispExp::Lambda(lambda) = func {
            let call_frame = Env::new_child(&lambda.env);     // figlio della DEFINIZIONE
            bind_lambda_args(&lambda, &evaled_args, &call_frame)?;
            let step = eval_body_step(&lambda.body, call_frame, ctx, permitted);
            pop_unless_failed(ctx, &step);
            step
        } else if let LispExp::Primitive(primitive) = func {
            let result = (primitive.pointer)(&evaled_args[..], env.clone(), ctx)?; // env del CHIAMANTE
            ctx.pop_call_frame();
            Ok(EvalStep::Done(result))
        } else { Err(EvalError::UncorrectFunctionDefinition) }
    } else { Err(EvalError::UndefinedFunction(symbol.into())) }
}
```
]

L'ordine conta. Gli argomenti sono valutati #emph[prima] di cercare la
funzione, ciascuno con una `eval` ricorsiva, quindi senza permesso di
sospendersi. Il frame della pila delle chiamate è aperto prima di legare gli
argomenti, così un numero sbagliato di argomenti compare nel backtrace con il
nome della funzione chiamata. Una `Lambda` riceve un ambiente figlio del
#emph[suo] ambiente; una primitiva riceve l'ambiente del #emph[chiamante], ed è
per questo che `eval`, `eval-string` e `boundp` vedono le variabili locali di
chi le chiama. Il corpo della funzione non viene valutato qui: `eval_body_step`
valuta le istruzioni e restituisce l'ultima forma come `TailCall`, e il frame
viene tolto #emph[prima] che il trampolino la valuti.

=== Legare gli argomenti: `bind_lambda_args`

#estratto("utils.rs")[
```rust
let min = lambda.params.len();
let max = min + lambda.optionals.len();
if args.len() < min || (lambda.rest.is_none() && args.len() > max) {
    return Err(WrongNumberOfArguments { expected: if args.len() < min { min } else { max },
                                        got: args.len() });
}
let mut idx = 0;
for name in &lambda.params {
    call_frame.set_variable(name.clone(), args[idx].clone());
    idx += 1;
}
for name in &lambda.optionals {
    let value = args.get(idx).cloned().unwrap_or_else(LispExp::nil);
    call_frame.set_variable(name.clone(), value);
    idx += 1;
}
if let Some(rest) = &lambda.rest {
    let start = idx.min(args.len());
    call_frame.set_variable(rest.clone(), LispExp::proper_list(args[start..].to_vec()));
}
```
]

#ref-table(
  columns: (4.4cm, 2.0cm, 1fr),
  header: ([Parametri], [Argomenti], [Legami]),
  [`(a b)`], [`1 2`], [`a=1`, `b=2`],
  [`(a b)`], [`1`], [`WrongNumberOfArguments { expected: 2, got: 1 }`],
  [`(a &optional b c)`], [`1 2`], [`a=1`, `b=2`, `c=nil`],
  [`(a &optional b)`], [`1 2 3`], [`WrongNumberOfArguments { expected: 2, got: 3 }`],
  [`(a &rest r)`], [`1 2 3`], [`a=1`, `r=(2 3)`],
  [`(a &optional b &rest r)`], [`1`], [`a=1`, `b=nil`, `r=nil` (l'indice è limitato con `min`)],
  [`(&rest r)`], [nessuno], [`r=nil`],
)

La stessa funzione lega gli argomenti di una macro. Lì gli «argomenti» sono le
sottoforme non valutate, e il contenitore di `&rest` è comunque una lista di
dati, che il corpo della macro scorre con `car` e `cdr`.

=== Espandere una macro

#estratto("eval.rs")[
```rust
if let Some(LispExp::Lambda(macro_lambda)) = env.get_macro(symbol) {
    let expand_frame = Env::new_child(&macro_lambda.env);
    bind_lambda_args(&macro_lambda, args, &expand_frame)?;   // argomenti NON valutati
    let mut expansion = LispExp::nil();
    for form in &macro_lambda.body {
        expansion = eval(form, expand_frame.clone(), ctx)?;   // il corpo produce un dato
    }
    Ok(EvalStep::TailCall(expansion, env))                   // valutata dove sta la chiamata
}
```
]

Una macro è una funzione che riceve codice e restituisce codice. Il percorso di
`(my-when t 1 2)` con la macro dell'esempio:

```lisp
(defmacro my-when (c &rest body) `(if ,c (progn ,@body)))
(my-when t 1 2)
```

+ `get_macro("my-when")` trova la `Lambda`; si crea un figlio del suo ambiente.
+ `bind_lambda_args` lega `c` al simbolo `t` e `body` alla lista `(1 2)`: sono
  le sottoforme come le ha scritte il chiamante.
+ Il corpo, un backquote, produce il #emph[dato] `(if t (progn 1 2))`, una catena
  di `Cons`.
+ Il dato torna al trampolino come `TailCall` nell'ambiente del #emph[chiamante].
+ Al giro successivo `eval_step_permitted` vede una `Cons`, la converte con
  `data_to_form` in una `Form` e la restituisce di nuovo come `TailCall`.
+ Il giro dopo valuta `(if t (progn 1 2))` come qualunque altra forma: vale `2`.

Per difetto l'espansione avviene a ogni valutazione. Un ospite il cui
`cache_macro_expansions` risponde `true` fa invece conservare a ogni punto di
chiamata la sua espansione, già convertita in forma, con la macro che l'ha
prodotta: la riusa finché il nome è legato a quella stessa macro, confrontata
per allocazione. Le espansioni stanno accanto alle forme, in una tabella per
thread indicizzata per indirizzo della forma (`expansions.rs`). Ogni voce
tiene un riferimento debole alla forma, così l'indirizzo non passa a un'altra
forma finché la voce esiste; le voci delle forme rilasciate escono quando la
tabella raddoppia. Le forme non crescono, e un ospite che non usa la cache non
paga nulla. Poiché l'espansione è una
chiamata in coda, eredita il permesso di sospendersi della posizione in cui
compare la chiamata alla macro. Una macro che introduce variabili temporanee
prende i loro nomi da `gensym`, che dà un simbolo internato con un nome che
nessuno usa ancora (@obarray): non esiste `make-symbol`, perché i simboli
sono sempre internati.

=== Il backquote

`eval_backquote` percorre il modello e costruisce un dato. Non è ricorsivo:
tiene una pila di compiti e una pila dei valori già costruiti, così un modello
profondo non consuma lo stack:

#estratto("eval.rs")[
```rust
enum Task<'a, T: LispContext> {
    Visit(&'a LispExp<T>, usize),     // un pezzo del modello, al suo livello
    ListItem(&'a LispExp<T>, usize),  // un elemento di lista: può essere ,@
    Splice(&'a LispExp<T>),           // valuta ,@X e ne aggiunge gli elementi
    FinishList(usize),                // da qui in poi i valori sono una lista
    FinishCons(usize),                // ... una lista puntata
    FinishVector(usize),
    FinishMap(Vec<String>),
}
```
]

Ogni `Visit` porta il #emph[livello] del backquote, che parte da 1. Un
`(backquote X)` annidato visita `X` al livello successivo, un `(unquote X)` o
un `(unquote-splicing X)` al precedente; solo al livello 1 `,X` viene valutato
e `,@X` inserisce gli elementi della lista che produce (una `Cons` propria,
una `Form` o `nil`; altrimenti `WrongArgumentType`). Una virgola di un livello
più interno resta nel risultato come `(unquote X)`, pronta per l'espansione
successiva. Un `,@` fuori da una lista, anche dentro un vettore o come
valore di una mappa, è un errore. I `Finish…` ricordano
quanti valori c'erano sulla pila quando il contenitore è cominciato, e alla
fine prendono ciò che è stato aggiunto dopo: così un `,@` può aggiungere un
numero qualunque di elementi.

#canvas(height: 3.4cm)[
  #node(5.2cm, 0.5cm, 9.6cm, 0.65cm, [modello #raw("`(a ,x ,@ys (b ,x))") con `x = 1` e `ys = (2 3)`], fill: paper)
  #node(1.1cm, 1.9cm, 1.4cm, 0.6cm, [`a`])
  #node(3.3cm, 1.9cm, 2.0cm, 0.6cm, [`,x` → `1`])
  #node(6.0cm, 1.9cm, 2.6cm, 0.6cm, [`,@ys` → `2`, `3`])
  #node(9.6cm, 1.9cm, 3.6cm, 0.6cm, [`(b ,x)` → visita annidata → `(b 1)`])
  #carrow((2.0cm, 0.85cm), (1.2cm, 1.6cm))
  #carrow((3.6cm, 0.85cm), (3.3cm, 1.6cm))
  #carrow((5.4cm, 0.85cm), (6.0cm, 1.6cm))
  #carrow((7.6cm, 0.85cm), (9.4cm, 1.6cm))
  #carrow((11.45cm, 1.9cm), (12.2cm, 1.9cm))
  #node(14.1cm, 1.9cm, 3.6cm, 0.65cm, [`(a 1 2 3 (b 1))`], fill: paper)
  #note(0.2cm, 2.6cm)[il risultato è una lista di dati costruita con `proper_list`; `,@` aggiunge gli #emph[elementi] della lista, `,` un solo valore]
]

Un atomo è restituito com'è. Una lista puntata del modello è visitata cella
per cella: il `car` è un elemento di lista e il `cdr` la coda, quindi
#raw("`(a ,@xs . ,b)") espande sia `,@xs` sia la coda `,b`. Vettori e mappe sono
visitati elemento per elemento; i valori di una mappa sono espansi in ordine di
chiave, e le chiavi restano testo. Le virgole vengono valutate da sinistra a
destra.

=== Chiamare da Rust: `call_callable`

#estratto("base/mod.rs")[
```rust
pub fn call_callable<T>(func: &LispExp<T>, call_args: &[LispExp<T>],
                        env: Arc<Env<T>>, ctx: &T) -> Result<LispExp<T>, EvalError<T>>
{
    match func {
        LispExp::Lambda(lambda) => {
            let call_frame = Env::new_child(&lambda.env);
            bind_lambda_args(lambda, call_args, &call_frame)?;
            // ogni forma con eval diretta; l'ultima dà il valore
            for exp in &lambda.body[..last] { eval(exp, call_frame.clone(), ctx)?; }
            eval(lambda.body.last(), call_frame, ctx)
        }
        LispExp::Primitive(primitive) => (primitive.pointer)(call_args, env, ctx),
        LispExp::Symbol(name) => match env.get_function(name) {
            Some(resolved) => call_callable(&resolved, call_args, env, ctx),
            None => Err(EvalError::UndefinedFunction(name.to_string())),
        },
        _ => Err(EvalError::UncorrectFunctionDefinition),
    }
}
```
]

È il modo di chiamare qualcosa che si ha già in mano --- una lambda, una
primitiva o un simbolo che nomina una funzione --- con argomenti già valutati.
La usano `funcall`, `apply`, `mapcar`, `mapc`, `sort` e l'editor quando richiama Lisp da
Rust (hook, callback del minibuffer, lavori di sfondo). Rispetto a una chiamata
del valutatore ha tre differenze: non registra un frame nel backtrace, non
concede il permesso di sospendersi (un `yield` nel corpo è `YieldNotAllowed`),
e l'ultima forma è valutata con una `eval` ricorsiva invece che in coda.

== Le chiusure preparate <preparate>

Il valutatore descritto fin qui rifà a ogni chiamata lo stesso lavoro: confronta
la testa di ogni forma con le forme speciali, cerca ogni nome risalendo gli
ambienti, crea un ambiente per ogni `let`. Dalla terza chiamata in poi, o dalla
prima se ha un ciclo, una chiusura ha invece un `Code`: il suo corpo riscritto in
nodi (`Node`) dove tutto questo è già deciso. Il risultato è identico; il tempo è
da due a dieci volte minore.

*Quando.* Per una chiamata `ready` è l'unico ingresso: dice se c'è un codice
valido, e altrimenti lo prepara o lascia fare all'interprete. Non c'è per una
chiamata che può sospendersi, per un ospite che ha una `SourceMap`, per una
chiusura che sta dentro uno scope con funzioni proprie (un `defun` locale: lo
stesso testo chiamerebbe funzioni diverse) e per un kernel. Le chiusure create
dalla stessa `lambda` del testo condividono il codice; una `Lambda` clonata no,
perché chi la clona può cambiarle il corpo.

*Le variabili.* Ogni variabile locale ha uno slot, un indice in un vettore. Ma in
Lisp una variabile si può raggiungere anche per nome: da una primitiva che legge
un'impostazione del chiamante, da `set`, da una chiusura, da una forma lasciata
all'interprete. Per loro la chiamata #emph[presta] un ambiente la cui tabella è una
vista sugli slot (`Entries::Frame`): gli slot vi si trasferiscono e poi tornano,
senza copie. Se qualcosa trattiene l'ambiente prestato, quasi sempre una
chiusura, le variabili che vede restano lì, e la chiamata le legge e le scrive
lì finché serve. Ogni variabile sta così in un posto solo, come negli ambienti
dell'interprete.

*Le funzioni.* Un nodo di chiamata punta già alla funzione che il nome aveva
quando il codice è stato preparato. Un contatore globale, `EPOCH`, avanza a ogni
`defun`, `defmacro` o `defalias`: quando è avanzato si ricontrollano i nomi usati
dal codice, e se uno è cambiato si prepara un codice nuovo. Se cambia mentre il
codice sta girando, quella chiamata finisce chiamando per nome (`outdated`), e
le macro tornano all'interprete.
I riferimenti sono deboli: una funzione ridefinita si libera.

*Le macro.* Il codice non espande nulla: usa le espansioni che la cache ha già.
Una chiamata di macro mai valutata resta una forma per l'interprete, che la
espande quando ci arriva, come sempre; il codice successivo la trova espansa.

*I cicli.* Risolvere un corpo costa circa quanto interpretarlo una volta: una
funzione chiamata una volta o due, come quasi tutte mentre un programma parte,
non lo recupererebbe, e per questo aspetta la terza chiamata. Ma una sola
chiamata con un ciclo può essere tutto il lavoro di un programma: una chiusura
che ne ha uno (`has_loop`) è preparata subito. E un ciclo non arriva in fondo con
un codice che può essere migliore: dopo un giro che ha espanso le sue macro, o
ridefinito una funzione che chiama (`is_late`), `compile_again` risolve di nuovo
quella sola forma da dove sta (`Spot`: le variabili visibili, il primo slot
libero), e una `Run` nuova prende slot, scope e carburante dovuto di quella in
corso e fa i giri che restano (`go_on`). I giri di attesa raddoppiano ogni
volta, così un ciclo che ridefinisce qualcosa a ogni giro non è risolto a ogni
giro. In una funzione chiamata una volta sola, il giro di un `while` con `setq`
prende 46 ns invece di 437, e con `push` e `incf` 168 invece di 927.

*Fuori dalle chiusure.* Un ciclo può non stare in una chiusura preparata: è una
forma di primo livello, o l'espansione di una macro, o sta in una chiusura che è
interpretata sempre. Allora è risolto da solo (`in_place`), per la sola volta in
cui è valutato. Al primo livello lo è subito, insieme al `let` o `let*` che lo
contiene, dove di solito stanno le sue variabili; altrove quando ha almeno
quattro giri davanti, o per un `while` tre alle spalle (`LEAST_TURNS`), perché la
stessa forma può essere valutata molte volte, e il suo codice non resta. La `Run`
lavora nell'ambiente dove la forma si trova: ciò che vi si lega per nome, come con
un `defvar` in un `while` di primo livello, è legato lì (`given`). Il giro di un
`while` di primo livello passa da 418 a 57 ns.

*Il resto è dell'interprete.* Ciò che `compile.rs` non riconosce, o è mal formato,
diventa un nodo `Form`, valutato da `eval` nell'ambiente prestato: così ogni
errore ha un solo autore.

*Le risposte.* Un nodo risponde con un valore o con un errore, e un `EvalError`
è tre volte un valore: ogni risposta passerebbe per la memoria. Nel codice
preparato un errore sta quindi in un `Box` (`Failure`), e una risposta in due
parole, come un valore (@due-parole); ne esce dove comincia l'interprete,
perché `eval` è dell'API e restituisce un `EvalError`. I programmi di prova
vanno da 1,3 a 1,8 volte più veloci che con risposte in memoria, 1,5 in media.
Un errore costa un'allocazione, che però si ripaga: intercettarne uno in un
ciclo prende 172 ns invece di 198.

*Gli operandi.* Quelli di un'operazione (`Node::One`, `Node::Two`) quasi sempre si
possono guardare dove sono: una costante, una variabile, o un `car`, un `cdr` o un
`nth` di una di queste. `look` ne dà un riferimento, e così non si copia nulla né
si conta un proprietario in più. `number` dà invece il numero, che resta in un
registro anche attraverso operazioni aritmetiche una dentro l'altra, un `aref` o
una variabile catturata. Quanti passi sono lo si sa già quando si prepara il
codice: il nodo lo dice, e si addebitano insieme. Se dice zero, gli operandi si
valutano uno per volta (`two_in_turn`): per conoscerne uno qualcosa deve girare, o
l'operazione li vuole per sé, come `cons`. Così finisce anche quella che, viste le
sue parti, non è delle facili (`easy_two`): guardarle non ha avuto effetti, e gli
errori hanno ancora un solo autore.

*Le chiamate.* Gli argomenti di una chiamata stanno in un vettore che diventa gli
slot di chi è chiamato; quando questo ritorna il vettore, vuoto, serve per la
chiamata dopo (`Spare`). Una chiusura che chiama sé stessa si riconosce
dall'indirizzo e non conta un proprietario in più: chi l'ha chiamata la tiene già.
Dell'ultima funzione chiamata invece non si tiene nulla: ridefinita, resterebbe
viva con ciò che aveva catturato, e un `aset` pagherebbe una copia in più.

*Lo stack.* `value`, `test`, `act` ed `end` si annidano quanto le espressioni, a
ogni livello di una ricorsione. Perciò scelgono soltanto, e ciò che tiene
qualcosa sullo stack sta in una funzione sua, mai espansa in loro; lo stesso vale
per i casi rari, come gli errori. Una ricorsione non in coda arriva così più in
fondo.

*Il carburante* è lo stesso, unità per unità, ma pagato a gruppi: `owed` conta i
passi fatti, e si salda prima che giri qualunque altra cosa, almeno ogni 64 passi
di un ciclo, e alla fine. Un'interruzione arriva quindi con un ritardo di pochi
microsecondi. Se non ce n'è abbastanza per il gruppo, è speso fino all'ultima
unità, come fa l'interprete, e ciò che non si riesce a pagare resta dovuto, così
un ciclo che intercetta i propri errori finisce comunque. L'unica voce che può
cambiare è la copia di `aset`: l'interprete tiene gli argomenti di una chiamata
un po' più a lungo, e può trovarne condiviso uno che qui non lo è.

`prepared_tests.rs` esegue gli stessi programmi nei due modi e confronta valori,
errori, pila delle chiamate e carburante. Resta una differenza voluta: se una
primitiva dell'ospite chiama `Env::set_variable` sull'ambiente del chiamante con
il nome di una variabile locale di uno scope più esterno della stessa funzione,
qui assegna quella variabile invece di legarne una nuova.

== La pila delle chiamate per i backtrace <backtrace>

Prima del corpo di una funzione o di una primitiva il valutatore chiama
`ctx.push_call_frame(nome)` (`<lambda>` per le chiusure chiamate in testa a
una forma). La pila appartiene all'host; il valutatore si limita a dire quando
un frame entra e quando esce, con un protocollo preciso implementato da
`pop_unless_failed`:

#ref-table(
  columns: (auto, 1fr),
  header: ([Come finisce la chiamata], [Cosa succede al frame]),
  [valore o chiamata in coda], [`pop`: il lavoro del frame è finito.],
  [errore], [resta: quando l'errore arriva in cima, la pila descrive esattamente le chiamate attive al momento del guasto, ed è ciò che l'editor mostra come backtrace.],
  [sospensione (`yield`)], [`pop`: una fiber parcheggiata non sta chiamando nessuno.],
)

#canvas(height: 3.4cm)[
  #segment((0.4cm, 2.9cm), (16.2cm, 2.9cm), colour: dim)
  #note(15.4cm, 3.0cm)[tempo]
  #node(1.9cm, 0.5cm, 2.6cm, 0.6cm, [`push("f")`])
  #node(4.9cm, 0.5cm, 2.6cm, 0.6cm, [`push("g")`])
  #node(7.9cm, 0.5cm, 2.6cm, 0.6cm, [`push("car")`])
  #node(11.1cm, 0.5cm, 3.2cm, 0.6cm, [`car` fallisce], fill: warm.lighten(85%))
  #node(14.6cm, 0.5cm, 3.0cm, 0.6cm, [pila: `f g car`], fill: paper)
  #note(0.4cm, 1.3cm)[`(defun f () (g) nil)` · `(defun g () (car 5) nil)` · `(f)`]
  #note(0.4cm, 1.8cm)[Nessun frame viene tolto durante lo srotolamento: l'host trova in cima esattamente le tre chiamate attive.\ Se lo stesso errore fosse intercettato, chi lo intercetta riporterebbe la pila alla profondità che aveva annotato.]
]

Chi intercetta un errore (`catch`, `condition-case`, `unwind-protect`,
`eval-string-safe`) annota `call_frame_depth()` prima e chiama
`truncate_call_frames` dopo, così i frame di un fallimento già gestito non
compaiono nel backtrace successivo.

Le chiamate in coda non appaiono nella pila: il frame di una funzione viene
tolto quando il suo corpo restituisce l'ultima forma al trampolino, cioè
#emph[prima] che quella forma venga valutata. Nell'esempio le due funzioni
terminano con `nil` proprio perché la chiamata che fallisce non sia l'ultima
forma: con `(defun g () (car 5))` il frame di `g` sarebbe già uscito quando
`car` fallisce, e la pila conterrebbe solo `f` e `car`.

// ===========================================================================
= Errori e uscite non locali <errori>
// ===========================================================================

== Un solo canale per tre cose diverse

`EvalError<T>` è generico su `T` perché alcune varianti portano valori Lisp.
Le varianti si dividono in tre famiglie.

#ref-table(
  columns: (auto, 1fr, auto),
  header: ([Famiglia], [Varianti], [Chi le ferma]),
  [Errori], [`UnboundVariable`, `UndefinedFunction`, `WrongNumberOfArguments`, `WrongArgumentType`, `OutOfFuel`, `RuntimeMessage`, `Signal { symbol, data }`, `YieldNotAllowed` e le forme malformate (tabella sotto)], [`condition-case`],
  [Trasferimenti], [`Throw { tag, value }`], [il `catch` con lo stesso tag],
  [Sospensioni], [`Yielded { value, frames }`], [`resume`],
)

Usare `Err` anche per `throw` e `yield` è la scelta naturale in Rust: `?`
propaga già un `Err` attraverso ogni frame, quindi nessun punto del valutatore
deve sapere che un trasferimento lo sta attraversando. Chi deve fermarne uno lo
riconosce per variante.

#ref-table(
  columns: (7.0cm, 1fr),
  header: ([Errore di forma malformata], [Esempio che lo produce]),
  [`QuoteNotOneArgument`], [`(quote a b)`],
  [`IfNoConditionProvided`, `IfNoTrueBrach`], [`(if)`, `(if t)`],
  [`SetqSymbolRequired`, `SetqWrongNumberOfArgs`], [`(setq 1 2)`, `(setq a)`],
  [`DefunNameMustBeASymbol`, `DefunNotCorrectExpression`], [`(defun "f" () 1)`, `(defun f ())`],
  [`DefunParamsAreNotAList`, `DefunParamIsNotASymbol`], [`(defun f x 1)`, `(lambda (1) 1)`],
  [`DefunMisplacedParamMarker`, `DefunRestMustHaveExactlyOneParam`], [`(lambda (&rest a &optional b) 1)`, `(lambda (&rest) 1)`],
  [`LetNoBindingsProvided`, `LetUnvalidBindingList`, `LetUnvalidBindingAt(i)`], [`(let)`, `(let 5 1)`, `(let ((1 2)) 1)`],
  [`CondInvalidClause`], [`(cond 5)`, `(cond ())`],
  [`DolistInvalidBinding`, `DotimesInvalidBinding`], [`(dolist x)`, `(dotimes (i))`],
  [`DefvarNameMustBeASymbol`, `DefvarDocMustBeAString`], [`(defvar)`, `(defvar x 1 2)`],
  [`BackquoteNotOneArgument`], [`(backquote a b)`],
  [`ConditionCaseInvalidVariable`, `ConditionCaseInvalidHandler`], [`(condition-case 5 x)`, `(condition-case e x 5)`],
  [`UnvalidFunctionCall`, `UncorrectFunctionDefinition`], [`(1 2)`, una lista puntata valutata; un valore non chiamabile nello spazio delle funzioni],
)

== Come si propaga

#canvas(height: 5.0cm)[
  #node(2.8cm, 0.5cm, 5.2cm, 0.8cm, [`(catch 'fine ...)`], fill: paper)
  #node(2.8cm, 1.75cm, 5.2cm, 0.8cm, [`(condition-case e ...)`], fill: paper)
  #node(2.8cm, 3.0cm, 5.2cm, 0.8cm, [`(unwind-protect corpo pulizia ...)`], fill: paper)
  #node(2.8cm, 4.25cm, 5.2cm, 0.8cm, [primitiva o forma che fallisce], fill: warm.lighten(85%))
  #carrow((5.8cm, 4.25cm), (5.8cm, 3.0cm), colour: warm)
  #carrow((5.8cm, 3.0cm), (5.8cm, 1.75cm), colour: warm)
  #carrow((5.8cm, 1.75cm), (5.8cm, 0.5cm), colour: warm)

  #note(6.3cm, 0.25cm)[ferma soltanto `Throw` con il proprio tag;\ ogni altro errore prosegue verso l'alto]
  #note(6.3cm, 1.5cm)[ferma gli errori la cui condizione corrisponde a un gestore;\ lascia passare `Throw` intatto]
  #note(6.3cm, 2.75cm)[esegue #emph[tutte] le forme di pulizia (dentro `with_unwind`, con una riserva\ se il carburante finisce), poi lascia proseguire l'errore del corpo]
  #note(6.3cm, 4.0cm)[restituisce `Err(...)`, che risale con `?` frame dopo frame]
]

Un errore che nessuno ferma arriva a chi ha chiamato `eval` per primo: nel
caso dell'editor, `run_command_form`, che lo mostra nell'area dei messaggi
insieme al backtrace.

== `catch` e `throw`

`throw` è una primitiva che restituisce `Err(Throw { tag, value })`. `catch`
valuta il tag, annota la profondità della pila delle chiamate, poi valuta le
forme del corpo una a una #emph[dentro il proprio frame Rust]:

#estratto("eval.rs")[
```rust
let tag = eval(&args[0], env.clone(), ctx)?;
let depth_before = ctx.call_frame_depth();
let mut result = LispExp::nil();
for form in &args[1..] {
    match eval(form, env.clone(), ctx) {
        Ok(value) => result = value,
        Err(EvalError::Throw { tag: thrown, value }) => {
            if thrown == tag {                          // PartialEq: equal
                ctx.truncate_call_frames(depth_before);
                return Ok(EvalStep::Done(value));
            }
            return Err(EvalError::Throw { tag: thrown, value });   // non è il mio
        }
        Err(err) => return Err(err),
    }
}
Ok(EvalStep::Done(result))
```
]

Le forme non possono essere restituite al trampolino come `TailCall`: il
trampolino le valuterebbe #emph[fuori] dal frame di `catch`, e il `throw`
passerebbe oltre. Il tag si confronta con `PartialEq`, cioè strutturalmente:
due stringhe uguali sono lo stesso tag. Un `throw` senza `catch` corrispondente
arriva in cima come errore.

== `condition-case`

#estratto("eval.rs")[
```rust
let depth_before = ctx.call_frame_depth();
let err = match eval(&args[1], env.clone(), ctx) {
    Ok(value) => return Ok(EvalStep::Done(value)),
    Err(throw @ EvalError::Throw { .. }) => return Err(throw),   // non è un errore
    Err(err) => err,
};
let symbol = error_symbol(&err);
for handler in &args[2..] {
    let clause = /* (CONDIZIONE CORPO...) non vuota, o ConditionCaseInvalidHandler */;
    if !condition_matches(&clause[0], &symbol) { continue; }
    ctx.truncate_call_frames(depth_before);
    let handler_env = Env::new_child(&env);
    if let Some(name) = &var {
        let bound = LispExp::cons(symbol.clone(), error_data(&err));
        handler_env.set_variable(name.clone(), bound);
    }
    if clause.len() == 1 { return Ok(EvalStep::Done(LispExp::nil())); }
    for form in &clause[1..clause.len() - 1] { eval(form, handler_env.clone(), ctx)?; }
    return Ok(EvalStep::TailCall(clause[clause.len() - 1].clone(), handler_env));
}
Err(err)    // nessun gestore: l'errore prosegue
```
]

La forma protetta è valutata nel frame di `condition-case`, per lo stesso
motivo di `catch`. Un `Throw` passa intatto: è un trasferimento di controllo,
non un fallimento. Per un errore vero, il nome della condizione viene da
`error_symbol` e i gestori sono provati in ordine. Il primo che corrisponde
riceve un ambiente figlio in cui `VAR` (se non è `nil`) vale
`(SIMBOLO . DATI)`; il suo corpo è valutato come un corpo, con l'ultima forma in
coda, perché a quel punto non c'è più nulla da proteggere.

#ref-table(
  columns: (1.3fr, 1fr, 1fr),
  header: ([`EvalError`], [Condizione (`error_symbol`)], [Dati (`error_data`)]),
  [`Signal { symbol, data }`], [il simbolo stesso], [`data`],
  [`UnboundVariable(n)`], [`unbound-variable`], [`(n)`],
  [`UndefinedFunction(n)`], [`undefined-function`], [`(n)`],
  [`UnvalidFunctionCall`, `UncorrectFunctionDefinition`], [`invalid-function`], [la descrizione dell'errore],
  [`WrongNumberOfArguments`], [`wrong-number-of-arguments`], [`(atteso ricevuto)`],
  [`WrongArgumentType`], [`wrong-type-argument`], [`("Tipo" valore)`],
  [`OutOfFuel`], [`out-of-fuel`], [la descrizione dell'errore],
  [`RuntimeMessage(m)`], [`runtime-error`], [`(m)`],
  [tutte le altre, compreso `YieldNotAllowed`], [`error`], [la descrizione dell'errore],
)

`condition_matches` decide se una condizione copre il simbolo: `t` ed `error`
coprono tutto, un simbolo copre sé stesso, una lista di condizioni copre ciò che
copre uno qualunque dei suoi elementi. Non esistono gerarchie di condizioni
(`define-error`): un gestore `error` intercetta anche i segnali con un simbolo
inventato.

```lisp
(condition-case e (car 5) (wrong-type-argument e))
;; => (wrong-type-argument "List" 5)
(condition-case nil (signal 'mio-errore '(1 2)) ((foo mio-errore) 'preso))
;; => preso
```

Intercettare `out-of-fuel` non serve a recuperare: quando l'errore arriva al
gestore il carburante del thread è a zero, e il primo passo del gestore fallisce
di nuovo con `OutOfFuel`. Il carburante si ricarica solo all'apertura del
prossimo scope esterno (@carburante).

== `unwind-protect`

#estratto("eval.rs")[
```rust
let body_result = eval(&args[0], env.clone(), ctx);
let depth_after_body = ctx.call_frame_depth();
let run_cleanups = || {
    let mut cleanup_error = None;
    for cleanup in &args[1..] {
        if let Err(err) = eval(cleanup, env.clone(), ctx) {
            if cleanup_error.is_none() { cleanup_error = Some(err); }   // tiene il primo
        }
    }
    cleanup_error
};
let cleanup_error = if args.len() > 1 {
    ctx.with_unwind(run_cleanups)               // riserva per le pulizie
} else {
    run_cleanups()
};
ctx.truncate_call_frames(depth_after_body);
match (body_result, cleanup_error) {
    (Err(body), Some(cleanup)) => { ctx.log_diagnostic(/* anche la pulizia */); Err(body) }
    (Err(body), None)          => Err(body),
    (Ok(_), Some(cleanup))     => Err(cleanup),
    (Ok(value), None)          => Ok(EvalStep::Done(value)),
}
```
]

Le pulizie girano #emph[tutte], anche se una di esse fallisce, e anche quando il
corpo è uscito con un `throw` o con `OutOfFuel`. La tabella riassume l'esito:

#ref-table(
  columns: (1fr, 1fr, 1.4fr),
  header: ([Corpo], [Pulizie], [Risultato]),
  [valore], [tutte riuscite], [il valore del corpo],
  [valore], [una fallita], [l'errore della prima pulizia fallita],
  [errore o `throw`], [tutte riuscite], [l'errore del corpo, che prosegue],
  [errore o `throw`], [una fallita], [l'errore del corpo; quello della pulizia va nella diagnostica],
)

Le pulizie girano dentro `ctx.with_unwind`, chiamato solo se ce ne sono e
dopo ogni corpo, anche riuscito. L'editor lo implementa con
`FuelMeter::with_unwind(100_000, ...)`: le pulizie spendono prima il carburante
ordinario rimasto; quando finisce passano a una riserva di al più 100 000
unità, così un corpo uscito per `OutOfFuel` può ancora eseguire le sue pulizie.
La riserva è una sola per le pulizie annidate, che non la ricaricano, e si
rinnova soltanto al prossimo scope esterno o `arm_thread()`; alla fine il
residuo ordinario torna quello di prima, così la riserva non passa alla
valutazione normale #rapporto("INT-1").

== `signal`, `eval-string-safe` e gli errori dell'host

`signal` è una primitiva che restituisce `Err(Signal { symbol, data })`: è il
modo con cui il codice Lisp, e le primitive dell'host, sollevano un errore con
un nome proprio. Una primitiva dell'editor che vuole un errore intercettabile
come `invalid-regexp` restituisce proprio questa variante.

`eval-string-safe` è una barriera: legge e valuta la prima espressione della
stringa, ripulisce la pila delle chiamate e restituisce sempre una lista,
`(t VALORE)` o `(nil "descrizione dell'errore")`. Un errore del lettore diventa
un `RuntimeMessage` con la descrizione del `ParserError`. È ciò che usa `M-:`
nell'editor.

// ===========================================================================
= Fiber e `yield` <fiber>
// ===========================================================================

Una fiber è un programma che può fermarsi a metà, consegnare un valore a chi
l'ha avviato e ripartire più tardi dallo stesso punto, con variabili e cicli
come li aveva lasciati. È il meccanismo su cui l'editor costruisce i lavori di
sfondo: un worker è una fiber che lo scheduler riprende un turno alla volta.

```lisp
(setq f (fiber (let ((i 0))
                 (while (< i 2)
                   (setq i (+ i 1))
                   (yield i))
                 'fine)))
(resume f)   ; => 1
(resume f)   ; => 2
(resume f)   ; => fine   e ora (fiber-done-p f) è t
(resume f)   ; => nil
```

== Il problema: lo stack di Rust non si può conservare

Il valutatore è una funzione Rust ricorsiva: mentre valuta il `yield` dentro il
`while` dentro il `let`, il punto in cui il programma si trova #emph[è] lo stack
di Rust, con un frame per ciascuna di quelle forme. Per consegnare il valore a
chi ha chiamato `resume` bisogna tornare a quel chiamante, cioè srotolare lo
stack, e srotolarlo lo distrugge.

La soluzione è che, durante lo srotolamento, ogni blocco attraversato scriva
#emph[che cosa gli resta da fare] in una struttura dati, un `Frame`. Alla
ripresa non si ricostruisce lo stack: si esegue quella descrizione. Questo
funziona solo nei punti in cui «ciò che resta da fare» è descrivibile
semplicemente, e il meccanismo dei permessi serve a garantire che un `yield`
avvenga solo lì.

== La rappresentazione

#estratto("types.rs")[
```rust
pub enum Frame<T: LispContext> {
    // il resto di un corpo: le forme da FROM in poi, nell'ambiente ENV
    Body  { forms: Vec<LispExp<T>>, from: usize, env: Arc<Env<T>> },
    // il resto di un'iterazione di un while, poi il ciclo stesso
    While { condition: LispExp<T>, forms: Vec<LispExp<T>>, from: usize, env: Arc<Env<T>> },
}
pub struct FiberState<T: LispContext> {
    pub pending: Vec<Frame<T>>,   // il blocco più interno per primo
    pub is_done: bool,
}
pub struct SharedFiber<T: LispContext>(pub Arc<RwLock<FiberState<T>>>);
```
]

Una fiber appena creata da `(fiber CORPO...)` è una pila con un solo
`Frame::Body` che contiene tutto il corpo, da `from = 0`, in un ambiente figlio
di quello in cui la fiber è stata creata: non esiste un percorso separato per
«la prima esecuzione», che è semplicemente una ripresa da prima della prima
forma. `(fiber)` senza corpo nasce già finita.

== Dove si può sospendere

Un'istruzione di un corpo e un'istruzione del corpo di un `while` sono i soli
punti in cui si sa descrivere il seguito: le istruzioni successive, e nel caso
del `while` il ciclo stesso. Il permesso di sospendersi è una variabile del
thread, `YIELD_PERMITTED`:

- lo #emph[concede] `run_statements`, prima di ogni istruzione, se il blocco
  stesso lo aveva; lo concede in ogni caso quando esegue un frame durante una
  ripresa;
- lo #emph[consuma] `eval_step` all'inizio di ogni passo, così qualunque
  valutazione annidata parte senza;
- lo #emph[restituisce] `eval_step` quando il passo finisce con una chiamata in
  coda, perché la forma che continua è la stessa istruzione.

Il `yield` controlla il permesso #emph[prima] di valutare il proprio argomento:

#estratto("eval.rs")[
```rust
"yield" => {
    if !permitted { return Err(EvalError::YieldNotAllowed); }
    let value = match args.first() {
        Some(form) => eval(form, env, ctx)?,   // un argomento: niente permesso
        None => LispExp::nil(),
    };
    Err(EvalError::Yielded { value, frames: Vec::new() })
}
```
]

Ne discende la tabella delle posizioni, verificata eseguendo l'interprete:

#ref-table(
  columns: (1fr, 1fr),
  header: ([Posizione del `yield`], [Esito]),
  [istruzione di `progn`, `let`, `let*`, `when`, `unless`, `cond`, corpo di funzione chiamata per nome], [sospende],
  [istruzione del corpo di `while` (quando il `while` stesso è in una posizione permessa)], [sospende],
  [ramo di `if`, ultima forma di `and`/`or`, espansione di una macro (chiamate in coda)], [sospende],
  [argomento di una chiamata, condizione, valore di un `let`], [`YieldNotAllowed`],
  [`dolist`, `dotimes`, `prog1`, `prog2`], [`YieldNotAllowed`],
  [`catch`, `unwind-protect`, `condition-case`], [`YieldNotAllowed`. Un gestore `error` di `condition-case` non lo intercetta: l'errore attraversa la forma protetta e arriva a chi ha chiamato `resume`],
  [chiusura chiamata con `funcall`, `mapc`, `mapcar`, `sort` (`call_callable`)], [`YieldNotAllowed`],
  [fuori da una fiber], [`YieldNotAllowed`],
)

== Lo srotolamento: chi scrive i frame

`run_statements` è il cuore del meccanismo: valuta le istruzioni e, se una di
esse restituisce `Yielded`, aggiunge alla lista dei frame la descrizione del
proprio seguito e lascia proseguire l'errore.

#estratto("eval.rs")[
```rust
fn run_statements<T, F>(forms: &[LispExp<T>], from: usize, env: &Arc<Env<T>>, ctx: &T,
                        permitted: bool, carried: LispExp<T>, frame_at: F)
    -> Result<LispExp<T>, EvalError<T>>
where F: Fn(usize) -> Frame<T>
{
    let mut last = carried;
    for (index, form) in forms.iter().enumerate().skip(from) {
        if permitted { grant_yield_permission(); }
        match eval(form, env.clone(), ctx) {
            Ok(value) => last = value,
            Err(EvalError::Yielded { value, mut frames }) => {
                frames.push(frame_at(index + 1));        // riprendi dalla successiva
                return Err(EvalError::Yielded { value, frames });
            }
            Err(other) => return Err(other),
        }
    }
    Ok(last)
}
```
]

Poiché ogni blocco aggiunge il proprio frame #emph[dopo] quelli dei blocchi più
interni, la lista finisce ordinata dal più interno al più esterno. Il frame
punta all'istruzione #emph[successiva] (`index + 1`): quella che ha fatto
`yield` è considerata finita, e il suo valore è il valore del `yield`.

#canvas(height: 6.4cm)[
  #group(0.1cm, 0.2cm, 7.4cm, 6.0cm, [srotolamento al primo `yield`])
  #node(3.8cm, 0.85cm, 6.8cm, 0.75cm, [`(yield i)` → `Err(Yielded { 1, [] })`], fill: warm.lighten(85%))
  #carrow((3.8cm, 1.25cm), (3.8cm, 1.8cm))
  #node(3.8cm, 2.25cm, 6.8cm, 0.85cm, [`run_statements` del `while` aggiunge\ `While { from: 2 }`])
  #carrow((3.8cm, 2.7cm), (3.8cm, 3.25cm))
  #node(3.8cm, 3.7cm, 6.8cm, 0.85cm, [il corpo del `let` aggiunge\ `Body { [while, 'fine], 1, E1 }`])
  #carrow((3.8cm, 4.15cm), (3.8cm, 4.7cm))
  #node(3.8cm, 5.2cm, 6.8cm, 0.85cm, [la fiber aggiunge `Body { [let], 1, E0 }`;\ `resume` salva la lista, restituisce 1], fill: paper)

  #group(8.6cm, 0.2cm, 7.5cm, 6.0cm, [ripresa: il `resume` successivo])
  #node(12.35cm, 0.85cm, 6.9cm, 0.75cm, [`resume_frames(pending)`], fill: paper)
  #carrow((12.35cm, 1.25cm), (12.35cm, 1.8cm))
  #node(12.35cm, 2.6cm, 6.9cm, 1.4cm, [esegue ogni frame, dal più interno:\ `Body` → il resto del corpo da `from`\ `While` → il resto dell'iterazione, poi il ciclo])
  #carrow((12.35cm, 3.3cm), (12.35cm, 3.85cm))
  #node(12.35cm, 4.6cm, 6.9cm, 1.3cm, [nuovo `yield`: i frame esterni non ancora\ raggiunti si accodano al nuovo elenco;\ pila esaurita senza errori: `is_done = true`])
]

== La ripresa: `resume` e `resume_frames`

#estratto("base/fibers.rs")[
```rust
let frames = {
    let mut fiber = shared_fiber.0.write()?;
    if fiber.is_done { return Ok(LispExp::nil()); }
    std::mem::take(&mut fiber.pending)       // la pila esce dalla fiber...
};                                           // ...e il lock è rilasciato qui
if frames.is_empty() { /* is_done = true */ return Ok(LispExp::nil()); }
let outcome = resume_frames(frames, ctx);    // gira senza lock
let mut fiber = shared_fiber.0.write()?;
match outcome {
    Err(EvalError::Yielded { value, frames }) => { fiber.pending = frames; Ok(value) }
    Ok(value) => { fiber.is_done = true; Ok(value) }
    Err(other) => { fiber.is_done = true; fiber.pending.clear(); Err(other) }
}
```
]

`resume` toglie la pila dalla fiber e rilascia il lock prima di eseguirla: il
codice della fiber può quindi chiedere `fiber-done-p` di sé stessa senza
stallo. Un secondo `resume` che arriva mentre la fiber gira trova una pila
vuota e la segna come finita #rapporto("INT-9"). Un errore dentro una fiber la
termina: il punto di ripresa è andato perduto con lo srotolamento, e riprendere
vorrebbe dire ricominciare da un punto già superato.

#estratto("eval.rs")[
```rust
pub fn resume_frames<T>(frames: Vec<Frame<T>>, ctx: &T) -> Result<LispExp<T>, EvalError<T>> {
    let mut last = LispExp::nil();
    let mut outer = frames.into_iter();
    while let Some(frame) = outer.next() {
        let finished = match frame {
            Frame::Body { forms, from, env } =>
                run_statements(&forms, from, &env, ctx, true, last.clone(), /* … */),
            Frame::While { condition, forms, from, env } =>
                run_while(&condition, &forms, from, &env, ctx, last.clone()),
        };
        match finished {
            Ok(value) => last = value,
            Err(EvalError::Yielded { value, mut frames }) => {
                frames.extend(outer);          // i frame esterni non ancora raggiunti
                return Err(EvalError::Yielded { value, frames });
            }
            Err(other) => return Err(other),
        }
    }
    Ok(last)
}
```
]

Due dettagli rendono la ripresa equivalente all'esecuzione senza interruzioni:

- il valore di un blocco che non ha più istruzioni da eseguire è il valore
  prodotto dai blocchi al suo interno: per questo ogni frame riceve `last` come
  valore #emph[portato] (`carried`). Senza, `(fiber (progn (yield 1) 7))`
  risponderebbe `nil` alla seconda ripresa invece di `7`;
- se la ripresa di un blocco si sospende di nuovo, i frame esterni non ancora
  eseguiti vengono accodati alla nuova lista: sono ancora la strada per tornare
  indietro.

== L'esempio, frame per frame

La tabella segue la fiber dell'inizio del capitolo. E0 è l'ambiente della fiber,
E1 quello del `let`.

#ref-table(
  columns: (1.7cm, 1.5cm, 1fr),
  header: ([`resume`], [Valore], [`pending` dopo la chiamata]),
  [1º], [`1`], [`While { from: 2 }` · `Body { [while, 'fine], from: 1, E1 }` · `Body { [let], from: 1, E0 }`],
  [2º], [`2`], [Il `While` finisce l'iterazione (niente dopo il `yield`), rivaluta la condizione, rientra e si sospende di nuovo: `While { from: 2 }` più i due `Body` accodati, invariati.],
  [3º], [`fine`], [Il `While` trova la condizione falsa; il primo `Body` esegue `'fine` dall'indice 1; il secondo non ha più nulla e restituisce il valore portato, `fine`. Pila vuota: `is_done = true`.],
  [4º], [`nil`], [La fiber è finita: `resume` restituisce `nil` senza eseguire nulla.],
)

`fiber-done-p` è l'unico modo affidabile di distinguere una fiber finita da una
che ha fatto `yield` di `nil`.

// ===========================================================================
= Il carburante <carburante>
// ===========================================================================

Il carburante protegge dai cicli infiniti. Mentre un comando gira, l'editor non
legge la tastiera, quindi un `(while t ...)` scritto per sbaglio non potrebbe
essere interrotto: il carburante lo ferma dopo un numero stabilito di passi con
l'errore `OutOfFuel`. L'interprete fornisce il #emph[meccanismo] in `fuel.rs`;
quanto carburante dare e quando ricaricarlo è #emph[politica] dell'host.

== Il contatore e il budget

#canvas(height: 4.8cm)[
  #group(0.2cm, 0.3cm, 6.7cm, 4.2cm, [per processo])
  #node(3.55cm, 1.3cm, 6.0cm, 0.9cm, [`FuelMeter { budget: AtomicU32 }`\ il budget configurato, condiviso])
  #node(3.55cm, 3.2cm, 6.0cm, 1.1cm, [`begin()` → `FuelScope` (RAII)\ `grant(n)` · `arm_thread()` · `consume(n)`], fill: paper)

  #group(9.3cm, 0.3cm, 6.7cm, 4.2cm, [per thread (thread-local)])
  #node(12.65cm, 1.3cm, 6.0cm, 0.9cm, [`FUEL: Cell<u32>`\ quanto resta allo scope corrente])
  #node(12.65cm, 3.2cm, 6.0cm, 0.9cm, [`DEPTH: Cell<u32>`\ quanti `begin()` sono aperti])
  #carrow((6.55cm, 2.95cm), (9.65cm, 1.5cm))
  #note(7.0cm, 1.65cm)[`consume`: −n]
  #carrow((6.55cm, 3.35cm), (9.65cm, 3.35cm))
  #note(7.35cm, 3.45cm)[`begin`: +1]
  #note(9.7cm, 2.05cm)[`begin` a profondità 0 ricarica `FUEL` dal budget]
]

Il budget configurato è uno solo per processo, in un `AtomicU32` dentro il
`FuelMeter`. Il #emph[residuo] è invece una variabile per thread, per due
motivi: nessuna sincronizzazione sul percorso caldo (lo si tocca a ogni passo),
e un thread creato da `spawn` non può spendere il budget del thread che lo ha
creato, né vederselo ricaricare sotto i piedi.

== Le operazioni

#ref-table(
  columns: (3.4cm, 1fr),
  header: ([Operazione], [Effetto]),
  [`consume(n)`], [Toglie `n` dal residuo; se non basta restituisce `Exhausted`, che l'host converte in `EvalError::OutOfFuel`. Il residuo non scende mai sotto zero.],
  [`begin()` → `FuelScope`], [Apre uno scope: se `DEPTH` passa da 0 a 1 ricarica il residuo dal budget, altrimenti aumenta solo `DEPTH`. La guardia restituita chiude lo scope quando viene distrutta, anche in caso di `?` o di ritorno anticipato.],
  [`grant(n)`], [Alza il residuo ad #emph[almeno] `n`, senza abbassarlo mai, senza aprire uno scope né cambiare il budget.],
  [`with_unwind(r, f)`], [Esegue le pulizie `f` di `unwind-protect`: prima con il residuo ordinario, poi, se finisce, con una riserva di al più `r` unità, condivisa dalle pulizie annidate fino al prossimo scope esterno. All'uscita il residuo ordinario torna quello di prima: la riserva non ne entra a far parte.],
  [`set_budget(n)`], [Cambia il budget dei prossimi scope e sostituisce il residuo del thread, alzandolo o abbassandolo.],
  [`arm_thread()`], [Carica il budget nel residuo di un thread appena creato, che non ha uno scope in cui annidarsi.],
  [`set_remaining(n)`], [Fissa il residuo esattamente a `n`, alzandolo o abbassandolo: serve ai turni brevi dei worker dell'editor, ciascuno con la propria piccola quota.],
  [`measure(meter, f)`], [Esegue `f` con un residuo di `u32::MAX` unità, grande ma finito, e riporta quante ne ha spese, riserva delle pulizie compresa; poi ripristina i contatori, anche se `f` va in panic, e il budget non cambia. È un numero esatto e riproducibile su ogni macchina, adatto a fissare regressioni nei test.],
)

Un thread che non apre mai uno scope parte comunque da `DEFAULT_FUEL`
(10 000 000 di passi, circa un secondo in release): è limitato anche senza la
collaborazione dell'host. Il numero è una protezione contro le fughe, non una
quota: il lavoro normale ne usa una frazione minima.

== Dove si paga

#ref-table(
  columns: (1fr, 1fr),
  header: ([Chi addebita], [Quanto]),
  [`eval_step_permitted`], [un'unità all'ingresso di ogni passo, prima di sapere che cosa farà],
  [`dolist`, `dotimes`], [un'unità per iterazione, anche con il corpo vuoto],
  [primitive di base che scorrono liste], [un'unità per cella, pagata quando la cella viene raggiunta: `expect_list` (e quindi `mapcar` e le altre che copiano la lista), `length`, `nth`, `elt`, `last`, `nthcdr`, `memq`, `assq` camminano sulle celle e si fermano in tempo su una lista enorme],
  [`equal`, e il confronto dentro `member`, `assoc` e le primitive sulle liste], [un'unità per coppia di nodi confrontati, pagata durante il confronto: due atomi costano 1, due liste uguali di mille numeri 2001 (celle, elementi e il `nil` finale); il confronto si ferma alla prima differenza. Una cella di `member` o `assoc` costa quindi almeno un'unità],
  [`add-to-list`, `append-to-list`, `remove-from-list`], [un'unità per cella e i nodi di ogni confronto, tutte pagate prima di cambiare la variabile: un budget che finisce la lascia com'era],
  [primitive sulle stringhe], [un'unità per byte delle stringhe ricevute, prima del lavoro: `concat`, `string-join` (anche i separatori), `substring`, `string=`, `string<`, `string-diff`, `upcase`, `downcase`, le tre `string-trim`, `split-string`, `string-to-number`, `intern`, `symbol-name`. le ricerche e i confronti letterali; `make-string`, `format` e `string-replace`, che possono produrre molto più di quanto ricevono, pagano i byte del risultato: `make-string` e `string-replace` prima di allocare],
  [mappe, vettori, JSON, `read` e `prin1-to-string`], [in proporzione agli elementi o alla lunghezza del testo],
  [il codice nativo di un kernel], [un'unità ogni 16 giri o chiamate, e la memoria che prende (@kernel)],
  [primitive dell'editor], [alcune addebitano ciò che scorrono (testo, percorsi, candidati di completamento)],
)

Ciò che gira in Rust senza passare da questi punti non paga: per esempio la
stampa di `lisp_display` dentro `format`, pagata solo per i byte che produce,
e `number-to-string`, il cui risultato è breve.

Qualche conto, per farsi un'idea delle unità: `(+ 1 (* 2 3))` costa 5 unità
(la forma esterna, `1`, la forma interna, `2`, `3`); un giro di
`(while (< i n) (setq i (+ i 1)))` ne costa 7 (la condizione e i suoi due
argomenti, il `setq`, il `+` e i suoi due argomenti), quindi il budget
predefinito basta per circa un milione e mezzo di giri.

== Il residuo durante un comando

La figura segue il residuo durante un comando dell'editor che ne valuta un
altro al proprio interno (per esempio `eval-file` dentro un comando).

#canvas(height: 3.0cm)[
  #segment((0.4cm, 2.4cm), (15.8cm, 2.4cm), colour: dim)
  #note(15.0cm, 2.5cm)[tempo]
  #node(2.0cm, 0.5cm, 3.0cm, 0.6cm, [`begin()` · `DEPTH 0→1`])
  #note(0.8cm, 1.0cm)[`FUEL ← budget`]
  #node(6.6cm, 0.5cm, 3.0cm, 0.6cm, [`begin()` · `DEPTH 1→2`])
  #note(5.4cm, 1.0cm)[nessuna ricarica]
  #node(11.0cm, 0.5cm, 3.0cm, 0.6cm, [`drop` · `DEPTH 2→1`])
  #node(14.6cm, 0.5cm, 2.4cm, 0.6cm, [`drop` · `1→0`])
  #segment((0.6cm, 1.7cm), (15.6cm, 2.25cm), colour: accent)
  #note(6.0cm, 1.55cm, colour: accent)[il residuo scende soltanto]
]

Ricaricare solo al passaggio da 0 a 1 è ciò che impedisce a un programma di
procurarsi un budget nuovo rientrando nel valutatore a metà di un comando.

// ===========================================================================
= Thread e stato condiviso <thread>
// ===========================================================================

`(spawn (lambda () ...))` avvia un thread del sistema operativo che valuta le
forme del corpo della chiusura.

#estratto("eval.rs")[
```rust
let target_closure = eval(&args[0], env.clone(), ctx)?;
if let LispExp::Lambda(lambda_data) = target_closure {
    let lambda_clone = lambda_data.clone();
    let mut thread_ctx = ctx.clone();
    std::thread::spawn(move || {
        thread_ctx.begin_thread_evaluation();            // arma il carburante
        let thread_frame = Env::new_child(&lambda_clone.env);
        for exp in &lambda_clone.body {
            if let Err(err) = eval(exp, thread_frame.clone(), &mut thread_ctx) {
                thread_ctx.log_diagnostic(&format!("[LISP thread] {err:?}"));
                break;                                   // nessuno a cui restituirlo
            }
        }
    });
    Ok(EvalStep::Done(LispExp::form(vec![])))           // subito, una lista vuota
}
```
]

Il nuovo thread riceve un #emph[clone] del contesto e un ambiente figlio di
quello della chiusura. I parametri della lambda non vengono legati: il corpo
vede soltanto ciò che la chiusura ha catturato. Il primo errore interrompe il
thread e finisce nella diagnostica, perché non c'è nessuno a cui restituirlo.
`spawn` restituisce subito il `nil` canonico: `(eq h nil)`, `(equal h nil)` e
`(null h)` valgono tutti `t`. Un thread che il sistema non riesce a creare è un
errore della chiamata, non un panic dell'host. Non c'è ancora un modo di
attendere il thread o di leggerne il risultato #rapporto("RISP-28").

#canvas(height: 4.3cm)[
  #group(0.1cm, 0.3cm, 7.1cm, 3.1cm, [thread che chiama `spawn`])
  #node(3.65cm, 1.2cm, 6.4cm, 0.8cm, [`(spawn (lambda () ...))` → `()` subito])
  #node(3.65cm, 2.5cm, 6.4cm, 0.8cm, [prosegue con il proprio `FUEL`, `DEPTH`, permesso])
  #group(9.0cm, 0.3cm, 7.1cm, 3.1cm, [thread nuovo])
  #node(12.55cm, 1.2cm, 6.4cm, 0.8cm, [`begin_thread_evaluation()` → `arm_thread()`])
  #node(12.55cm, 2.5cm, 6.4cm, 0.8cm, [valuta il corpo in `new_child(&lambda.env)`])
  #carrow((6.85cm, 1.2cm), (9.35cm, 1.2cm))
  #note(7.45cm, 0.75cm)[clone di `ctx`]
  #note(0.2cm, 3.6cm)[condiviso tra i due thread: gli ambienti (ogni tabella ha il suo `RwLock`), gli atomi, le fiber, l'obarray.\ Separato: carburante, profondità degli scope, permesso di `yield`.]
]

#ref-table(
  columns: (1fr, 1fr),
  header: ([Stato per thread], [Perché è separato]),
  [`FUEL`, `DEPTH`], [un budget appartiene a una sola linea di esecuzione],
  [`YIELD_PERMITTED`], [il permesso di un'istruzione su un thread non deve autorizzare un argomento su un altro],
  [lato editor: dati di `string-match`, cache delle espressioni regolari, contrassegno dei comandi per l'annullamento], [ognuno descrive ciò che sta facendo #emph[quel] thread],
)

Gli atomi (`make-atom`, `deref`, `reset`, `compare-and-set`, `swap`) sono il
modo previsto di scambiare valori mutabili tra thread: `deref` prende il lock
di lettura, `reset` quello di scrittura. `deref` seguito da `reset` non è
atomico: otto thread che incrementano lo stesso atomo cinquecento volte così
arrivano a un totale fra 900 e 3000 invece di 4000. Per «leggi, calcola,
scrivi» ci sono due primitive #rapporto("RISP-30"):

- `(compare-and-set A VECCHIO NUOVO)` sostituisce il valore solo se è ancora
  `eq` a `VECCHIO`, sotto il lock di scrittura, e restituisce `t` o `nil`.
  Nessun codice Lisp gira sotto il lock. Il confronto è `eq`: numeri e simboli
  per valore, il resto per identità; un valore cambiato e poi tornato uguale
  (1, poi 2, poi di nuovo 1) conta come invariato (il problema ABA);
- `(swap A F ARGOMENTI...)` legge il valore, chiama `(F VALORE ARGOMENTI...)`
  #emph[fuori] dal lock e prova a scrivere il risultato con lo stesso
  confronto; se un altro thread ha cambiato l'atomo nel frattempo, ricomincia
  dal valore nuovo. `F` può quindi leggere l'atomo, ma può essere chiamata più
  volte e non dovrebbe avere effetti collaterali. Ogni tentativo costa
  un'unità di fuel.

Tutte e tre le scritture liberano il valore sostituito dopo aver lasciato il
lock. Due thread che fanno `setq` sulla stessa variabile globale
non si danneggiano (ogni tabella ha il suo lock), ma non hanno alcuna garanzia
d'ordine.

// ===========================================================================
= Il contratto con l'host <contratto>
// ===========================================================================

== Il trait `LispContext`

```rust
pub trait LispContext: Clone + PartialEq + Debug + Send + Sync + 'static {
    fn consume_fuel(&self, amount: u32) -> Result<(), EvalError<Self>> { Ok(()) }
    fn cache_macro_expansions(&self) -> bool { false }
    fn prepares_closures(&self) -> bool { true }
    fn log_diagnostic(&self, msg: &str) {}
    fn load_kernel(&self, root: &Env<Self>, key: &str) -> Option<Vec<u8>> { None }
    fn save_kernel(&self, root: &Env<Self>, key: &str, bytes: &[u8]) {}
    fn with_unwind<R>(&self, cleanup: impl FnOnce() -> R) -> R { cleanup() }
    fn begin_thread_evaluation(&self) {}
    fn eval_stack_budget(&self) -> usize { /* 512 KiB; 1,5 MiB in debug */ }
    fn read_depth_limit(&self) -> usize { 256 }
    fn push_call_frame(&self, frame: &str) {}
    fn pop_call_frame(&self) {}
    fn call_frame_depth(&self) -> usize { 0 }
    fn truncate_call_frames(&self, depth: usize) {}
    fn source_map(&self) -> Option<Arc<SourceMap>> { None }
    fn note_error_origin(&self, at: &Location) {}
    fn note_call_site(&self, at: &Location) {}   // riservato: oggi non chiamato
}
```

Ogni metodo ha un'implementazione predefinita, vuota o col valore indicato,
così un host che non misura, non registra e non tiene backtrace non paga nulla: i test dell'interprete usano
`T = ()`. Il contesto è passato per riferimento a ogni `eval` e a ogni
primitiva, ed è clonato soltanto da `spawn`; i vincoli `Send + Sync + 'static`
esistono proprio per `spawn`.

#ref-table(
  columns: (4.9cm, 1fr, 1fr),
  header: ([Metodo], [Quando lo chiama l'interprete], [Che cosa fa l'editor]),
  [`consume_fuel(n)`], [a ogni passo (`n = 1`) e dalle primitive che scorrono liste], [scala il `FuelMeter` del compartimento `Runtime`; `OutOfFuel` se non basta],
  [`cache_macro_expansions`], [a ogni chiamata di macro (@chiamate)], [risponde `true`: ogni punto di chiamata espande una volta],
  [`prepares_closures`], [a ogni chiamata di una chiusura, e a ogni ciclo fuori da quelle preparate (@preparate)], [il valore predefinito, `true`],
  [`log_diagnostic`], [errori nei thread di `spawn`, pulizie fallite, avvisi delle primitive], [scrive nel registro dell'editor (e nel file, se è attivo)],
  [`load_kernel`, `save_kernel`], [alla prima chiamata di un kernel, con la feature `native-kernels`: prima di compilarlo, e dopo (@kernel-salvati)], [un file per chiave, in una cartella dove può scrivere solo l'utente],
  [`with_unwind(pulizie)`], [attorno alle pulizie di `unwind-protect`, se ce ne sono], [`FuelMeter::with_unwind(100 000, pulizie)`],
  [`eval_stack_budget`], [al passo più esterno di ogni thread; `spawn` dà al thread nuovo uno stack di budget + 2 MiB], [il valore predefinito],
  [`begin_thread_evaluation`], [all'inizio di uno `spawn`], [`arm_thread()`],
  [`read_depth_limit`], [`read`, `eval-string` ed `eval-string-safe` costruiscono il lettore con il limite, tramite `Parser::with_max_depth`; `prin1-to-string` e `readablep` rifiutano i valori più profondi, così ciò che scrivono si rilegge], [il valore predefinito, 256; il caricatore dei file costruisce il proprio `Parser` e ha lo stesso limite],
  [`push_call_frame`, `pop_call_frame`], [all'ingresso e all'uscita di una chiamata (@backtrace)], [una `Vec<String>` nel compartimento `Runtime`],
  [`call_frame_depth`, `truncate_call_frames`], [`catch`, `condition-case`, `unwind-protect`, `eval-string-safe`], [legge e accorcia la stessa `Vec`],
)

#canvas(height: 4.3cm)[
  #node(1.8cm, 2.1cm, 3.4cm, 4.0cm, [*valutatore*\ `eval.rs`], fill: paper)
  #node(14.4cm, 2.1cm, 3.4cm, 4.0cm, [*host*\ `T: LispContext`\ (`EditorState`\ nell'editor)], fill: accent.lighten(85%))
  #carrow((3.5cm, 0.55cm), (12.7cm, 0.55cm), label: [`consume_fuel(1)` a ogni passo], dy: -7pt)
  #carrow((3.5cm, 1.25cm), (12.7cm, 1.25cm), label: [`push_call_frame` / `pop_call_frame` a ogni chiamata], dy: -7pt)
  #carrow((3.5cm, 1.95cm), (12.7cm, 1.95cm), label: [`with_unwind` attorno alle pulizie di `unwind-protect`], dy: -7pt)
  #carrow((3.5cm, 2.65cm), (12.7cm, 2.65cm), label: [`begin_thread_evaluation` all'inizio di uno `spawn`], dy: -7pt)
  #carrow((3.5cm, 3.35cm), (12.7cm, 3.35cm), label: [`log_diagnostic` per errori di thread e avvisi], dy: -7pt)
  #carrow((12.7cm, 3.95cm), (3.5cm, 3.95cm), label: [primitive dell'host, registrate nella radice: `fn(&[LispExp], Arc<Env>, &T)`], dy: -7pt, colour: accent)
]

== L'avvio: `bootstrap_vm`

#canvas(height: 2.6cm)[
  #node(2.3cm, 0.8cm, 4.2cm, 0.9cm, [`Env::new_root()`\ con tabella proprietà])
  #node(7.3cm, 0.8cm, 4.2cm, 0.9cm, [`setup_base_env`\ le primitive di base])
  #node(12.6cm, 0.8cm, 5.0cm, 0.9cm, [script di verifica: aritmetica,\ fiber che si ferma e riparte])
  #carrow((4.4cm, 0.8cm), (5.2cm, 0.8cm))
  #carrow((9.4cm, 0.8cm), (10.1cm, 0.8cm))
  #note(0.4cm, 1.65cm)[se lo script non dà i quattro valori attesi, `bootstrap_vm` restituisce un errore: un interprete rotto\ si scopre all'avvio, non al primo tasto. L'host aggiunge poi le proprie primitive alla stessa radice.]
]

Lo script, dentro un `let*`, calcola `(- (+ 5 5) 2)` e fa partire una fiber
`(fiber (yield 100) 200)`, che al primo `resume` deve restituire 100 e al
secondo 200, finendo: una fiber che non si fermasse darebbe 200 subito, una che
non partisse darebbe `nil`. Restituisce la lista dei quattro valori, e il Rust
li confronta con `8`, `100`, `200` e `t` (`fiber-done-p`). Al primo che non
coincide `bootstrap_vm` scrive nella diagnostica quale controllo è fallito, con
il valore ottenuto e quello atteso, e restituisce lo stesso messaggio come
`RuntimeMessage`; anche un errore di lettura dello script diventa un
`RuntimeMessage`. I valori dello script sono locali al `let*` e la fiber di
prova arriva alla fine: l'ambiente restituito non contiene nessun legame della
verifica.

== Cosa l'interprete esporta <esporta>

`lib.rs` è la superficie pubblica del crate `risp`:

#ref-table(
  columns: (auto, 1fr),
  header: ([Area], [Nomi]),
  [valutazione], [`eval`, `resume_frames`, `call_callable`, `bootstrap_vm`, `setup_base_env`],
  [valori e ambienti], [`LispExp`, `Lambda`, `Primitive`, `Native`, `Frame`, `FiberStatus`, `LispPrimitive`, `LispNative`, `Env`, `VARIABLE_DOCUMENTATION`],
  [errori], [`EvalError`, `ParserError`],
  [lettura e stampa], [`Parser`, `form_to_data`, `SourceMap`, `Location`, `write_readable`, `Unreadable`, `lisp_display`],
  [JSON], [`parse_json`, `write_json`, `JsonError`],
  [host], [`LispContext`, `exact_arity`, `some_arguments`],
  [carburante], [`FuelMeter`, `FuelScope`, `DEFAULT_FUEL`, `set_remaining`, `measure`; `measure` non è più riservato ai test: esegue un corpo con un budget di misura e restituisce le unità spese],
  [moduli in C], [nel modulo `module`: `install`, che dà a Lisp `module-load`, `module-unload` e `module-list`; `Module`, per caricarne e scollegarne uno da Rust; `init`, con `Init`, `CEnv` e `INIT_SYMBOL`, per uno collegato all'host; `HEADER` e `MANUAL`, l'intestazione e il manuale, che l'host può dare a chi scrive moduli],
  [documentazione], [`BASE_FUNCTION_INDEX`, il testo del manuale delle primitive di base (`man/risp-base-index.txt`), che l'host può copiare nella propria documentazione],
)

Il resto, compresi `ConsCell`, `SharedAtom`, `SharedHashTable`, `SharedFiber`
e le funzioni di `utils.rs` come `data_to_form`, resta interno al crate. Chi
incorpora Risp dipende da questo crate; l'editor rsedit è uno di questi host.

== I moduli in C <moduli-c>

Un modulo è una libreria dinamica, scritta in C o in C++, le cui funzioni
diventano funzioni Lisp. Questo è un modulo intero:

```c
#include "risp_module.h"

static risp_value add(risp_env *env, size_t count,
                      const risp_value *arguments, void *data)
{
    int64_t a = risp_get_integer(env, arguments[0]);
    int64_t b = risp_get_integer(env, arguments[1]);
    return risp_make_integer(env, a + b);
}

RISP_MODULE(env)
{
    risp_define(env, "my-add", 2, 2, add, "(my-add A B): Return A plus B.");
}
```

Per compilarlo basta l'intestazione. #strong[Non c'è una libreria di Risp a cui
collegarlo]: il modulo esporta una funzione, `risp_module_init`, scritta dalla
macro `RISP_MODULE`, e Risp le consegna una tabella di puntatori a funzione. Le
`risp_...` che il modulo chiama sono funzioni `static inline`
dell'intestazione, che passano dalla tabella. Se vuole essere avvertito quando
viene scollegato, il modulo ne esporta una seconda, `risp_module_close`, con la
macro `RISP_MODULE_CLOSE`.

Come si scrive un modulo lo dice `man/risp-modules.txt`, con esempi interi che i
test compilano ed eseguono; l'host ne ha il testo in `module::MANUAL`. Qui c'è
l'altro lato: come funziona, e perché così.

#canvas(height: 6.7cm)[
  #node(2.15cm, 0.9cm, 4.2cm, 1.0cm, [*valutatore*\ `(module-load "my-add")`], fill: paper)
  #node(7.2cm, 0.9cm, 3.6cm, 1.0cm, [`Module::load`:\ apre la libreria])
  #node(14.7cm, 0.9cm, 3.0cm, 1.0cm, [C:\ `risp_module_init`], fill: paper)
  #carrow((4.25cm, 0.9cm), (5.4cm, 0.9cm))
  #carrow((9.0cm, 0.7cm), (13.2cm, 0.7cm), label: [la tabella], dy: -7pt)
  #carrow((13.2cm, 1.1cm), (9.0cm, 1.1cm), label: [`make_function`, `defalias`], dy: 7pt)
  #node(2.15cm, 3.2cm, 4.2cm, 1.0cm, [*valutatore*\ `(my-add 40 2)`], fill: paper)
  #node(7.2cm, 3.2cm, 3.6cm, 1.4cm, [`LispExp::Native`:\ il modulo c'è ancora?\ arità, thread, profondità])
  #node(14.7cm, 3.2cm, 3.0cm, 1.0cm, [C:\ `add(env, 2, ...)`], fill: paper)
  #carrow((4.25cm, 3.2cm), (5.4cm, 3.2cm))
  #carrow((9.0cm, 3.0cm), (13.2cm, 3.0cm), label: [gli argomenti], dy: -7pt)
  #carrow((13.2cm, 3.4cm), (9.0cm, 3.4cm), label: [`get_integer`, `funcall`...], dy: 7pt)
  #node(2.15cm, 5.6cm, 4.2cm, 1.0cm, [*valutatore*\ `(module-unload "my-add")`], fill: paper)
  #node(7.2cm, 5.6cm, 3.6cm, 1.4cm, [`Module::unload`:\ toglie i nomi, libera i dati,\ poi chiude la libreria])
  #node(14.7cm, 5.6cm, 3.0cm, 1.0cm, [C:\ `risp_module_close`], fill: paper)
  #carrow((4.25cm, 5.6cm), (5.4cm, 5.6cm))
  #carrow((9.0cm, 5.6cm), (13.2cm, 5.6cm), label: [se il modulo l'ha], dy: -7pt)
]

#ref-table(
  columns: (4.1cm, 1fr, 1fr),
  header: ([Regola], [Perché], [Che cosa è stato scartato]),
  [Una tabella, nessuna libreria], [Un modulo si compila allo stesso modo su Linux, macOS e Windows, e non dipende dall'eseguibile che lo carica.], [Le funzioni esportate dall'eseguibile: su Windows vogliono una libreria di importazione per ogni host.],
  [Un `risp_value` vale solo nella chiamata che lo ha dato], [È un numero, non un puntatore a un `LispExp`: C non vede come sono fatti i valori, che possono cambiare, e usarne uno scaduto è un errore Lisp.], [Riferimenti contati da C: un conteggio sbagliato corrompe la memoria.],
  [Poche funzioni nella tabella], [`risp_call(env, "nome", ...)` raggiunge ogni funzione Lisp, dell'interprete e dell'host, senza cambiare l'interfaccia.], [Una funzione C per ogni primitiva.],
  [Un'uscita resta in sospeso finché C non ritorna], [Errori, `throw` e interruzioni attraversano C senza saltarne le pulizie. Le funzioni chiamate dopo non fanno nulla, quindi C può controllare una volta sola.], [`longjmp`, che salta i `Drop` di Rust e ciò che C doveva liberare.],
  [Interi e frazionari separati], [Oggi un numero è un `f64`, e un intero che non ci sta esatto è un errore. Con un tipo intero l'interfaccia resterebbe la stessa.], [Soltanto `double`.],
  [Una funzione gira sul thread che ha caricato il modulo], [Molte librerie C non reggono più thread insieme, e Lisp può chiamare da ognuno. Una funzione che li regge lo dice con `RISP_ANY_THREAD`.], [Un lock per tutti i moduli: un lavoro in sottofondo fermerebbe l'host.],
)

=== Caricare <caricare-moduli>

Risp non conosce i file dell'host, quindi è l'host a scegliere fra tre modi:

#ref-table(
  columns: (auto, 1fr),
  header: ([Funzione], [A che cosa serve]),
  [`module::install`], [Dà a Lisp `module-load`, `module-unload` e `module-list`. Lisp dice il nome di un modulo; una funzione dell'host risponde, ogni volta, con le cartelle in cui può stare. Le tre funzioni non sono primitive di base: dove l'host non le installa, `(fboundp 'module-load)` è `nil`.],
  [`Module::load`], [Carica una libreria dal suo percorso, da Rust. `module-load` passa da qui.],
  [`module::init`], [Avvia un modulo collegato all'host, o in una libreria che l'host ha aperto da sé. Nessuno lo scollega.],
)

Il caricamento riesce tutto o non lascia nulla. `RISP_MODULE` gira in un
ambiente figlio di quello dell'host, e solo dopo `Env::publish` ne sposta i
legami nell'ambiente dell'host, se nessuno dei nomi è già di una funzione o di
una macro. Quando qualcosa va storto non c'è quindi niente da togliere: si
eseguono i finalizzatori delle funzioni già fatte e si chiude la libreria.

=== Scollegare <scollegare-moduli>

Una funzione Lisp può durare più del suo modulo: resta in una variabile, in un
hook, in una chiusura. Ogni funzione di un modulo tiene perciò un `Loaded`, in
comune con le altre, che ha due campi:

- `running` conta le chiamate in corso nella libreria, su tutti i thread.
  `enter` ne aggiunge una; `close` riesce soltanto da zero, e da allora `enter`
  fallisce per sempre;
- `made` ha i dati delle funzioni che esistono ancora, ognuno con il suo
  finalizzatore. Una funzione che nessuno tiene più libera i suoi, il modulo
  scollegato quelli di tutte le altre: ognuno una volta sola.

Chi sta per eseguire codice della libreria passa da `enter`, anche per un
finalizzatore, quindi dopo `close` non ci entra più nessuno. `Module::unload`
fa, in quest'ordine:

+ `close`. Se una funzione è in corso, su qualunque thread, è un errore e il
  modulo resta com'è;
+ `Env::withdraw` toglie dall'ambiente le funzioni fatte da C e quelle, macro
  e alias compresi, che il modulo ha definito in Lisp mentre si caricava. Un
  nome che nel frattempo ha un'altra definizione resta;
+ i finalizzatori, dall'ultima funzione fatta alla prima;
+ `risp_module_close`, se c'è, dentro `with_unwind`: con la riserva di
  carburante delle pulizie;
+ la chiusura della libreria, che da qui può essere ricompilata e ricaricata.

#ref-table(
  columns: (4.1cm, 1fr, 1fr),
  header: ([Scelta], [Perché], [Che cosa è stato scartato]),
  [Con una funzione in corso è un errore], [Chi chiede di scollegare il modulo può essere stato chiamato dal modulo.], [Aspettare, che in quel caso vuol dire per sempre. Rimandare alla fine dell'ultima chiamata: non si sa quando arriva, né a chi dare un errore.],
  [Una funzione ancora in mano a Lisp dà un errore quando è chiamata], [Il modulo se ne va quando lo si chiede.], [Tenere la libreria finché ne esiste una: basta un hook dimenticato, e non si scollega più.],
  [La funzione di chiusura è l'ultima], [Non c'è più nulla che dipenda da ciò che chiude, per esempio una libreria che il modulo adopera.], [Per prima: un finalizzatore userebbe ciò che lei ha già chiuso, e Lisp potrebbe ancora chiamare il modulo.],
  [Se la chiusura fallisce, la libreria resta in memoria], [Potrebbe girarci un thread che non si è fermato. I nomi e i dati sono già andati, l'errore arriva a chi ha scollegato, e la stessa libreria non si ricarica.], [Chiuderla lo stesso: quel thread farebbe cadere il processo. Rimettere il modulo com'era: i suoi dati non ci sono più.],
  [Variabili, proprietà e hook restano], [Solo il modulo sa quali sono suoi: li toglie `RISP_MODULE_CLOSE`, che può chiamare Lisp.], [Annotare ogni scrittura fatta durante una chiamata del modulo.],
)

=== Le misure di sicurezza <sicurezza-moduli>

Un modulo è codice nativo: una volta caricato può tutto ciò che può l'host.
Alcune misure decidono quindi che cosa si carica, le altre impediscono che un
errore del modulo, finché passa da Risp, diventi un errore di Risp.

#ref-table(
  columns: (5.2cm, 1fr),
  header: ([Rischio], [Misura]),
  [Lisp carica una libreria qualunque], [Senza `install` non può caricarne. Con `install` dà un nome, di sole lettere, cifre, `-` e `_`, mai un percorso; le cartelle le dice l'host, che può non dirne nessuna per un nome che non vuole.],
  [Un altro utente sostituisce la libreria], [Su Unix si rifiuta quella che chiunque può scrivere, e quella a cui porta una cartella che chiunque può scrivere, anche più in alto e seguendo i collegamenti: chi scrive una cartella può sostituire quelle che contiene. Più in alto è ammessa una come `/tmp`, dove ognuno sostituisce solo il suo. Il gruppo è ammesso: con `umask 002` è il caso normale. La libreria standard di Rust non dice altrettanto per Windows.],
  [Il sistema trova un'altra libreria], [Il percorso è sempre assoluto, e `install` rifiuta una cartella relativa: quella corrente può essere di chiunque. Su Windows le librerie di cui il modulo ha bisogno si cercano accanto a lui e nelle cartelle del sistema, non in quella corrente.],
  [Manca una funzione, o il modulo è più nuovo], [I nomi si risolvono tutti all'apertura (`RTLD_NOW`), e la misura della tabella si guarda prima di eseguire il modulo: è un errore al caricamento, non la fine del processo più tardi.],
  [Il modulo ridefinisce `car`], [Un nome che è già di una funzione o di una macro è un errore.],
  [Due interpreti nello stesso processo caricano lo stesso modulo], [Avrebbero in comune le sue variabili: il secondo è rifiutato (`OPEN`).],
  [C usa un valore scaduto, di un altro tipo, un testo che non è UTF-8, un `NULL`], [È un errore Lisp.],
  [C conserva la `risp_env`, o la passa a un suo thread], [La chiamata a cui Risp risponde è quella in corso sul thread, che tiene lui (`INNERMOST`); la `risp_env` è uguale per tutte. Dove non ce n'è una, e in un finalizzatore, le funzioni della tabella non fanno nulla, come con un'uscita in sospeso.],
  [Ricorsione senza fine, lavoro lungo, un panico di Rust], [La profondità, il carburante e `catch_unwind` li fanno diventare errori prima che arrivino a C.],
  [Lisp chiama una funzione di un modulo scollegato], [È un errore (@scollegare-moduli).],
)

Resta fuori ciò che C fa da sé: un puntatore sbagliato, una `free` di troppo, un
ciclo che non chiama mai `risp_charge`. Il controllo della firma o
dell'impronta di una libreria tocca all'host, nella funzione che dà a
`install`. Un processo separato per i moduli, l'unica vera barriera, è stato
scartato: ogni chiamata, nei due sensi, diventerebbe uno scambio di messaggi, e
la velocità è una delle ragioni per scrivere in C.

=== L'intestazione è generata

La tabella è dichiarata una volta, dalla macro `api!` di `module/table.rs`, e
quel file è compilato due volte. In `module/mod.rs` le righe diventano la
struttura che C riceve; in `build.rs`, che ha un'altra `api!`, diventano i nomi,
i tipi e i commenti di `risp_module.h`. Il resto dell'intestazione è testo, in
`module/risp_module.h.in`.

`build.rs` la scrive in `OUT_DIR`, da dove la prende `module::HEADER`: quella
che un host distribuisce è sempre della tabella con cui è compilato. Aggiorna
anche `include/risp_module.h`, la copia per chi scrive moduli senza compilare
Risp, ma solo se la cartella di compilazione è dentro quella di Risp: per un
host che lo usa come dipendenza i sorgenti di Risp non si toccano. La CI
fallisce quando un commit dimentica la copia.

Sono stati scartati `cbindgen`, uno strumento in più che non scriverebbe le
funzioni `static inline`, e il test che riscriveva il file a comando, com'era
prima: bisognava ricordarsene.

=== Versioni

La tabella comincia con la propria misura, e un modulo dichiara quella per cui
è stato compilato. Un modulo vecchio gira quindi su un Risp più nuovo; uno più
nuovo di Risp viene rifiutato con un errore, senza eseguirlo. Perché valga, le
funzioni si aggiungono solo in fondo alla tabella, e dopo il primo rilascio che
la contiene nessuna cambia. A quel rilascio va messa in `tests/` una copia
dell'intestazione, con cui compilare anche il modulo di prova: è il controllo
che i moduli già compilati continuino a girare.

`risp_module_close` si cerca per nome e può mancare, quindi un modulo compilato
prima che esistesse si carica e si scollega come gli altri.

Fuori dalla prima versione, finché un modulo vero non li chiede: riferimenti
che durano più di una chiamata (un valore si lascia a Lisp con `put`), oggetti
C dentro un valore Lisp, la cattura di un errore da C, il testo senza copia, le
chiamate a Lisp da un thread del modulo.

== Migrazione da 0.1 a 0.2 <migrazione>

La 0.2.0 cambia la superficie pubblica in cinque punti; il resto resta
compatibile e il comportamento dei programmi Lisp non cambia.

#ref-table(
  columns: (4.2cm, 1fr, 4.2cm),
  header: ([0.1], [0.2], [Perché]),
  [I campi `variables`, `functions`, `macros` e `parent` di `Env`], [Campi privati. `env.parent()` dà `Option<&Arc<Env>>`; per i legami restano `get_variable`, `set_variable`, `update_variable`, `set_root_variable`, `get_function`, `set_function`, `get_macro`, `set_macro`, gli elenchi `*_names` e le proprietà.], [Le tabelle sono indicizzate dal nome internato, con un filtro (@ambienti): la loro forma non è più un contratto.],
  [`Lambda { params, optionals, rest, body, env, doc }` scritta come letterale], [`Lambda::new(params, body, env)`, con `with_optionals`, `with_rest` e `with_doc` per il resto; la struttura è `#[non_exhaustive]`. I campi restano leggibili.], [Un campo nuovo non rompe più gli host.],
  [`params` e `optionals` di tipo `Vec<String>`, `rest` di tipo `Option<String>`], [`Vec<Arc<String>>` e `Option<Arc<String>>`, nomi internati: `param.as_str()`, o `param.to_string()` dove serve una `String`. `Lambda::new` e i `with_` prendono ancora `String` e internano loro.], [Una chiamata non copia più i nomi dei parametri.],
  [`LispExp::Primitive { pointer, doc }` e `LispExp::Native { callback, doc }`], [`LispExp::Primitive(p)` e `LispExp::Native(n)`: i campi sono `p.pointer`, `p.doc`, `n.callback` e `n.doc`. Si costruiscono con `LispExp::primitive` e `LispExp::native`; un modello `LispExp::Primitive { .. }` resta valido.], [Un valore sta in due parole (@due-parole).],
  [Un `match` esaustivo su `LispExp`], [Serve un ramo `_`: l'enumerazione è `#[non_exhaustive]` e ha la variante `HashTable`.], [Una variante nuova non rompe più gli host.],
)

Tre aggiunte non chiedono modifiche. `LispContext::load_kernel` e
`save_kernel`, che non fanno niente per difetto, conservano il codice macchina
dei kernel (@kernel-salvati). `LispContext::cache_macro_expansions`,
falso per difetto, fa espandere ogni punto di chiamata una volta: un host la
accende quando le sue macro dipendono solo dai loro argomenti, perché il
contratto scritto sul metodo dice che gli effetti di un'espansione avvengono
una volta e che un'espansione che legge stato globale non viene rifatta quando
quello cambia. Le tabelle hash di Emacs (`make-hash-table`, `gethash`,
`puthash`, `remhash`, `clrhash`, `maphash` e le altre) prendono il posto delle
mappe dove una tabella cresce un elemento alla volta.

```rust
// 0.1
let closure = Lambda {
    params: vec!["ok".to_string()], optionals: Vec::new(), rest: None,
    body, env: env.clone(), doc: None,
};
let mut root = env.clone();
while let Some(parent) = root.parent.clone() { root = parent; }

// 0.2
let closure = Lambda::new(vec!["ok".to_string()], body, env.clone());
let mut root = env.clone();
while let Some(parent) = root.parent().cloned() { root = parent; }
```

La patch che porta rsedit alla 0.2.0 tocca sette punti: uno `parent()`, sei
chiusure costruite con `Lambda::new` e la conversione dei nomi dei parametri in
`describe-function`. Dopo che la 0.2.0 è sul main di risp, `cargo update -p
risp` sposta il `Cargo.lock` dell'host sul commit nuovo.

// ===========================================================================
= I kernel <kernel>
// ===========================================================================

Un kernel è una funzione di calcolo che dichiara il tipo dei parametri e del
risultato. `defkernel` la definisce come farebbe `defun`:

```lisp
(defkernel hypotenuse ((a number) (b number)) number
  "(hypotenuse A B): Return the longest side."
  (sqrt (+ (* a a) (* b b))))
```

I tipi sono `number`, `boolean`, `string` e `vector`, che è un vettore di soli
numeri. Non ci sono `&optional` né `&rest`.

`parse_kernel`, in `kernel/mod.rs`, controlla la firma, ne toglie i tipi e
consegna il resto a `parse_definition`: nome, parametri, docstring e corpo
diventano la stessa `Lambda` che farebbe `defun`, e il valutatore la lega nello
stesso modo. Da lì in poi niente la distingue: `funcall`, `mapcar`, un alias,
`function-doc` e la stampa la trattano come le altre.

#ref-table(
  columns: (4.1cm, 1fr),
  header: ([Che cosa], [Quando si controlla]),
  [La firma], [Alla definizione: il nome è un simbolo, ogni parametro è una coppia `(SIMBOLO TIPO)`, i tipi sono fra i quattro, c'è almeno una forma nel corpo. Gli errori sono quelli di `defun`; una coppia o un tipo sbagliato è `WrongArgumentType`, con il pezzo di firma che non va.],
  [Il corpo], [Quando gira, come quello di ogni funzione: può chiamare un kernel definito più avanti.],
  [Gli argomenti], [Mai. I tipi dicono che cosa il kernel si aspetta; con altri valori il corpo fa quello che può, e l'errore, se c'è, è quello della primitiva che li riceve.],
)

Che cosa si può scrivere in un kernel, dal punto di vista di chi lo scrive, è
in `man/risp-base-index.txt`.

== Il codice nativo

Con la feature `native-kernels` un kernel diventa codice macchina, tradotto da
Cranelift, e i cicli sui numeri vanno centinaia di volte più veloci. Senza la
feature Cranelift non si compila nemmeno, i kernel sono interpretati e
`(kernel-status 'nome)` risponde `(unavailable)`.

#key[
  Il codice nativo è solo un modo più veloce di arrivare allo stesso risultato.
  Un kernel non ha effetti, quindi una chiamata che il codice non può fare non
  ha cambiato niente: `native::call` risponde `None` e l'interprete esegue il
  corpo da capo, fino al valore o all'errore che ci sarebbe comunque. Nessun
  guasto del compilatore è un errore del programma Lisp.
]

La `Lambda` di un kernel ha un campo in più, `kernel`, con la firma e il
codice. Lo guardano i tre punti da cui si chiama una chiusura, dopo aver
valutato gli argomenti e prima di legarli: `eval_function_call_step`, la testa
di una forma che è una chiusura, e `call_callable`. Per `funcall`, `mapcar`, un
alias o un host non c'è quindi differenza.

#canvas(height: 5.3cm)[
  #node(1.75cm, 1.55cm, 3.1cm, 0.9cm, [`native::call`\ argomenti e stato])
  #node(6.1cm, 1.55cm, 3.1cm, 0.9cm, [`expand.rs`\ macro, kernel usati], fill: paper)
  #node(10.2cm, 0.8cm, 3.1cm, 0.9cm, [`file.rs`\ codice già salvato], fill: paper)
  #node(10.2cm, 2.3cm, 3.1cm, 0.9cm, [`lower.rs`\ tipi e traduzione], fill: paper)
  #node(14.3cm, 1.55cm, 3.1cm, 0.9cm, [`Code::load`\ memoria eseguibile], fill: paper)
  #node(14.3cm, 3.8cm, 3.1cm, 0.9cm, [`Code::call`\ il codice gira])
  #node(1.75cm, 4.6cm, 3.1cm, 0.9cm, [interprete\ il corpo, da capo])
  #carrow((3.3cm, 1.55cm), (4.5cm, 1.55cm))
  #carrow((7.65cm, 1.4cm), (8.6cm, 0.95cm))
  #carrow((7.65cm, 1.7cm), (8.6cm, 2.15cm))
  #carrow((11.75cm, 0.95cm), (12.7cm, 1.4cm))
  #carrow((11.75cm, 2.15cm), (12.7cm, 1.7cm))
  #carrow((14.3cm, 2.0cm), (14.3cm, 3.3cm))
  #carrow((1.75cm, 2.0cm), (1.75cm, 4.1cm))
  #carrow((3.3cm, 1.85cm), (12.7cm, 3.6cm), colour: accent)
  #carrow((12.7cm, 4.1cm), (3.35cm, 4.6cm), dash: "dashed")
  #note(4.6cm, 0.65cm)[solo la prima volta]
  #note(6.6cm, 3.0cm, colour: accent)[già in memoria]
  #note(1.95cm, 2.9cm)[rifiutato, o argomenti\ di un altro tipo]
  #note(7.3cm, 4.55cm)[stack finito]
]

=== Quando si compila

La prima volta che il kernel viene chiamato, insieme a tutti quelli che usa: il
risultato è una `Unit`, cioè il codice, oppure il motivo per cui non c'è, e i
nomi da cui dipende (`Use`), ognuno con la macro o il kernel che era.

- *I nomi si controllano a ogni chiamata.* Ridefinire un kernel o una macro fa
  ricompilare chi li usa; un kernel rifiutato perché ne mancava un altro si
  riprova da solo quando l'altro arriva. I riferimenti sono `Weak`: un kernel
  ricorsivo usa sé stesso.
- *Un thread solo compila*, e intanto lo stato è `Busy`: gli altri
  interpretano, e così fa lui, se una macro del corpo chiama il kernel. Nessun
  lock è preso mentre si espande una macro, si traduce o si esegue.
- *Un'espansione che fallisce non decide niente.* La macro ha dato un errore, o
  è finito il carburante: il kernel resta da compilare, e l'interprete arriverà
  allo stesso errore, se ci passa.
- *Un rifiuto si scrive una volta* in `log_diagnostic`, e resta in
  `kernel-status`.

#ref-table(
  columns: (3.4cm, 1fr),
  header: ([`kernel-status`], [Che cosa vuol dire]),
  [`(pending)`], [Da compilare: mai chiamato, o è cambiato qualcosa che usa.],
  [`(compiled)`], [Gira come codice macchina, tradotto adesso.],
  [`(loaded)`], [Gira come codice macchina, salvato da un'altra esecuzione.],
  [`(refused "…")`], [Non si può compilare, e perché: gira interpretato.],
  [`(interpreted)`], [La variabile `kernel-compilation` è `nil`.],
  [`nil`], [Non è una funzione di `defkernel`.],
)

`kernel-compilation` si legge a ogni chiamata, sempre dalla radice: un `let`
non la cambia. `nil` ha effetto subito, anche per ciò che è già compilato, e
tolto `nil` il codice è ancora lì. Gli altri valori contano solo quando un
kernel si prepara:

#ref-table(
  columns: (4.7cm, 1fr),
  header: ([`kernel-compilation`], [Da dove viene il codice]),
  [`aot`, nessun valore, uno sconosciuto], [Dall'host, se lo ha salvato; se no si compila, e l'host lo salva.],
  [`jit`], [Si compila a ogni esecuzione del programma, senza chiedere niente all'host.],
  [`nil`], [Non c'è: tutto è interpretato.],
)

=== Che cosa si compila

#ref-table(
  columns: (2.6cm, 1fr),
  header: ([], [Forme]),
  [Numeri], [`+ - * / mod % 1+ 1- abs min max sqrt expt floor ceiling truncate round`, `= < > <= >=`],
  [Booleani], [`t`, `nil`, `not`, `null`; ogni altro valore è vero],
  [Vettori], [`make-vector`, `aref`, `vector-set`, `aset` su una variabile, `length`, `string-to-vector`],
  [Stringhe], [quelle degli argomenti: `length`, `string-to-vector`],
  [Controllo], [`progn if cond when unless and or let let* setq while dotimes`; un `while` solo dove il suo valore non serve],
  [Chiamate], [altri kernel, e macro la cui espansione usa solo ciò che è in questa tabella],
)

Il tipo di ogni espressione si conosce traducendola, e quello di una variabile
non cambia: i rami di un `if` che dà un valore devono avere lo stesso. Il resto
è rifiutato, con un motivo che nomina la forma. Una primitiva vale solo con il
suo nome: se il nome è stato ridefinito prima di compilare vale la nuova
definizione, e un alias di una primitiva è rifiutato.

=== La traduzione

`expand.rs` parte dal kernel, espande le macro come farebbe il valutatore,
nell'ambiente di ciascuno, e aggiunge all'unità i kernel che trova.
`lower.rs` fa di ogni corpo una funzione, in un passaggio solo: controlla i
tipi e scrive le istruzioni. Lavora in un thread con uno stack suo, perché al
chiamante può essergliene rimasto poco.

*Un vettore si scrive sul posto.* In Lisp `vector-set` restituisce una copia, e
tradotto così un ciclo che riempie un vettore costerebbe il quadrato. Ogni
variabile che tiene un vettore ha invece un posto (`Place`), e così ogni vettore
che nasce da un'espressione; a un'espressione si dice dove lasciare il suo
valore (`Goal`). `(setq v (vector-set v i x))` scrive perciò dentro `v`, e
`expand.rs` riscrive in questo modo `(aset v i x)`. Da un
posto a un altro un vettore si copia; se nessuna variabile lo tiene più, i due
posti si scambiano e basta. Un argomento è una copia di quello di Lisp, e non
si scrive mai in uno che il chiamante può rileggere.

*Una chiamata in coda a sé stesso è un salto*, finché i vettori restano gli
stessi. Le altre chiamate usano lo stack: all'ingresso ogni kernel guarda se è
arrivato al limite del valutatore (`eval_stack_budget`), e allora la chiamata di
Lisp torna tutta all'interprete, che ha l'ultima parola. Due kernel che si
chiamano a vicenda in coda non hanno quindi un limite neanche qui, mentre una
ricorsione vera dà `EvalDepthExceeded`, solo più in profondità.

*Nel codice non ci sono indirizzi.* Riceve un `Runtime`, che ha tutto ciò che
gli serve: le funzioni di risp da richiamare, la tabella dei kernel dell'unità,
il limite dello stack. Un errore si scrive lì, e ogni kernel ritorna a chi lo
ha chiamato: nessuno srotolamento attraversa il codice.

*I risultati sono uguali all'ultimo bit.* Dove l'istruzione del processore e la
primitiva non fanno la stessa cosa (`mod`, `expt`, `round`) il codice chiama la
funzione che usa la primitiva; `min` e `max` seguono la sua regola su `NaN` e
sullo zero negativo.

=== Il codice salvato <kernel-salvati>

risp non tocca file. Dopo aver espanso le macro, `make_code` chiede il codice
all'host con `load_kernel`; se non c'è, lo compila e glielo dà con
`save_kernel`. Per un kernel piccolo leggerlo da un file costa qualche
centesimo di millisecondo, tradurlo da mezzo a due.

*Un file vale solo per ciò da cui dipende*, e quello è scritto nella sua
identità, un testo che sta anche nel file e si confronta per intero:

- la versione di risp e di Cranelift, e un hash dei sorgenti di `lower.rs` e
  `runtime.rs`: cambiare il traduttore basta a non usare più i file di prima;
- il processore, con le istruzioni che ha, e le opzioni di Cranelift;
- ogni kernel dell'unità: la firma, il corpo già espanso, quale kernel è ogni
  nome che chiama. Le variabili sono numeri: il loro nome non conta, e
  `gensym` ne dà uno diverso a ogni esecuzione.

La chiave che l'host riceve è un hash dell'identità, buona per il nome di un
file. Ridefinire un kernel cambia quindi la chiave, e non serve decidere
quando un file è vecchio: nessuno lo chiede più. Un kernel con un numero che
non si può scrivere, come l'infinito dato da una macro, si compila ogni volta.

*Un file rovinato è come se non ci fosse.* La lettura controlla l'hash in
fondo, l'identità, e ogni lunghezza prima di usarla; se qualcosa non torna, il
kernel si compila e il file si riscrive. Non è una difesa da chi vuole
ingannarla: ciò che sta in quei file viene eseguito, quindi l'host deve
tenerli dove nessun altro può scrivere.

=== Il carburante

Il codice paga molto meno dell'interprete, più o meno in proporzione al tempo,
e resta impossibile girare o allocare senza fine:

- un'unità ogni 16 giri di un ciclo o chiamate; si pagano ogni 1024, ed entro
  allora si vede anche un'interruzione che l'host dà da `consume_fuel`;
- un'unità per ogni elemento di memoria nuova, prima di allocarla, e per ogni
  elemento di un vettore restituito a Lisp;
- un'unità ogni 64 elementi copiati, e ogni 16 byte di testo letti.

=== Il codice `unsafe` <unsafe-kernel>

Sta tutto in `kernel/native/runtime.rs`, che ne scrive le regole all'inizio. Il
codice macchina conosce la forma di due strutture `#[repr(C)]`, `Runtime` e
`Buffer`, che `lower.rs` legge con `offset_of!`; un panico di risp o dell'host,
chiamati dal codice, si ferma in `help` e diventa un errore. La memoria
eseguibile si libera con l'ultimo riferimento al codice: chi lo esegue ne ha
uno, quindi un kernel si può ridefinire mentre gira.

=== Che cosa cambia

Oltre alla velocità, cinque cose distinguono un kernel compilato da uno
interpretato:

- consuma meno carburante, e può arrivare più in profondità;
- il backtrace di un errore ha il kernel chiamato da Lisp, non quelli che lui
  ha chiamato;
- le macro del corpo si espandono una volta, quando si compila;
- ridefinire una primitiva dopo la compilazione non ha effetto;
- un vettore passato come argomento si copia a ogni chiamata: conviene che il
  ciclo stia dentro il kernel.

=== Le scelte

#ref-table(
  columns: (4.1cm, 1fr, 1fr),
  header: ([Scelta], [Perché], [Che cosa è stato scartato]),
  [Cranelift, con la versione esatta], [È scritto in Rust, sta nell'eseguibile e traduce un kernel in meno di un millisecondo. La sua interfaccia cambia a ogni versione, e i cinque crate devono essere della stessa.], [LLVM: ottimizza di più, ma è una libreria C++ di decine di megabyte. Un compilatore esterno: chi usa l'editor non ne ha uno.],
  [Tipi dichiarati], [Il codice si decide una volta sola, e si sa subito perché un kernel non si compila.], [Dedurre i tipi mentre il programma gira: codice da buttare e rifare a ogni sorpresa.],
  [Rifare tutto da capo], [Un kernel non ha effetti: non c'è uno stato a metà da ricostruire.], [Passare all'interprete nel punto raggiunto.],
  [Un file per unità, scelto da un hash di tutto ciò da cui dipende], [Non c'è niente da invalidare, e ogni unità si legge da sola: quella che ne usa un'altra ne ha una copia.], [Un file per kernel, da ricollegare agli altri, o uno per plugin, da rifare a ogni modifica.],
  [Un campo della `Lambda`], [L'interprete può sempre prendere il posto del codice, anche per una ricorsione in coda.], [Una `LispExp::Native`: il ritorno all'interprete passerebbe da `call_callable`, e centomila chiamate in coda finirebbero lo stack.],
)

// ===========================================================================
= Le primitive di base <primitive-base>
// ===========================================================================

== Organizzazione

Una primitiva sta in `base/` se avrebbe lo stesso significato in un Lisp senza
editor: il criterio è poterla scrivere contro `T: LispContext` senza sapere che
cosa sia `T`. Ogni modulo ha una funzione `install(into: &Registry<T>)` che
registra le proprie primitive; `setup_base_env` è soltanto l'elenco dei moduli,
in ordine alfabetico, seguito dal preludio. Nessun nome è registrato da due
moduli, quindi l'ordine non decide nulla; un host che registra dopo
`setup_base_env` una primitiva con lo stesso nome la sostituisce.

I nomi presi da Emacs stanno accanto a quelli che estendono: `list_tools`
(`cadr`, `butlast`, `copy-tree`, `rassq` e simili) accanto a `lists`,
`seq_functions` e `cl_sequences` accanto a `sequences`, `string_tools` accanto
a `strings`. Hanno gli argomenti di Emacs e i valori che Emacs 29 dà; dove non
li hanno, la docstring dice perché e la tabella di @differenze lo riassume.

#estratto("base/mod.rs")[
```rust
pub struct Registry<'a, T: LispContext> { env: &'a Arc<Env<T>> }
impl<'a, T: LispContext> Registry<'a, T> {
    pub fn new(env: &'a Arc<Env<T>>) -> Self { Self { env } }
    pub fn function(&self, name: &str, pointer: LispPrimitive<T>, doc: &'static str) {
        self.env.set_function(name.into(), LispExp::primitive(pointer, Some(doc.into())));
    }
}
```
]

#ref-table(
  columns: (auto, auto, 1fr),
  header: ([Modulo], [N.], [Primitive]),
  [`associations`], [3], [`plist-get`, `plist-put`, `alist-get`],
  [`atoms`], [5], [`make-atom`, `deref`, `reset`, `compare-and-set`, `swap`],
  [`cl_sequences`], [7], [`cl-remove-if`, `cl-remove-if-not`, `cl-find-if`, `cl-position`, `cl-reduce`, `cl-some`, `cl-every`],
  [`collections`], [16], [`vector`, `make-vector`, `aref`, `vector-set`, `make-map`, `mapp`, `map-elt`, `map-contains-key`, `map-insert`, `map-delete`, `map-keys`, `map-values`, `map-pairs`, `map-length`, `map-do`, `map-apply`],
  [`comparisons`], [7], [`=`, `<`, `>`, `<=`, `>=`, `max`, `min`],
  [`fibers`], [2], [`fiber-done-p`, `resume`],
  [`functions`], [14], [`funcall`, `eval`, `throw`, `signal`, `error`, `user-error`, `ignore`, `always`, `defalias`, `macroexpand`, `eval-string`, `eval-string-safe`, `function-doc`, `variable-doc`],
  [`hash_tables`], [11], [`make-hash-table`, `gethash`, `puthash`, `remhash`, `clrhash`, `maphash`, `hash-table-count`, `hash-table-p`, `hash-table-test`, `hash-table-keys`, `hash-table-values`],
  [`inspect`], [11], [`function-arglist`, `boundp`, `fboundp`, `special-form-p`, `macrop`, `symbol-function`, `symbol-value`, `set`, `all-functions`, `all-macros`, `all-variables`],
  [`json`], [2], [`json-parse-string`, `json-serialize`],
  [`list_tools`], [20], [`cadr`, `cddr`, `caar`, `cdar`, `car-safe`, `cdr-safe`, `butlast`, `nbutlast`, `copy-sequence`, `copy-tree`, `flatten-tree`, `mapcan`, `rassq`, `rassoc`, `assoc-default`, `assoc-string`, `member-ignore-case`, `proper-list-p`, `safe-length`, `ensure-list`],
  [`lists`], [23], [`add-to-list`, `append-to-list`, `remove-from-list`, `car`, `cdr`, `cons`, `list`, `nth`, `nthcdr`, `last`, `length`, `append`, `reverse`, `sort`, `member`, `memq`, `assoc`, `assq`, `elt`, `mapcar`, `mapc`, `apply`, `identity`],
  [`math`], [22], [`abs`, `floor`, `ceiling`, `round`, `truncate`, `natnump`, `random`, `sqrt`, `expt`, `logand`, `logior`, `logxor`, `lognot`, `ash`, `+`, `-`, `*`, `/`, `mod`, `%`, `1+`, `1-`],
  [`predicates`], [14], [`eq`, `eql`, `equal`, `null`, `not`, `consp`, `listp`, `stringp`, `numberp`, `symbolp`, `functionp`, `vectorp`, `zerop`, `atom`],
  [`readable`], [3], [`read`, `prin1-to-string`, `readablep`],
  [`seq_functions`], [14], [`seq-remove`, `seq-every-p`, `seq-count`, `seq-uniq`, `seq-position`, `seq-contains-p`, `seq-take`, `seq-drop`, `seq-subseq`, `seq-sort`, `seq-max`, `seq-min`, `seq-elt`, `seq-length`],
  [`sequences`], [14], [`remove`, `delete`, `delq`, `remq`, `nreverse`, `nconc`, `mapconcat`, `delete-dups`, `take`, `number-sequence`, `seq-filter`, `seq-find`, `seq-some`, `seq-reduce`],
  [`string_tools`], [16], [`string-empty-p`, `string-blank-p`, `string-lines`, `string-remove-prefix`, `string-remove-suffix`, `string-reverse`, `string-to-list`, `string-to-vector`, `string-version-lessp`, `compare-strings`, `string-distance`, `capitalize`, `upcase-initials`, `string-equal`, `string-greaterp`, `substring-no-properties`],
  [`strings`], [24], [`make-string`, `concat`, `string-join`, `string=`, `string<`, `string-diff`, `substring`, `string-prefix-p`, `string-suffix-p`, `string-search`, `string-replace`, `upcase`, `downcase`, `string-trim`, `string-trim-left`, `string-trim-right`, `format`, `number-to-string`, `string-to-number`, `symbol-name`, `intern`, `intern-soft`, `gensym`, `split-string`],
  [`symbols`], [2], [`put`, `get`],
  [`kernel`, accanto a `base/`], [1], [`kernel-status` (@kernel)],
)

Un host registra le sue primitive con gli stessi strumenti: il modulo pubblico
`risp::native` espone `Registry`, `charge` e le funzioni `expect_*` descritte
qui sotto.

== Il preludio <preludio>

Le macro di base (`push`, `pop`, `incf`, `decf`, `if-let`, `when-let`,
`ignore-errors`) sono scritte in Lisp, in `base/prelude.lisp`, incluso nella
libreria con `include_str!`. `base/prelude.rs` legge il file e lega ogni
definizione come farebbe `defmacro`, senza valutare nulla: per questo
`setup_base_env` non ha bisogno di un contesto, e il file può contenere solo
`defmacro`. `push`, `pop`, `incf` e `decf` vogliono come `PLACE` il nome di una
variabile, perché non c'è `setf`: altro segnala `wrong-type-argument` con dati
`(symbolp PLACE)` mentre la macro si espande, come facevano quelle di rsedit.

Le macro non catturano la radice che le contiene, ma un ambiente loro con le
sole funzioni che usano mentre si espandono (`USED`). Catturare la radice
creerebbe un ciclo di `Arc`, e nessun ambiente verrebbe più rilasciato; così,
inoltre, un programma che ridefinisce `reverse` non cambia il significato di
`if-let`. L'espansione invece è valutata dove la macro è chiamata.

== Gli strumenti comuni

`base/mod.rs` contiene ciò che i moduli hanno in comune. Le macro generano le
primitive ripetitive, così una famiglia intera è una riga per primitiva:

#ref-table(
  columns: (3.0cm, 1fr),
  header: ([Macro], [Che primitiva genera]),
  [`predicate!`], [Un argomento; `t` se corrisponde a un pattern (o, con `not`, se non corrisponde). `consp`, `stringp`, `atom` e simili.],
  [`number_op!`, `string_op!`], [Un argomento numerico o stringa a cui si applica un metodo di `f64` o di `String` (`abs`, `upcase`).],
  [`to_integer!`], [Un numero, o il quoziente esatto di due, arrotondato in uno dei modi di `Rounding`, senza zero negativo (`floor`, `ceiling`, `round`, `truncate`).],
  [`fold_bits!`], [Interi combinati bit per bit (`logand`, `logior`, `logxor`).],
  [`fold_numbers!`], [Almeno un argomento; piega i numeri con un metodo (`max`, `min`).],
  [`name_list!`], [Nessun argomento; la lista ordinata dei nomi di uno spazio (`all-functions`).],
  [`raise!`], [Due argomenti; restituisce un `Err` con quei due campi (`throw`, `signal`).],
  [`nil!`], [Abbreviazione di `LispExp::nil()`.],
)

Le funzioni di aiuto leggono gli argomenti in modo uniforme:

- `expect_number` ed `expect_string` restituiscono il valore o
  `WrongArgumentType` con il nome del tipo atteso; `expect_integer` rifiuta
  anche un numero con la virgola, con `(integerp VALORE)` come Emacs;
- `expect_list` accetta una lista o `nil`, ne copia gli elementi in un vettore
  e #emph[addebita un'unità di carburante per cella] (`charge`), pagata quando
  la cella viene raggiunta: un budget che finisce ferma la visita lì;
- `expect_list_or_vector` fa lo stesso e accetta anche un vettore: la usano
  `mapcar`, `mapc` e `string-join`;
- `each_element` percorre una lista propria o un vettore senza copiarli e si
  ferma quando glielo si dice, così `seq-find` paga solo ciò che guarda; una
  coda puntata è un errore. La usano le primitive di `sequences`;
- `call_callable` chiama una lambda, una primitiva o un simbolo (@chiamate);
- `sequences::elements_of` raccoglie gli elementi di una lista, di un vettore o
  di una stringa, i caratteri come codici, con un'unità di carburante per
  elemento, e dice di che tipo era la sequenza; `sequences::rebuilt` ne rifà
  una dello stesso tipo. Le usano `seq_functions` e `cl_sequences`, così
  `seq-take` su una stringa restituisce una stringa;
- `cl_sequences::keywords` legge le parole chiave di cl-lib: solo quelle che
  la funzione ammette, la prima di due uguali, `nil` per una senza valore;
  le altre segnalano `error` con `"Bad keyword argument"`;
- `find_member` e `find_assoc` sono il cuore di `member`/`memq` e di
  `assoc`/`assq`: camminano sulle celle senza copiare la lista, con un'unità
  di carburante per cella, e ricevono il confronto. `member` e `assoc`
  confrontano con `PartialEq`, cioè con `equal`; `memq` e `assq` con `eq`;
- `charged_nth` e `charged_contains` fanno lo stesso per l'accesso per indice
  e per la ricerca in un vettore di elementi già raccolto;
- `compare_chain` controlla una relazione su ogni coppia adiacente di numeri:
  `(< 1 2 3)` è vero se `1 < 2` e `2 < 3`.

== Semantiche da conoscere

#ref-table(
  columns: (4.4cm, 1fr),
  header: ([Primitive], [Comportamento]),
  [`+ - * /`], [Tutto in `f64`: `(/ 1 3)` vale `0.333…`; per una divisione intera si usa `floor`. `(- x)` cambia segno, `(/ x)` è il reciproco; dividere per zero è un `RuntimeMessage`, non un infinito.],
  [`round`], [A metà fra due interi si allontana da zero: `(round 2.5)` vale 3, `(round -2.5)` vale -3, e così `(round 5 2)`.],
  [`floor`, `ceiling`, `round`, `truncate` con `DIVISOR`], [Arrotondano il quoziente esatto, non quello in virgola mobile: `(floor 1 0.1)` vale 9, come in Emacs, anche se `(/ 1 0.1)` vale 10. Il quoziente in virgola mobile è al più uno di troppo, e il resto calcolato con `mul_add` lo mostra. Un `DIVISOR` zero segnala come `mod`; `nil` è nessun `DIVISOR`.],
  [`logand`, `logior`, `logxor`, `lognot`, `ash`], [Interi fino a $2^53$ in valore assoluto, oltre i quali un `f64` non li rappresenta tutti; uno più grande segnala `args-out-of-range`. I negativi valgono in complemento a due.],
  [`plist-get`, `plist-put`, `alist-get`], [Confrontano con `eq`, o con il `PREDICATE` di `plist-get` e `plist-put` e il `TESTFN` di `alist-get`, chiamati con la chiave della lista e quella cercata: con `'equal` una stringa si trova. Una `PLIST` malformata è letta finché è una plist, il resto vale `nil`. `plist-put` restituisce una lista nuova, che condivide le celle dopo il valore cambiato.],
  [`remove`, `delete-dups`], [Restituiscono una copia dello stesso tipo, lista, vettore o, per `remove`, stringa; confrontano con `equal`. `delete-dups` tiene gli elementi visti in una `HashTable`, quindi non confronta ogni coppia.],
  [`delete`, `delq`, `remq`, `nreverse`, `nconc`, `nbutlast`], [Le liste non si cambiano sul posto: restituiscono una lista nuova, come `remove`, `reverse`, `append` e `butlast`, e il valore va tenuto, `(setq l (delete x l))`. `delq` e `remq` vogliono una lista e confrontano con `eq`.],
  [Caratteri], [Gli elementi di una stringa sono codici di carattere, numeri, come in Emacs: per `seq-*`, `cl-*`, `mapconcat`, `string-to-list`, `string-to-vector` e `capitalize` di un numero. `elt` resta com'era e restituisce una stringa di un carattere.],
  [`cl-remove-if`, `cl-find-if`, `cl-position`, `cl-reduce`, `cl-some`, `cl-every`], [Parole chiave di cl-lib, lette da `keywords`. `:start` ed `:end` oltre la fine valgono la fine per le prime tre, uno negativo è `args-out-of-range`; `cl-reduce` li prende come `seq-subseq`, negativi dalla fine e fuori dalla sequenza `error`. `:test` è chiamato con l'elemento cercato e quello della sequenza; `:key` non si applica al valore iniziale di `cl-reduce`.],
  [`seq-uniq`, `seq-contains-p`, `seq-position`], [`TESTFN` riceve prima l'elemento della sequenza, come in seq.el. Senza `TESTFN`, `seq-uniq` tiene gli elementi visti in una `HashTable`.],
  [`string-version-lessp`], [Confronta come `filenvercmp` di gnulib, la funzione che Emacs chiama: cifre per valore, `~` prima di tutto, suffissi come `.tar.gz` contati solo a parità del resto. Un test lo confronta con l'ordine di `sort -V` di GNU.],
  [`compare-strings`], [`t` o, con segno, uno più i caratteri uguali in testa. Indici negativi dalla fine, un `END` oltre la stringa vale la sua lunghezza; fuori dalla stringa `args-out-of-range` con dati `(STRINGA START END)`.],
  [`random`], [SplitMix64, una sequenza per tutto il processo, inizializzata dall'orologio alla prima chiamata. `(random "seme")` la rende ripetibile; `(random 0)` segnala `args-out-of-range`; senza limite, un intero fra $-2^53$ e $2^53$.],
  [`gensym`, `intern-soft`], [I simboli sono sempre internati: `gensym` salta un nome già nell'obarray (@obarray), `intern-soft` lo cerca senza aggiungerlo.],
  [`number-sequence`], [Ogni numero è `FROM + n * STEP`, non una somma ripetuta: gli arrotondamenti non si accumulano. Uno `STEP` zero segnala `args-out-of-range`.],
  [`string-search`, `string-replace`], [Testo letterale. L'indice è in caratteri. La lunghezza del risultato di `string-replace` è calcolata e pagata prima di allocare.],
  [`mod`, `%`], [La stessa funzione: il segno del risultato segue il divisore, `(% -7 2)` vale 1.],
  [`car`, `cdr`], [Su `nil` restituiscono `nil`; su una lista puntata `cdr` restituisce la coda.],
  [`nth`, `elt`], [Indice fuori dai limiti o negativo: `nil`. `elt` funziona anche su vettori e stringhe.],
  [`length`, `reverse`], [Liste, vettori e stringhe (in caratteri).],
  [`(sort SEQUENZA PREDICATO)`], [Restituisce una nuova lista propria o un nuovo vettore. Il predicato indica se il primo elemento precede strettamente il secondo. Il merge sort iterativo conserva l'ordine dei pari e usa spazio lineare. Un simbolo viene risolto una volta. Ogni elemento e ogni confronto costano un'unità di carburante, oltre al costo del predicato. Gli errori e le uscite non locali interrompono subito l'ordinamento.],
  [`append`], [Concatena; l'ultimo argomento diventa la coda così com'è.],
  [`mapcar`, `mapc`, `apply`], [Accettano una lambda, una primitiva o un simbolo che nomina una funzione; chiamano con `call_callable`. `mapcar` e `mapc` scorrono anche un vettore.],
  [`aref`, `vector-set`], [Un indice che non è un intero dentro il vettore segnala `args-out-of-range` con dati `(VETTORE INDICE)`; `elt` invece restituisce `nil`. `vector-set` restituisce una copia; per cambiare il vettore di una variabile c'è `aset` (@aset).],
  [`aref`, `seq-elt`, `elt`, `substring` su una stringa], [`aref` e `seq-elt` danno il codice del carattere, `elt` una stringa di un carattere. Una stringa è in UTF-8, dove trovare un carattere per numero vuol dire scorrerla. Per quelle oltre 64 byte ogni thread ricorda perciò le ultime quattro usate, con quanti caratteri hanno e dov'era l'ultimo cercato (`base/characters.rs`): in un testo ASCII l'accesso è immediato, altrimenti parte dal punto noto più vicino. Si pagano i byte letti davvero.],
  [`make-map`, `map-elt`, `map-insert`, `map-delete`], [Una chiave è una stringa o un simbolo, che vale per il suo nome, come nel lettore. `map-insert` e `map-delete` restituiscono una copia; l'argomento non cambia.],
  [`map-keys`, `map-values`, `map-pairs`, `map-do`, `map-apply`], [Ordine delle chiavi, stringhe comprese; un'unità di carburante per voce. Le chiavi arrivano come stringhe.],
  [`substring`], [Indici in caratteri, negativi contati dalla fine; `nil` vale il default. Come in Emacs, un indice non intero segnala `wrong-type-argument` con dati `(integerp INDICE)`, uno fuori dalla stringa, o `START` dopo `END`, `args-out-of-range` con dati `(STRINGA START END)`.],
  [`format`], [`%s`/`%S` (come `lisp_display`), `%d`, `%x` e `%X` (troncano a intero), `%f`, `%%`; fra `%` e la lettera `-` o `0`, una larghezza in caratteri e, per `%s` e `%f`, una precisione. Larghezza e precisione arrivano a 10 000. Ciò che non è una direttiva resta com'è; meno argomenti del necessario è un errore. Le barre rovesciate della stringa di formato sono copiate così come sono: gli escape li ha già decodificati il lettore.],
  [`make-string`], [`(make-string N "x")` ripete il #emph[primo carattere] della stringa N volte. Paga un'unità per byte del risultato prima di allocare.],
  [`string-to-number`], [Legge con il lexer del lettore (`read_number`): solo i numeri finiti che il lettore leggerebbe, con spazi intorno. Ogni altro testo vale 0, compresi `inf`, `NaN`, `1e309` e un numero seguito da altro testo.],
  [`split-string`], [Senza separatori divide sugli spazi bianchi e scarta i pezzi vuoti; con una stringa vuota divide in caratteri; altrimenti divide sulle occorrenze letterali della stringa data (`"::"` è un solo separatore di due caratteri, non due separatori).],
  [`string-join`], [Accetta una lista o un vettore, come `mapcar`; un separatore assente o `nil` è la stringa vuota. Le stringhe vuote restano, così unire con un separatore ciò che `split-string` ha diviso a quel separatore ridà la stringa di partenza. Un'unità di carburante per elemento (`expect_list_or_vector`). La lunghezza del risultato è calcolata prima di copiare, con aritmetica controllata, e riservata in una volta con `try_reserve_exact`: un separatore ripetuto oltre la memoria è un `RuntimeMessage`, come in `make-string`, e non un abort.],
  [`string-trim`, `string-trim-left`, `string-trim-right`], [Tolgono gli spazi bianchi in testa e in coda, solo in testa o solo in coda, e lasciano quelli interni. Sono gli stessi su cui divide `split-string` senza separatori, cioè i caratteri Unicode `White_Space` (`str::trim`, `trim_start`, `trim_end` e `split_whitespace`), così le primitive vanno d'accordo; `string-trim` è `string-trim-left` di `string-trim-right`.],
  [`intern`, `symbol-name`], [Da stringa a simbolo e ritorno.],
  [`read`], [Legge con `Parser::for_data`, quindi restituisce dati e non valuta nulla. Vuole esattamente un valore nella stringa; `end-of-file` se il testo finisce prima, `invalid-read-syntax` per il resto. Un'unità di carburante per byte.],
  [`json-parse-string`, `json-serialize`], [Chiamano `parse_json` e `write_json`. Un errore di lettura segnala `json-parse-error` con dati `(MESSAGGIO RIGA COLONNA POSIZIONE)`; un valore senza significato JSON segnala `wrong-type-argument` con dati `(json-value-p PARTE)`. Un'unità di carburante per byte.],
  [`prin1-to-string`, `readablep`], [Scrivono con `write_readable`. Ciò che non si rilegge fa segnalare `wrong-type-argument` con dati `(readablep PARTE)` alla prima e restituire `nil` alla seconda. Un'unità di carburante per byte scritto.],
  [`eval`, `eval-string`], [Valutano nell'ambiente del #emph[chiamante]: `(let ((x 5)) (eval 'x))` vale 5. `eval-string` valuta solo la prima espressione.],
  [`boundp`, `symbol-value`, `set`], [Guardano lo spazio delle variabili dall'ambiente del chiamante; `set` cambia il legame che `symbol-value` leggerebbe, o ne crea uno globale.],
  [`fboundp`, `special-form-p`, `macrop`], [`fboundp` risponde `t` anche per le forme speciali, come in Emacs; `special-form-p` riconosce quelle dell'elenco `SPECIAL_FORMS` del valutatore, che `index_tests.rs` confronta con l'indice.],
  [`function-arglist`], [La lista dei parametri come stringhe, con `&optional` e `&rest`; quelli di una primitiva sono letti dalla firma con cui comincia la docstring.],
  [`defalias`], [Dato un nome, lega un simbolo che lo nomina: segue le ridefinizioni. Una macro è legata com'è in quel momento. Il legame va dove lo metterebbe `defun`.],
  [`macroexpand`], [Espande con `expand_macro`, la stessa funzione del valutatore, finché in testa c'è una macro.],
  [`put`, `get`], [La tabella delle proprietà nella radice (@proprieta).],
  [`add-to-list`, `append-to-list`, `remove-from-list`], [Ricevono il #emph[simbolo] della lista, calcolano una nuova lista e aggiornano con `update_variable` il legame visibile più vicino (@come-lega). Celle e confronti sono pagati prima di cambiare la variabile.],
)

== Ricetta: aggiungere una primitiva di base

+ Scegli il modulo per argomento. Se nessuno va bene, crea un file, dichiaralo in
  `base/mod.rs` e aggiungi la sua `install` a `setup_base_env`.
+ Scrivi la docstring come `const`. La prima riga #emph[deve] essere la firma
  seguita da una frase, nella forma `(nome ARG &optional ALTRO): cosa fa.`: è
  ciò che mostrano `describe-function` e `function-arglist`, e
  `index_tests.rs` verifica che la primitiva rifiuti un argomento in meno o in
  più di quelli dichiarati lì.
+ Scrivi la funzione con la firma di `LispPrimitive<T>`. Controlla l'arità con
  `exact_arity`, `arity_between` o `some_arguments`, i tipi restituendo `WrongArgumentType`.
+ Restituisci le liste con `LispExp::proper_list`, mai con `LispExp::form`.
+ Se scorri una lista, usa `expect_list` (o addebita con `ctx.consume_fuel`):
  altrimenti un ciclo che chiama la primitiva sfugge al limite.
+ Se allochi in base a un numero ricevuto dall'utente, limita il numero.
+ Per un errore con un nome proprio, restituisci `EvalError::Signal`.
+ Registra con `into.function(nome, puntatore, DOC)` nella `install` del modulo
  e aggiungi i test in `tests/`. Aggiungi il nome a `man/risp-base-index.txt`:
  un test confronta l'indice con ciò che è installato.

// ===========================================================================
= Differenze da Emacs Lisp <differenze>
// ===========================================================================

rsedit prende in prestito nomi e forme da Emacs Lisp, ma non è Emacs Lisp. La
tabella raccoglie le differenze osservate eseguendo l'interprete; chi porta
codice da Emacs deve conoscerle.

#ref-table(
  columns: (3.3cm, 1fr, 1fr),
  header: ([Argomento], [rsedit], [Emacs Lisp]),
  [Scope], [Lessicale per tutte le variabili, anche quelle di `defvar`.], [Dinamico per le variabili speciali (`defvar`), lessicale altrove.],
  [`defun`/`defvar` dentro una funzione], [Locali alla chiamata.], [Globali.],
  [Valore di `while`], [L'ultima forma eseguita dal corpo.], [Sempre `nil`.],
  [`dolist` con risultato], [La variabile vale ancora l'ultimo elemento.], [La variabile vale `nil`.],
  [Numeri], [Solo `f64`, niente interi separati; notazione esponenziale.], [Interi e virgola mobile distinti; notazione esponenziale.],
  [Divisione], [`(/ 1 3)` vale `0.333...`.], [Tra interi è intera: `(/ 1 3)` vale `0`.],
  [`string-to-number`], [Vuole un numero intero dal primo all'ultimo carattere: `"12abc"` vale 0.], [Legge il prefisso numerico: `"12abc"` vale 12.],
  [`%`], [Come `mod`: il segno segue il divisore.], [Resto: il segno segue il dividendo.],
  [Caratteri], [Nessun tipo carattere né sintassi `?a`; `make-string` prende una stringa e ne usa il primo carattere.], [`?a` è l'intero 97; `make-string` prende un carattere.],
  [Lambda citata], [`'(lambda ...)` non è chiamabile; `#'(lambda ...)` dà una chiusura.], [Chiamabile.],
  [`#'X`], [Si legge `(function X)` e si stampa così; un `#` seguito da altro resta un carattere di simbolo.], [Si stampa `#'X`; `#` comincia altre sintassi di lettura.],
  [Condizioni], [Nessuna gerarchia né `define-error`; `error` e `t` intercettano qualunque errore, `user-error` compreso.], [Gerarchie dichiarate.],
  [Liste distruttive], [`delete`, `delq`, `nreverse`, `nconc`, `nbutlast` restituiscono una lista nuova; l'argomento non cambia.], [Cambiano le celle dell'argomento.],
  [`round` a metà], [Lontano da zero: `(round 2.5)` e `(round 5 2)` valgono 3.], [Al pari: 2.],
  [Divisione per zero in `floor` e simili], [`runtime-error`, come `mod` e `/`.], [`arith-error`.],
  [`random` senza limite], [Un intero fra $-2^53$ e $2^53$.], [Un fixnum qualunque.],
  [`natnump`], [`(natnump 1.0)` vale `t`: non ci sono interi separati.], [`nil`: 1.0 non è un intero.],
  [`special-form-p`], [`t` anche per `prog2`, `dolist`, `dotimes`, `when` e `unless`, che qui sono forme speciali.], [Sono macro.],
  [`set` su una variabile di `let`], [Cambia il legame lessicale visibile, come `symbol-value` lo legge.], [Con `lexical-binding` cambia solo il valore globale o dinamico.],
  [`gensym` e `mapconcat` con argomenti che non sono stringhe], [`(gensym 5)` e un SEPARATOR che non è una stringa segnalano `wrong-type-argument`.], [`gensym` scrive il numero come prefisso; il separatore fra un solo elemento non è letto.],
  [`seq-elt` e `cl-*` con indici negativi], [`args-out-of-range`.], [`seq-elt` su una lista dà il primo elemento; `cl-remove-if` su una lista ha risultati propri.],
  [`format` con `%S`], [Come `%s`: `(format "%S" "a")` vale `"a"`.], [Stampa leggibile: le virgolette restano.],
  [`eval-string`], [Valuta solo la prima espressione.], [(non esiste; si usa `read` + `eval`)],
  [`(sort seq pred)`], [Conserva la sequenza originale.], [La forma tradizionale a due argomenti può modificare la sequenza.],
  [`add-to-list`], [Accetta più elementi, nessun `APPEND`; aggiorna il legame visibile più vicino, anche lessicale, e vuole una variabile che contenga già una lista.], [Un elemento, poi `APPEND` e `COMPARE-FN`; aggiorna il valore globale del simbolo.],
  [Espressioni regolari], [Sintassi del crate `regex` di Rust (`(...)`), senza lookaround.], [Sintassi Emacs (`\(...\)`).],
  [Macro], [`gensym` dà simboli internati, con un nome che nessuno usa ancora, e niente `make-symbol`; la docstring si legge con `function-doc`, che cerca fra le macro un nome che non è una funzione; espanse a ogni valutazione, salvo che l'ospite chieda la cache (`cache_macro_expansions`).], [`gensym` e `make-symbol` danno simboli non internati, docstring, espansione memorizzata dal compilatore.],
  [`yield`, `fiber`, `spawn`, atomi], [Presenti (@fiber, @thread).], [Assenti.],
  [`defkernel`], [Una funzione con i tipi dichiarati (@kernel).], [Assente.],
  [`read`], [Solo da una stringa, che deve contenere un solo valore.], [Anche da buffer e marcatori; ignora ciò che segue il primo valore.],
  [JSON], [`false` e `null` sono i simboli `false` e `null`; `nil`, le liste e gli altri simboli non si scrivono; le chiavi escono ordinate.], [`:false` e `:null` per difetto, scelti con `:false-object` e `:null-object`; `nil` si scrive come `{}`; liste associative e plist diventano oggetti.],
  [`prin1-to-string`], [Rifiuta funzioni, atomi, fiber, infiniti, NaN e simboli che non si rileggono, segnalando `wrong-type-argument`.], [Scrive `#<...>` e non fallisce; i simboli si scrivono con `\` davanti ai caratteri speciali.],
  [Vettori e mappe], [Sono valori: `vector-set`, `map-insert` e `map-delete` restituiscono una copia, e `aset` cambia la variabile, non ciò che altri tengono (@aset). Gli elementi di `[...]` sono valutati.], [`aset` modifica sul posto, agli occhi di tutti; `map-delete` di map.el è distruttivo; `[...]` è una costante.],
)

// ===========================================================================
= Estendere l'interprete <estendere>
// ===========================================================================

== Una nuova forma speciale

Una forma speciale serve solo quando gli argomenti non devono essere valutati
prima e una macro non basta, per esempio quando la forma deve intercettare
errori o sospensioni. Negli altri casi è preferibile una macro in Lisp o una
primitiva.

+ Aggiungi un ramo in `eval_special_form_or_call_step`. Il ramo riceve gli
  argomenti non valutati, l'ambiente, il contesto e il permesso di sospendersi.
+ Decidi la #emph[posizione di coda]: se l'ultima cosa da fare è valutare una
  forma il cui valore è il risultato, restituisci `TailCall`. Se invece la forma
  deve vedere un errore che risale, valuta dentro il ramo con `eval`.
+ Decidi la sospendibilità: un corpo che passa da `eval_body_step` o
  `run_statements` diventa sospendibile senza altro lavoro, perché sono loro a
  scrivere i frame. Altrimenti un `yield` interno viene rifiutato, che è la
  scelta sicura.
+ Se intercetti errori, annota `call_frame_depth` prima e chiama
  `truncate_call_frames` dopo.
+ Se serve un nuovo errore di forma malformata, aggiungilo a `EvalError`; per
  dargli una condizione con nome, aggiornalo in `error_symbol` e, se porta dati,
  in `error_data`.
+ Aggiorna questo manuale: la tabella delle forme speciali, quella delle
  posizioni di coda e, se cambia, quella delle posizioni di `yield`.

== Una nuova variante di `LispExp`

È la modifica più invasiva dentro il crate, non per gli host: `LispExp` è
`#[non_exhaustive]`. La variante ha un campo solo, di una parola (@due-parole).
Vanno aggiornati: `PartialEq` e `Debug` in `lispexp.rs`,
lo smistamento in `eval_step_permitted`, i predicati e la stampa nelle
primitive di base (`lisp_display`, `format`, `eq`), e --- se la variante è un
contenitore --- `is_container` e lo svuotamento iterativo in `types.rs`,
`form_to_data`, `data_to_form` ed `eval_backquote`. `HashTable` è l'esempio
più recente. Prima
di farlo, conviene chiedersi se un `Atom`, una `Map` o un dato agganciato
dall'host non bastino.

== Una nuova funzione per i moduli in C <estendere-moduli>

Prima di aggiungerla, conviene chiedersi se `risp_call` con il nome di una
funzione Lisp non basti.

+ Aggiungi una riga in fondo a `api!`, in `module/table.rs`. Il suo commento
  diventa quello dell'intestazione, quindi è scritto per chi programma in C.
+ Scrivi la funzione con quel nome in `module/mod.rs`, facendola passare da
  `answer`: è lui che trova la chiamata in corso, paga il carburante, ferma i
  panici e lascia in sospeso le uscite.
+ Se usa un tipo nuovo, scrivi in `c_types!`, in `build.rs`, come si chiama in C.
+ Compila: `build.rs` riscrive `include/risp_module.h`, che va nel commit.
+ Chiamala da `tests/module_tests.c` e provala in `tests/module_tests.rs`.
+ Aggiungila all'elenco di `man/risp-modules.txt`: un test lo confronta con
  l'intestazione.

== I test

I test stanno in `tests/` e girano con il contesto `()`; `tests/perf/` contiene
le misure di tempo, carburante e allocazioni, separate dai test ordinari.

#ref-table(
  columns: (1fr, 1fr),
  header: ([File], [Cosa fissano]),
  [`eval_tests.rs`], [le forme speciali e i loro errori di forma],
  [`handshake.rs`], [`bootstrap_vm` e il limite ai cicli con un host fittizio che misura da sé il carburante; `add-to-list` e simili],
  [`lexical_context.rs`], [catena degli ambienti, `setq`, `let`, scope lessicale, chiusure],
  [`nonlocal_exit_tests.rs`], [`catch`, `condition-case`, `unwind-protect`],
  [`yield_tests.rs`, `fiber_tests.rs`], [sospensione e ripresa],
  [`fuel.rs`], [scope, ricariche, concessioni],
  [`thread_tests.rs`], [`spawn`, atomi, carburante per thread],
  [`backtrace_tests.rs`], [il protocollo dei frame],
  [`lisp_core_compliance_tests.rs`], [comportamenti allineati a Emacs Lisp],
  [`parser_tests.rs`, `lexer_tests.rs`, `reader_tests.rs`], [lettura e token; regressioni del lettore],
  [`source_map_tests.rs`], [posizioni registrate nella `SourceMap`],
  [`stack_safety_tests.rs`, `eval_depth_tests.rs`], [strutture profonde in un processo figlio con stack piccolo; limite di profondità della valutazione],
  [`cons_drop_tests.rs`, `container_drop_tests.rs`, `drop_reentry_tests.rs`], [distruzione iterativa di liste e contenitori, rientri durante il `Drop`],
  [`equality_tests.rs`, `printing_tests.rs`, `syntax_conversion.rs`], [`equal` ed `eq`, stampa, conversioni fra sintassi e dati],
  [`function_aliases.rs`], [simboli che nominano funzioni, alias e cicli di alias],
  [`base_env_tests.rs`, `documentation_tests.rs`, `symbol_tests.rs`], [primitive di base, docstring, proprietà],
  [`json_tests.rs`], [JSON in lettura e scrittura, posizioni degli errori, rifiuti, annidamento, carburante; la misura su 1 MB è un test ignorato da lanciare a parte],
  [`read_print_tests.rs`], [`read`, `prin1-to-string`, giro completo per ogni tipo, rifiuti, profondità],
  [`module_tests.rs`, `module_tests.c`], [un modulo in C compilato, caricato, chiamato da Lisp e scollegato; vuole un compilatore C (`c_compiler.rs`), e senza viene saltato, salvo in CI],
  [`module_manual_tests.rs`], [gli esempi di `man/risp-modules.txt`, compilati ed eseguiti; il suo elenco delle funzioni uguale all'intestazione],
  [`header_tests.rs`], [la copia in `include/` uguale all'intestazione di questa versione],
  [`vector_map_tests.rs`], [primitive di vettori e mappe, copie, ordine delle chiavi, carburante],
  [`kernel_tests.rs`], [la firma di `defkernel` e il significato di ciò che un kernel può usare],
  [`native_kernel_tests.rs`], [con la feature `native-kernels`: codice nativo e interprete danno lo stesso risultato, anche per kernel scritti a caso, compilati e poi riletti; quando si compila, i rifiuti, il carburante, lo stack, i file rovinati],
)

// ===========================================================================
= Appendice
// ===========================================================================

== Glossario

/ Forma: una lista di codice (`LispExp::Form`), letta dal lettore e smistata dal valutatore.
/ Dato: un valore, in particolare una lista di `Cons`.
/ Primitiva: una funzione scritta in Rust e registrata in un `Env`.
/ Kernel: una funzione definita da `defkernel`, con i tipi dei parametri e del risultato; può diventare codice macchina.
/ Unità: un kernel con tutti quelli che usa, compilati insieme.
/ Forma speciale: un costrutto riconosciuto per nome dal valutatore, i cui argomenti non sono valutati in anticipo.
/ Istruzione: una forma di un corpo il cui valore viene scartato; l'unico punto, insieme alle chiamate in coda, in cui una fiber può sospendersi.
/ Posizione di coda: una forma il cui valore è il valore della forma che la contiene; valutata dal trampolino senza far crescere lo stack.
/ Trampolino: il ciclo di `eval` che esegue le chiamate in coda.
/ Carburante: il numero di passi che uno scope può ancora eseguire.
/ Frame (di fiber): la descrizione di un blocco sospeso, cioè di che cosa resta da eseguire.
/ Frame (di backtrace): una voce della pila delle chiamate tenuta dall'host.
/ Modulo in C: una libreria dinamica le cui funzioni diventano funzioni Lisp, finché non viene scollegata.
/ Host: il programma che incorpora l'interprete e fornisce `T: LispContext`.

== Mantenere aggiornato questo manuale

Questo file è pensato per crescere con il codice. Quando cambi l'interprete,
controlla le sezioni che descrivono la parte modificata:

- nuova forma speciale → @valutatore (tabelle delle forme e delle posizioni di
  coda) e @fiber (posizioni di `yield`);
- nuova variante di `EvalError` con condizione propria → @errori;
- nuova primitiva di base o nuovo modulo → @primitive-base;
- nuovo metodo di `LispContext` → @contratto;
- nuova funzione per i moduli in C → @moduli-c, se cambia una regola, e
  `man/risp-modules.txt`, che è scritto per chi li usa;
- nuova forma o primitiva che i kernel possono usare → @kernel, e
  `man/risp-base-index.txt`;
- nuovo stato per thread → @thread;
- comportamento allineato o reso diverso da Emacs → @differenze;
- difetto corretto → aggiorna la descrizione e togli il rimando, poi
  aggiorna la scheda in `doc/todo.txt` come dice la sua Appendice B.

Gli estratti di codice vanno riletti quando cambia la funzione da cui vengono:
sono semplificati, ma ogni riga deve corrispondere a una riga del sorgente.

I diagrammi usano gli aiuti di `style.typ`: `canvas`, `node`, `arrow`, `carrow`,
`segment`, `group`, `note` e, per le sequenze, `lane`, `msg`, `self-msg` e
`seq-note`; le tabelle di riferimento usano `ref-table`. Le coordinate sono in
centimetri dall'angolo in alto a sinistra del riquadro; `node` riceve il
#emph[centro] della casella, `group` il suo angolo in alto a sinistra. Dopo ogni
modifica conviene compilare e guardare le pagine: Typst segnala gli errori di
sintassi, non le etichette che si sovrappongono.
