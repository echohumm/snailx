import! {
    default::Default
}
use crate::parser::EMPTY_STR;
use direct::argc_argv;

/// A parser that does not index program arguments. Requires reparsing all arguments on every
/// access, causing great slowdowns. Does not allocate.
///
/// **Unfinished:** this currently only captures `argc`/`argv`; it does not implement
/// [`Parser`](crate::parser::Parser) yet, so it can't parse anything.
#[allow(dead_code)]
pub struct NonIndexingParser {
    // program name. empty = None. this is the only state we can store as no allocation is required.
    prog: &'static str,
    // we cache argc and argv so we don't have to repeatedly access them, at least
    argc: u32,
    argv: *const *const u8
}

impl Default for NonIndexingParser {
    fn default() -> NonIndexingParser {
        NonIndexingParser::new()
    }
}

impl NonIndexingParser {
    /// Creates a new `NonIndexingParser`.
    #[must_use]
    #[inline]
    pub fn new() -> NonIndexingParser {
        let (argc, argv) = argc_argv();
        NonIndexingParser { prog: EMPTY_STR, argc, argv }
    }
}
