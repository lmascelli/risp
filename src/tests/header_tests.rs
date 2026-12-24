//! `risp_module.h` is written by `build.rs`: see there.
#[cfg(test)]
mod tests {
    use crate::module::HEADER;

    /// The repository carries a copy, for who writes a module without risp.
    #[test]
    fn the_copy_in_include_is_the_header_of_this_version() {
        let copy = concat!(env!("CARGO_MANIFEST_DIR"), "/include/risp_module.h");
        let copied = std::fs::read_to_string(copy).expect("the copy is there");
        assert!(
            copied == HEADER,
            "{copy} is not what src/module says. A build writes it when its target directory is \
             in that of risp; from any other, copy {}/risp_module.h",
            env!("OUT_DIR")
        );
    }

    #[test]
    fn no_line_of_the_header_is_too_long() {
        for line in HEADER.lines() {
            assert!(line.len() < 80, "{} columns: {line}", line.len());
        }
    }
}
