#[cfg(test)]
mod tests {
    use crate::{Env, EvalError, LispContext, LispExp, Parser, eval};
    use std::sync::Arc;

    fn eval_str(
        source: &str,
        env: Arc<Env<()>>,
        ctx: &mut (),
    ) -> Result<LispExp<()>, EvalError<()>> {
        let mut parser = Parser::new(source);
        let exp = parser.next().unwrap();
        eval(&exp, env, ctx)
    }

    #[test]
    fn test_env_hierarchical_resolution() {
        let root_env = Env::<()>::new_root();
        root_env.set_variable("global_var".into(), LispExp::number(100.0));

        let child_env = Env::<()>::new_child(&root_env);
        child_env.set_variable("local_var".into(), LispExp::number(42.0));

        assert_eq!(
            child_env.get_variable("local_var"),
            Some(LispExp::number(42.0))
        );

        assert_eq!(
            child_env.get_variable("global_var"),
            Some(LispExp::number(100.0))
        );

        assert_eq!(root_env.get_variable("local_var"), None);
    }

    #[test]
    fn test_env_update_variable_crawling() {
        let root_env = Env::<()>::new_root();
        root_env.set_variable("counter".into(), LispExp::number(1.0));

        let child_env = Env::<()>::new_child(&root_env);

        let found_and_updated = child_env.update_variable("counter", LispExp::number(2.0));

        assert!(
            found_and_updated,
            "Should have found 'counter' in the parent chain"
        );

        assert!(!child_env.binds_variable_here("counter"));

        assert_eq!(root_env.get_variable("counter"), Some(LispExp::number(2.0)));
    }

    #[test]
    fn test_eval_if_special_form_lazy_evaluation() {
        let root_env = Env::<()>::new_root();
        let mut ctx = ();

        root_env.set_variable("x".into(), LispExp::number(0.0));
        root_env.set_variable("nil".into(), LispExp::form(vec![]));

        let true_exp = "(if 1 (setq x 10) (setq x 99))";
        eval_str(true_exp, root_env.clone(), &mut ctx).unwrap();
        assert_eq!(root_env.get_variable("x"), Some(LispExp::number(10.0)));

        let false_exp = "(if nil (setq x 50) (setq x -5))";
        eval_str(false_exp, root_env.clone(), &mut ctx).unwrap();
        assert_eq!(root_env.get_variable("x"), Some(LispExp::number(-5.0)));
    }

    #[test]
    fn test_eval_setq_shadowing_fix() {
        let root_env = Env::<()>::new_root();
        let mut ctx = ();

        root_env.set_variable("shared_val".into(), LispExp::number(5.0));
        let child_env = Env::<()>::new_child(&root_env);

        let setq_exp = "(setq shared_val 99)";
        eval_str(setq_exp, child_env.clone(), &mut ctx).unwrap();

        // `setq` updates the nearest existing binding instead of creating a local shadow.
        assert_eq!(
            root_env.get_variable("shared_val"),
            Some(LispExp::number(99.0))
        );
        assert!(!child_env.binds_variable_here("shared_val"));
    }

    #[test]
    fn test_eval_let_creates_isolated_scope() {
        let root_env = Env::<()>::new_root();
        let mut ctx = ();

        root_env.set_variable("a".into(), LispExp::number(1.0));

        let let_exp = "(let ((a 10)) a)";
        let result = eval_str(let_exp, root_env.clone(), &mut ctx).unwrap();

        assert_eq!(result, LispExp::number(10.0));
        assert_eq!(root_env.get_variable("a"), Some(LispExp::number(1.0)));
    }

    #[test]
    fn test_lexical_vs_dynamic_scoping() {
        let root_env = Env::<()>::new_root();
        let mut ctx = ();

        eval_str("(setq x 10)", root_env.clone(), &mut ctx).unwrap();

        eval_str("(defun get-x () x)", root_env.clone(), &mut ctx).unwrap();

        let result = eval_str("(let ((x 99)) (get-x))", root_env.clone(), &mut ctx).unwrap();

        // Lexical scope returns the definition-time value 10, not the caller's shadow 99.
        assert_eq!(result, LispExp::number(10.0));
    }

    pub fn primitive_funcall<T: LispContext>(
        args: &[LispExp<T>],
        env: Arc<Env<T>>,
        ctx: &T,
    ) -> Result<LispExp<T>, EvalError<T>> {
        if args.is_empty() {
            return Err(EvalError::WrongNumberOfArguments {
                expected: 1,
                got: 0,
            });
        }

        let func_obj = &args[0];
        let func_args = &args[1..];

        match func_obj {
            LispExp::Lambda(lambda) => {
                if lambda.params.len() != func_args.len() {
                    return Err(EvalError::WrongNumberOfArguments {
                        expected: lambda.params.len(),
                        got: func_args.len(),
                    });
                }
                let call_frame = Env::new_child(&lambda.env);
                for (i, param_name) in lambda.params.iter().enumerate() {
                    call_frame.set_variable(param_name.to_string(), func_args[i].clone());
                }

                if lambda.body.is_empty() {
                    return Ok(LispExp::symbol("nil".into()));
                } else {
                    for exp in &lambda.body[0..lambda.body.len() - 1] {
                        eval(exp, call_frame.clone(), ctx)?;
                    }
                    eval(
                        lambda
                            .body
                            .last()
                            .expect("Failed to get the last expression in the function call"),
                        call_frame,
                        ctx,
                    )
                }
            }
            LispExp::Primitive {
                pointer: func,
                doc: _,
            } => func(func_args, env, ctx),
            _ => Err(EvalError::UncorrectFunctionDefinition),
        }
    }

