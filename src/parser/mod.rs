#[cfg(feature = "alloc")] extern crate alloc;
#[cfg(feature = "alloc")] use alloc::vec::Vec;

use crate::{CStr, helpers::try_to_str, iter::len};
import! {
    {
        iter::{Iterator, ExactSizeIterator},
        option::Option::{Some, None, self},
        result::Result,
        str::Utf8Error,
    }
}

#[cfg(feature = "indexing_parser")]
/// A parser which indexes arguments, but requires allocation, and all related datatypes.
pub mod indexing;
#[cfg(feature = "non_indexing_parser")]
/// A parser which doesn't index arguments or allocate, but requires redundant work, and all related
/// datatypes.
pub mod non_indexing;

// indicator of the start of a short, two for a long argument
#[cfg(feature = "indexing_parser")]
const INDICATOR: char = '-';
const EMPTY_STR: &str = "";

/// A trait for argument parsers. Particularly, for accessing parsed arguments.
pub trait Parser {
    /// Returns program name if detected by `is_first_prog` during `parse`.
    /// Otherwise `None`.
    #[must_use]
    fn prog_name(&self) -> Option<&'static str>;

    /// Returns the number of positional arguments parsed.
    #[must_use]
    fn positional_count(&self) -> usize;

    /// Returns the `n`th positional argument, or `None` if it does not exist.
    #[must_use]
    fn positional(&self, n: usize) -> Option<&'static str>;

    /// Returns a slice of all indexed positionals.
    #[must_use]
    fn positionals(&self) -> &[&'static str];

    /// Returns `true` if an option with `name` was present.
    ///
    /// Note: this treats options with attached values as flags.
    fn flag(&self, name: &'static str) -> bool;

    /// Returns an iterator over values for `name` if any.
    ///
    /// # Errors
    ///
    /// - <code>Err([Error::NotFound])</code> if no positional has the given name.
    /// - <code>Err([Error::NoValue])</code> if there is no value at the positional index correlated
    ///   with the given name.
    fn option(&self, name: &'static str) -> Result<OptValues, Error>;

    /// Returns a single value identified as `name`. If several are present, this will return the
    /// first.
    ///
    /// This method is functionally the same as calling `.first()` on the result of
    /// [`Parser::option`].
    ///
    /// # Errors
    ///
    /// - <code>Err([Error::NotFound])</code> if no positional has the given name.
    /// - <code>Err([Error::NoValue])</code> if there is no value at the positional index correlated
    ///   with the given name.
    fn value(&self, name: &'static str) -> Result<&'static str, Error> {
        self.option(name).and_then(|mut s| s.next().ok_or(Error::NoValue))
    }
}

#[derive(Debug, PartialEq, Eq)]
/// An error which can occur while parsing arguments.
pub enum Error {
    /// An argument contained invalid UTF-8.
    InvalidStr(usize, Utf8Error),
    /// Parsing was successful, but by the end there were too few or too many positionals.
    WrongPositionalCount(usize),
    #[cfg(feature = "alloc")]
    /// The contained required options were missing.
    MissingRequired(Vec<&'static str>),
    /// If attempting to access an option, it has no values; it was used as a flag. If attempting to
    /// access a named positional, there was no value at the correlated index.
    NoValue,
    /// If attempting to access an option, it was not specified. If attempting to access a named
    /// positional, the name was not found.
    NotFound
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
