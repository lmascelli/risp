//! The index in `man/`, the calls in the docstrings and what is really
//! installed have to agree: nothing else would notice one falling behind.
#[cfg(test)]
mod tests {
    use crate::native::Registry;
    use crate::{
        BASE_FUNCTION_INDEX, Env, EvalError, LispExp, Parser, call_callable, eval, setup_base_env,
    };
    use std::collections::BTreeSet;
    use std::sync::Arc;

    fn base() -> Arc<Env<()>> {
        let env = Env::new_root();
        setup_base_env(env.clone());
        env
    }

    fn strings(source: &str, env: &Arc<Env<()>>) -> Vec<String> {
        let form = Parser::new(source).next().expect("the source reads");
        let value = eval(&form, env.clone(), &()).expect("the source evaluates");
        let (items, _) = value.split_list();
        items.iter().map(crate::lisp_display).collect()
    }

    /// The names the index lists: functions, macros and special forms. An
    /// entry is indented by eight columns, its description by more.
    fn listed() -> [Vec<String>; 3] {
        let mut names = [Vec::new(), Vec::new(), Vec::new()];
        let mut kind = 0;
        for line in BASE_FUNCTION_INDEX.lines() {
            match line {
                "MACROS" => kind = 1,
                "SPECIAL FORMS" => kind = 2,
                "ARGUMENTS AND VALUES" => break,
                _ => {}
            }
            if let Some(entry) = line.strip_prefix("        ")
                && !entry.starts_with(' ')
            {
                let name = entry
                    .split_whitespace()
                    .next()
                    .expect("an entry has a name");
                names[kind].push(name.to_string());
            }
        }
        names
    }

    fn assert_same_names(what: &str, listed: &[String], installed: &[String]) {
        let set = |names: &[String]| names.iter().cloned().collect::<BTreeSet<_>>();
        let (page, code) = (set(listed), set(installed));
        assert_eq!(page.len(), listed.len(), "the index lists one {what} twice");
        assert_eq!(
            code.difference(&page).collect::<Vec<_>>(),
            Vec::<&String>::new(),
            "each {what} should be in man/risp-base-index.txt"
        );
        assert_eq!(
            page.difference(&code).collect::<Vec<_>>(),
            Vec::<&String>::new(),
            "the index lists as a {what} something that is none"
        );
    }

    #[test]
    fn the_index_lists_every_base_function_and_macro_and_nothing_else() {
        let env = base();
        let [functions, macros, _] = listed();
        assert_same_names("function", &functions, &env.function_names());
        assert_same_names("macro", &macros, &env.macro_names());
    }

    #[test]
    fn what_the_index_calls_a_special_form_is_one() {
        let env = base();
        for name in &listed()[2] {
            assert_eq!(env.get_function(name), None, "{name} is a function");
            assert_eq!(env.get_macro(name), None, "{name} is a macro");
            // The evaluator knows the name: whatever a call without
            // arguments does, it does not look for a function.
            let form = Parser::new(&format!("({name})")).next().unwrap();
            let outcome = eval(&form, env.clone(), &());
            assert!(
                !matches!(outcome, Err(EvalError::UndefinedFunction(_))),
                "{name} is no special form"
            );
        }
    }

    #[test]
    fn the_evaluator_knows_the_special_forms_the_index_lists() {
        let mut listed = listed()[2].clone();
        listed.sort();
        let mut known = crate::eval::SPECIAL_FORMS.map(String::from).to_vec();
        known.sort();
        assert_eq!(listed, known, "SPECIAL_FORMS in eval.rs and the index");
    }

    #[test]
    fn the_index_counts_what_it_lists() {
        let [functions, macros, special] = listed();
        let flat = BASE_FUNCTION_INDEX.split_whitespace().collect::<Vec<_>>();
        let counts = format!(
            "There are {} base function names, including aliases, {} macros and {} special \
             form names",
            functions.len(),
            macros.len(),
            special.len()
        );
        assert!(flat.join(" ").contains(&counts), "expected: {counts}");
    }

    #[test]
    fn every_base_docstring_begins_with_its_call() {
        let env = base();
        for name in env.function_names().iter().chain(&env.macro_names()) {
            let doc = strings(&format!("(list (function-doc '{name}))"), &env).remove(0);
            let line = doc.lines().next().unwrap_or_default();
            assert!(
                line.starts_with(&format!("({name} ")) && line.contains("): ")
                    || line.starts_with(&format!("({name}): ")),
                "{name}: {line:?}"
            );
        }
    }

    /// The call a docstring begins with is what `function-arglist` reports,
    /// so the number of arguments it shows has to be the one accepted.
    #[test]
    fn a_primitive_refuses_the_calls_its_docstring_does_not_allow() {
        // These have always ignored the arguments past the ones they use.
        const LENIENT: [&str; 6] = [
            "all-functions",
            "all-macros",
            "all-variables",
            "eval",
            "eval-string",
            "eval-string-safe",
        ];
        let env = base();
        let refuses = |name: &str, count: usize| {
            let args = vec![LispExp::nil(); count];
            let called = call_callable(&LispExp::symbol(name.into()), &args, env.clone(), &());
            matches!(called, Err(EvalError::WrongNumberOfArguments { .. }))
        };
        let mut wrong = Vec::new();
        let mut lenient = Vec::new();
        for name in env.function_names() {
            let call = strings(&format!("(function-arglist '{name})"), &env);
            let rest = call.iter().any(|argument| argument == "&rest");
            let names = |arguments: &[String]| {
                arguments
                    .iter()
                    .filter(|name| !name.starts_with('&'))
                    .count()
            };
            let marker = call.iter().position(|argument| argument.starts_with('&'));
            let required = marker.unwrap_or(call.len());
            if required > 0 && !refuses(&name, required - 1) {
                wrong.push(format!("{name} accepts fewer arguments than {call:?}"));
            }
            if !rest && !refuses(&name, names(&call) + 1) {
                lenient.push(name);
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
        assert_eq!(lenient, LENIENT, "what accepts more than it documents");
    }

    #[test]
    fn function_arglist_reads_a_primitives_documented_call() {
        let env = base();
        let arglist = |name: &str| strings(&format!("(function-arglist '{name})"), &env);
        assert_eq!(arglist("nth"), ["N", "LIST"]);
        assert_eq!(arglist("last"), ["LIST", "&optional", "N"]);
        assert_eq!(arglist("vector"), ["&rest", "OBJECTS"]);
        assert!(arglist("all-functions").is_empty());
    }

    #[test]
    fn a_host_registers_its_own_primitives_as_risp_does() {
        fn answer(
            args: &[LispExp<()>],
            _env: Arc<Env<()>>,
            ctx: &(),
        ) -> Result<LispExp<()>, EvalError<()>> {
            crate::arity_between(args, 0, 1)?;
            crate::native::charge(ctx, 1)?;
            Ok(LispExp::number(42.0))
        }
        let env = base();
        Registry::new(&env).function("answer", answer, "(answer &optional TO): Return 42.");
        assert_eq!(strings("(list (answer) (answer 'all))", &env), ["42", "42"]);
        assert_eq!(
            strings("(function-arglist 'answer)", &env),
            ["&optional", "TO"]
        );
        // A primitive documented some other way has no call to read.
        env.set_function(
            "plain".into(),
            LispExp::primitive(answer, Some("Return 42.".into())),
        );
        assert!(strings("(function-arglist 'plain)", &env).is_empty());
    }
}