    #[test]
    fn test_upward_funarg_closure_capture() {
        let root_env = Env::<()>::new_root();
        let mut ctx = ();
        root_env.set_function(
            "funcall".into(),
            LispExp::primitive(primitive_funcall, None),
        );

        // The returned lambda captures the factory's local `secret` binding.
        let factory_code = "
            (defun make-closure () 
                (let ((secret 42)) 
                    (lambda () secret)))
        ";
        eval_str(factory_code, root_env.clone(), &mut ctx).unwrap();

        eval_str(
            "(setq my-closure (make-closure))",
            root_env.clone(),
            &mut ctx,
        )
        .unwrap();

        // Calling the closure after the factory returns must retain the captured scope.
        let result = eval_str("(funcall my-closure)", root_env.clone(), &mut ctx).unwrap();

        assert_eq!(result, LispExp::number(42.0));
    }

    #[test]
    fn setq_creates_an_unbound_variable_in_root() {
        let root = Env::<()>::new_root();
        let child = Env::new_child(&root);
        let mut ctx = ();

        let result = eval_str("(setq fresh 42)", child.clone(), &mut ctx).unwrap();

        assert_eq!(result, LispExp::number(42.0));
        assert_eq!(root.get_variable("fresh"), Some(LispExp::number(42.0)),);
        assert!(!child.binds_variable_here("fresh"));
    }

    #[test]
    fn setq_inside_function_preserves_a_new_global() {
        let root = Env::<()>::new_root();
        let mut ctx = ();

        eval_str(
            "(defun initialize-state () (setq fresh 42))",
            root.clone(),
            &mut ctx,
        )
        .unwrap();

        eval_str("(initialize-state)", root.clone(), &mut ctx).unwrap();

        assert_eq!(root.get_variable("fresh"), Some(LispExp::number(42.0)),);
    }

    #[test]
    fn setq_inside_let_preserves_a_new_global() {
        let root = Env::<()>::new_root();
        let mut ctx = ();

        eval_str(
            "(let ((local 7)) (setq fresh local))",
            root.clone(),
            &mut ctx,
        )
        .unwrap();

        assert_eq!(root.get_variable("fresh"), Some(LispExp::number(7.0)),);
        assert_eq!(root.get_variable("local"), None);
    }

    #[test]
    fn setq_updates_the_nearest_local_binding() {
        let root = Env::<()>::new_root();
        root.set_variable("x".into(), LispExp::number(1.0));
        let mut ctx = ();

        let result = eval_str("(let ((x 10)) (setq x 20) x)", root.clone(), &mut ctx).unwrap();

        assert_eq!(result, LispExp::number(20.0));
        assert_eq!(root.get_variable("x"), Some(LispExp::number(1.0)),);
    }

    #[test]
    fn a_scope_names_its_parent_and_a_root_has_none() {
        let root = Env::<()>::new_root();
        let child = Env::new_child(&root);
        assert!(root.parent().is_none());
        assert!(Arc::ptr_eq(child.parent().unwrap(), &root));
    }

    #[test]
    fn a_closure_built_by_the_host_binds_all_its_kinds_of_parameter() {
        let root = Env::<()>::new_root();
        crate::setup_base_env(root.clone());
        let body = vec![Parser::new("(list a b more)").next().unwrap()];
        let lambda = crate::Lambda::new(vec!["a".into()], body, root.clone())
            .with_optionals(vec!["b".into()])
            .with_rest("more".into())
            .with_doc(Arc::new("Three kinds.".into()));
        assert_eq!(
            lambda.doc.as_deref().map(String::as_str),
            Some("Three kinds.")
        );
        let closure = LispExp::lambda(lambda);
        let call = |args: &[LispExp<()>]| crate::call_callable(&closure, args, root.clone(), &());
        let printed = |value: LispExp<()>| crate::lisp_display(&value);
        assert_eq!(
            call(&[LispExp::number(1.0)]).map(printed),
            Ok("(1 nil nil)".to_string())
        );
        assert_eq!(
            call(&[1.0, 2.0, 3.0, 4.0].map(LispExp::number)).map(printed),
            Ok("(1 2 (3 4))".to_string())
        );
    }
}
