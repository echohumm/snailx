#[cfg(feature = "alloc")] extern crate alloc;

#[cfg(feature = "alloc")] use alloc::vec::Vec;

use {
    crate::{CStr, helpers::try_to_str, iter::len},
    core::{
        fmt::{Display, Formatter, Result as FmtResult},
        iter::{ExactSizeIterator, Iterator},
        option::Option::{self, None, Some},
        str::Utf8Error
    }
};

// TODO: less bad
mod inner;

pub use self::inner::{OptRule, Parser, ParserBuilder};

// indicator of the start of a short, two for a long argument
const INDICATOR: char = '-';
const EMPTY_STR: &str = "";

#[derive(Clone, Debug, PartialEq, Eq)]
/// An error which can occur while parsing arguments.
pub enum Error {
    /// An argument contained invalid UTF-8.
    InvalidStr(usize, Utf8Error),
    /// Parsing was successful, but by the end there were too few or too many positionals.
    WrongPositionalCount(usize),
    /// The contained required options were missing.
    MissingRequired(Vec<&'static str>),
    /// If attempting to access an option, it has no values; it was used as a flag. If attempting to
    /// access a named positional, there was no value at the correlated index.
    NoValue,
    /// The requested option was not specified.
    ///
    /// This should be handled
    NotFound,
    /// An option was given that no rule describes. Contains the whole argument as it was written
    /// (`--vrbose`, `--foo=bar`, or, for a bundle of shorts like `-vx`, the whole bundle).
    /// Can be turned off with [`ParserBuilder::set_allow_unknown`].
    UnknownOption(&'static str)
}

impl Display for Error {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        match self {
            Error::InvalidStr(n, e) => {
                write!(f, "argument {} contains invalid utf8: {}", n, e)
            }
            Error::WrongPositionalCount(n) => {
                write!(f, "incorrect positional count: {}", n)
            }
            #[cfg(feature = "alloc")]
            Error::MissingRequired(o) => {
                write!(f, "missing required options: {}", o.join(", "))
            }
            Error::NoValue => {
                write!(f, "option or positional has no value")
            }
            Error::NotFound => {
                write!(
                    f,
                    "DEBUG: you probably didn't mean to print this. NotFound should be handled,
                 or the option should be marked as required."
                )
            }
            Error::UnknownOption(o) => {
                write!(f, "option {} is not valid", o)
            }
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::InvalidStr(_, e) => Some(e),
            _ => None
        }
    }
}

/// An iterator over the values of an option.
pub struct OptValues {
    cur: *const *const u8,
    end: *const *const u8,
    offset: usize
}

impl OptValues {
    /// Gets the element at index `i`, or `None` if the index is out-of-bounds. This does _not_
    /// consume elements like `nth`.
    #[must_use]
    #[inline]
    pub fn get(&self, i: usize) -> Option<CStr<'static>> {
        if self.len() > i { Some(unsafe { self.get_unchecked(i) }) } else { None }
    }

    /// Gets the element at index `i`. This does _not_ consume elements.
    ///
    /// # Safety
    ///
    /// The caller must ensure the element at index `i` exists and is in bounds.
    #[must_use]
    #[inline]
    pub unsafe fn get_unchecked(&self, i: usize) -> CStr<'static> {
        #[allow(clippy::cast_ptr_alignment)]
        self.cur.add(i).cast::<CStr<'static>>().read()
    }
}

impl Iterator for OptValues {
    type Item = &'static str;

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn next(&mut self) -> Option<&'static str> {
        if self.cur == self.end {
            return None;
        }
        let p = self.cur;
        self.cur = unsafe { self.cur.add(1) };

        try_to_str(unsafe { p.read().add(self.offset) })
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn size_hint(&self) -> (usize, Option<usize>) {
        // this is probably cheaper than checking with an if statement whether offset > 0 and using
        // (1, Some(1)) in that case, so this works.
        let len = unsafe { len(self.cur, self.end) };
        (len, Some(len))
    }

    // TODO: other methods. default implementations should suck for this but i don't feel like
    //  implementing them rn
}

impl ExactSizeIterator for OptValues {
    fn len(&self) -> usize {
        unsafe { len(self.cur, self.end) }
    }
}
