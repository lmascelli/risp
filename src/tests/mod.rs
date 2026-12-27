#[cfg(test)]
mod aset_tests;
mod tests {
    impl crate::LispContext for () {
        fn consume_fuel(&self, _amount: u32) -> Result<(), crate::EvalError<()>> {
            Ok(())
        }

        fn log_diagnostic(&self, _msg: &str) {}
    }
}

mod backtrace_tests;
mod base_env_tests;
mod c_compiler;
mod cons_drop_tests;
mod container_drop_tests;
mod documentation_tests;
mod drop_reentry_tests;
mod emacs_names_tests;
mod env_table_tests;
mod equality_tests;
mod eval_depth_tests;
mod eval_tests;
mod fiber_tests;
mod fuel;
mod function_aliases;
mod handshake;
mod hash_table_tests;
mod header_tests;
mod index_tests;
mod json_tests;
mod kernel_tests;
mod lexer_tests;
mod lexical_context;
mod lisp_core_compliance_tests;
mod macro_cache_tests;
mod module_manual_tests;
mod module_tests;
#[cfg(feature = "native-kernels")]
mod native_kernel_tests;
mod nonlocal_exit_tests;
mod parser_tests;
mod perf;
mod prelude_tests;
mod prepared_tests;
mod primitive_library_tests;
mod printing_tests;
mod read_print_tests;
mod reader_tests;
mod source_map_tests;
mod stack_safety_tests;
mod symbol_tests;
mod syntax_conversion;
mod thread_tests;
mod vector_map_tests;
mod yield_tests;
