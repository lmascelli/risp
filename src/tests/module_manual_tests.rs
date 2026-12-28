//! The manual page of modules: what it shows is compiled and evaluated here,
//! and what the header and Lisp have is in it.
#[cfg(test)]
mod tests {
    use crate::module::{HEADER, MANUAL, install};
    use crate::tests::c_compiler::{Built, build};
    use crate::{Env, LispExp, Parser, ParserError, eval, form_to_data, setup_base_env};
    use std::collections::BTreeSet;
    use std::path::PathBuf;
    use std::sync::Arc;

    /// What the page sets apart, eight columns to the right of its margin.
    fn examples() -> Vec<String> {
        let mut examples = vec![String::new()];
        for line in MANUAL.lines() {
            let example = examples.last_mut().expect("there is always one");
            match line.strip_prefix("        ") {
                Some(line) => *example += &format!("{line}\n"),
                None if line.is_empty() => *example += "\n",
                None => examples.push(String::new()),
            }
        }
        let trimmed = examples.iter().map(|example| example.trim().to_string());
        trimmed.collect()
    }

    /// The modules of the page: each begins with the name of its file. `None`
    /// without a C compiler.
    fn modules() -> Option<Vec<Built>> {
        let named = |example: String| {
            let (name, _) = example.strip_prefix("/* ")?.split_once(".c */\n")?;
            Some((name.to_string(), example))
        };
        let sources = examples().into_iter().filter_map(named);
        sources
            // As a file: Clang warns of a last line that does not end.
            .map(|(name, source)| build(&name, &(source + "\n"), HEADER, &[]))
            .collect()
    }

    /// An interpreter that finds modules in DIRECTORIES.
    fn lisp(directories: Vec<PathBuf>) -> Arc<Env<()>> {
        let env = Env::new_root();
        setup_base_env(env.clone());
        // SAFETY: only `build` writes there.
        unsafe { install(&env, move |_, _| directories.clone()) };
        env
    }

    #[test]
    fn the_examples_compile_and_give_what_the_page_says() {
        let Some(modules) = modules() else {
            return;
        };
        let env = lisp(
            modules
                .iter()
                .map(|built| built.directory.clone())
                .collect(),
        );
        let run = |form: &LispExp<()>| {
            eval(form, env.clone(), &()).unwrap_or_else(|why| panic!("{form:?}: {why:?}"))
        };
        let mut compared = 0;
        for example in examples().iter().filter(|text| text.starts_with('(')) {
            let mut reader = Parser::new(example);
            let mut last = LispExp::nil();
            loop {
                match reader.next() {
                    Ok(LispExp::Symbol(arrow)) if arrow.as_str() == "=>" => {
                        let said = form_to_data::<()>(&reader.next().expect("a value"));
                        assert_eq!(format!("{last:?}"), format!("{said:?}"), "in\n{example}");
                        compared += 1;
                    }
                    Ok(form) => last = run(&form),
                    Err(ParserError::VoidExp) => break,
                    Err(why) => panic!("{why:?} in\n{example}"),
                }
            }
        }
        // The page loads each of them, and at the end it has them unloaded.
        assert!(modules.len() > 6 && compared > 3 * modules.len());
        let left = Parser::new("(module-list)").next().expect("it reads");
        assert_eq!(run(&left), LispExp::nil());
    }

    #[test]
    fn the_page_lists_what_the_header_gives() {
        let (_, reference) = MANUAL
            .split_once("\nTHE FUNCTIONS IN C\n")
            .expect("it is there");
        let listed: BTreeSet<&str> = reference
            .lines()
            .take_while(|line| line.is_empty() || line.starts_with(' '))
            .filter_map(|line| line.strip_prefix("        ")?.split("  ").next())
            .filter(|name| !name.is_empty())
            .collect();
        let functions = HEADER.lines().filter_map(|line| {
            let (declared, _) = line.strip_prefix("static inline ")?.split_once('(')?;
            declared.rsplit([' ', '*']).next()
        });
        let macros = HEADER.lines().filter_map(|line| {
            let name = line.strip_prefix("#define ")?.split([' ', '(']).next()?;
            // For the header itself, and for what it defines.
            let own = ["RISP_MODULE_H", "RISP_EXTERN", "RISP_EXPORT"];
            (!own.contains(&name)).then_some(name)
        });
        assert_eq!(listed, functions.chain(macros).collect());
    }

    #[test]
    fn the_page_has_the_functions_that_lisp_loads_modules_with() {
        let env = lisp(Vec::new());
        for name in ["module-load", "module-unload", "module-list"] {
            let Some(LispExp::Native(native)) = env.get_function(name) else {
                panic!("{name} is a function");
            };
            let call = crate::base::documented_call(&native.doc);
            assert!(MANUAL.contains(&format!("\n    ({call})\n")), "({call})");
        }
    }

    /// The layout of the pages of rsedit, which shows this one with its own.
    #[test]
    fn the_page_is_laid_out_as_rsedit_reads_them() {
        assert!(MANUAL.starts_with("NAME\n    risp-modules - "));
        for line in MANUAL.lines() {
            let heading = |letter: char| matches!(letter, 'A'..='Z' | '0'..='9' | ' ');
            assert!(
                line.is_empty() || line.starts_with("    ") || line.chars().all(heading),
                "neither a heading nor text: {line:?}"
            );
            assert!(
                line.chars().count() <= 78 && line.trim_end() == line,
                "{line:?}"
            );
        }
    }
}
