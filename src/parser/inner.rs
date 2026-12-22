use {
    crate::{
        CStr,
        direct::argc_argv,
        helpers::try_to_str,
        parser::{EMPTY_STR, Error, INDICATOR, OptValues}
    },
    alloc::{boxed::Box, collections::BTreeMap, vec::Vec},
    core::{
        clone::Clone,
        cmp::min,
        default::Default,
        fmt::{Debug, Formatter, Result as FmtRes},
        hint::unreachable_unchecked,
        iter::Iterator,
        marker::Copy,
        mem::transmute,
        ops::{Fn, RangeBounds, RangeInclusive},
        option::Option::{self, None, Some},
        ptr::{self, null},
        result::Result::{self, Err, Ok},
        slice,
        write,
        writeln
    },
    std::collections::HashMap
};

// 1. (2 but 1 cause easy) helptext (usage() built from optrules)
//
// 2. (3) miri + fuzzing
//
// 3. (1) negative positionals, treat -5 as a positional when no rule uses 5 as a short

macro_rules! tri {
    (str:$i:ident $e:expr) => {
        match $e {
            Ok(val) => val,
            Err(err) => return Err(Error::InvalidStr($i, err))
        }
    };
    (opt_err:$e:expr,$err:expr) => {
        match $e {
            Some(val) => val,
            None => return Err($err)
        }
    };
    (unrp $e:expr) => {
        match $e {
            Some(val) => val,
            None => unreachable_unchecked()
        }
    };
}

fn null_slice() -> *const [*const u8] {
    ptr::slice_from_raw_parts(null(), 0)
}

/// A parser that indexes program arguments for fast, named access.
///
/// Parses once and stores results for fast lookup. Allocates per argument kind.
///
/// # Terminology
///
/// - A *rule* ([`OptRule`]) describes one option the parser recognizes.
/// - A *flag* is an option whose rule takes no values (`val_count` is zero), like `--verbose`.
/// - An *option with values* is an option whose rule takes one or more values, like `--output
///   file`.
/// - A *positional* is any argument that is not an option or the value of one.
///
/// Everything you look up by name (flags, options, and [`was_specified`](Parser::was_specified))
/// uses the *rule's name*, not its long or short form. Positionals are looked up by index, or by a
/// name registered with [`ParserBuilder::push_positional_name`].
///
/// # Syntax
///
/// - `--long`, `--long value`, and `--long=value` for long options, and `-s`, `-s value`, and
///   `-svalue` for short ones. Shorts can be bundled (`-vq`); a short that takes a value ends the
///   bundle (`-vn5`).
/// - `--` ends option parsing. Everything after it is a positional.
/// - A lone `-` is a positional.
/// - A value may start with `-` (`-n -1`), unless it is itself one of the parser's options (or
///   `--`). In that case the option is considered to be missing its value; attach the value instead
///   (`-n-v`, `--count=-v`).
/// - An option with several values takes up to `val_count` following arguments, stopping early at
///   the first argument that is an option.
///
/// # Heap memory usage (approx., 64-bit):
/// - Positional arguments: stored as &str in a Vec, ~16 bytes per positional plus amortized `Vec`
///   capacity.
/// - Options: stored in a BTreeMap keyed by rule name, ~80–120 bytes per present option.
/// - Named positionals: stored in a HashMap<&'static str, usize>, ~24–40 bytes per named entry.
///
/// Additionally, the temporary HashMap used during `parse` to determine whether required arguments
/// were found adds roughly ~24 bytes per *required* option. Actual numbers depend on target pointer
/// width, allocator, etc. If you need low memory usage, benchmark to determine actual memory usage
/// first.
pub struct Parser {
    // program name. empty = None
    prog: &'static str,
    // map correlating option names to their values. BTreeMap for its auto-sorting properties,
    // since HashMap leads to terrible Debug output.
    option_index: BTreeMap<&'static str, Argument>,
    // the values of positionals. elem 0 = first positional, elem 1 = second, etc.
    positionals: Vec<&'static str>,
    // map correlating the names of named positionals to their indexes.
    positional_names: HashMap<&'static str, usize>,
    // whether options that match no rule are ignored (true) or an error (false)
    allow_unknown: bool,
    // names of all rules, so flag()/option() can catch typos. debug builds only, so release
    // builds carry no extra state.
    #[cfg(debug_assertions)]
    known: Vec<&'static str>
}

/// A builder for a [`Parser`].
///
/// Holds all configuration values and, upon being built, creates a `Parser` and calls
/// [`parse`](Parser::parse) with the contained configuration values.
pub struct ParserBuilder {
    rules: Vec<OptRule>,
    positional_range: RangeInclusive<usize>,
    positional_names: Vec<(&'static str, usize)>,
    first_prog_check: Box<dyn Fn(&'static str) -> bool>,
    allow_multiple_short_vals: bool,
    allow_unknown: bool
}

impl Default for ParserBuilder {
    fn default() -> Self {
        ParserBuilder::new()
    }
}

impl ParserBuilder {
    /// Creates a new [`ParserBuilder`].
    #[must_use]
    #[inline]
    pub fn new() -> ParserBuilder {
        ParserBuilder {
            rules: Vec::new(),
            positional_range: 0..=usize::MAX,
            positional_names: Vec::new(),
            first_prog_check: Box::new(|_| true),
            allow_multiple_short_vals: false,
            allow_unknown: false
        }
    }

    // setters/pushers

    /// Sets the rules that describe recognized options, replacing any rules set so far.
    #[must_use = "this moves and returns the ParserBuilder, so it can be chained"]
    pub fn set_rules(mut self, iter: impl Iterator<Item = OptRule>) -> ParserBuilder {
        self.rules = iter.collect();
        self
    }

    /// Adds a rule to the list of recognized options.
    #[must_use = "this moves and returns the ParserBuilder, so it can be chained"]
    pub fn push_rule(mut self, rule: OptRule) -> ParserBuilder {
        self.rules.push(rule);
        self
    }

    // TODO: push new auto rule

    /// Sets the range of valid positional counts. Parsing fails with
    /// [`Error::WrongPositionalCount`] if the number of positionals found is outside it. The
    /// default is any count (`0..=usize::MAX`).
    ///
    /// Named positionals whose index is outside this range are dropped. See
    /// [`push_positional_name`](ParserBuilder::push_positional_name).
    #[must_use = "this moves and returns the ParserBuilder, so it can be chained"]
    pub const fn set_positional_range(mut self, range: RangeInclusive<usize>) -> ParserBuilder {
        self.positional_range = range;
        self
    }

    /// Sets the positional name pairs (`(name, index)`), replacing any set so far.
    ///
    /// See [`push_positional_name`](ParserBuilder::push_positional_name).
    #[must_use = "this moves and returns the ParserBuilder, so it can be chained"]
    pub fn set_positionals_names(
        mut self,
        iter: impl Iterator<Item = (&'static str, usize)>
    ) -> ParserBuilder {
        self.positional_names = iter.collect();
        self
    }

    /// Names the positional at index `idx` (zero-based, not counting the program name or options),
    /// so it can be retrieved with [`Parser::named_positional`].
    ///
    /// `idx` must be inside the positional range, or the name is ignored when parsing. Debug builds
    /// print a message to stderr when this happens.
    #[must_use = "this moves and returns the ParserBuilder, so it can be chained"]
    pub fn push_positional_name(mut self, name: &'static str, idx: usize) -> ParserBuilder {
        self.positional_names.push((name, idx));
        self
    }

    /// Sets the function used to identify the program executable in the first argument.
    ///
    /// If it returns `true` for the first argument, that argument is recorded as the program name
    /// (see [`Parser::prog_name`]). Otherwise the first argument is parsed like any other. The
    /// default always returns `true`.
    #[must_use = "this moves and returns the ParserBuilder, so it can be chained"]
    pub fn set_first_prog_check<F: Fn(&'static str) -> bool + 'static>(
        mut self,
        check: F
    ) -> ParserBuilder {
        self.first_prog_check = Box::new(check);
        self
    }

    /// Sets whether a bundle of shorts may contain several that take values, as in `-nm 100 200`
    /// (`true`), or whether a short that takes a value ends the bundle, as in `-vn1000` (`false`,
    /// the default). For a parser more similar to existing standards, this should be `false`.
    #[must_use = "this moves and returns the ParserBuilder, so it can be chained"]
    pub const fn set_allow_multiple_short_vals(mut self, allow: bool) -> ParserBuilder {
        self.allow_multiple_short_vals = allow;
        self
    }

    /// Sets whether options that match no rule are ignored (`true`) or make parsing fail with
    /// [`Error::UnknownOption`] (`false`, the default).
    #[must_use = "this moves and returns the ParserBuilder, so it can be chained"]
    pub const fn set_allow_unknown(mut self, allow: bool) -> ParserBuilder {
        self.allow_unknown = allow;
        self
    }

    // getters

    /// Gets a reference to the rules vector.
    #[must_use]
    pub const fn rules(&self) -> &Vec<OptRule> {
        &self.rules
    }

    /// Gets a mutable reference to the rules vector.
    #[must_use]
    pub const fn rules_mut(&mut self) -> &mut Vec<OptRule> {
        &mut self.rules
    }

    /// Gets a reference to the positional range.
    #[must_use]
    pub const fn positional_range(&self) -> &RangeInclusive<usize> {
        &self.positional_range
    }

    /// Gets a reference to the positional names vector.
    #[must_use]
    pub const fn positional_names(&self) -> &Vec<(&'static str, usize)> {
        &self.positional_names
    }

    /// Gets a mutable reference to the positional names vector.
    #[must_use]
    pub const fn positional_names_mut(&mut self) -> &mut Vec<(&'static str, usize)> {
        &mut self.positional_names
    }

    /// Gets a reference to the function used to check if the first argument is the program
    /// executable.
    pub const fn first_prog_check(&self) -> &dyn Fn(&'static str) -> bool {
        &*self.first_prog_check
    }

    /// Gets whether a bundle of shorts may contain several that take values. See
    /// [`set_allow_multiple_short_vals`](ParserBuilder::set_allow_multiple_short_vals).
    #[must_use]
    pub const fn allow_multiple_short_vals(&self) -> bool {
        self.allow_multiple_short_vals
    }

    /// Gets whether options that match no rule are ignored (`true`) or are an error (`false`). See
    /// [`set_allow_unknown`](ParserBuilder::set_allow_unknown).
    #[must_use]
    pub const fn allow_unknown(&self) -> bool {
        self.allow_unknown
    }

    /// Builds the [`Parser`] by instantiating one and calling its
    /// [`parse`](Parser::parse) method with the contained configuration.
    ///
    /// # Errors
    ///
    /// See [`parse`](Parser::parse).
    pub fn build(self) -> Result<Parser, Error> {
        let mut parser = Parser::new(self.allow_unknown);
        parser
            .parse(
                &self.rules,
                self.positional_range,
                &self.positional_names,
                self.first_prog_check,
                self.allow_multiple_short_vals
            )
            .map(|()| parser)
    }
}

impl Parser {
    /// Creates a new [`Parser`]. `allow_unknown` sets whether options that match no rule are
    /// ignored (`true`) or make [`parse`](Parser::parse) fail with [`Error::UnknownOption`]
    /// (`false`).
    ///
    /// Does not parse arguments. Call [`parse`](Parser::parse) before accessing results.
    #[allow(clippy::new_without_default, clippy::inline_always)]
    #[must_use]
    #[inline]
    pub fn new(allow_unknown: bool) -> Parser {
        Parser {
            prog: EMPTY_STR,
            option_index: BTreeMap::new(),
            positionals: Vec::new(),
            positional_names: HashMap::new(),
            allow_unknown,
            #[cfg(debug_assertions)]
            known: Vec::new()
        }
    }

    /// Clears the parsed index and resets the parser to its unparsed state, so
    /// [`parse`](Parser::parse) can be called again.
    pub fn reset(&mut self) {
        self.prog = EMPTY_STR;
        self.option_index.clear();
        self.positionals.clear();
        self.positional_names.clear();
    }

    /// Parses program arguments using the provided rules.
    ///
    /// Prefer using [`ParserBuilder`] as it greatly simplifies this and provides
    /// defaults.
    ///
    /// If this parser has already parsed arguments, this does nothing and returns `Ok(())`. Call
    /// [`reset`](Parser::reset) first to parse again.
    ///
    /// - `rules`: slice of `OptRule`s that describes recognized options.
    /// - `positional_range`: range of valid positional counts. This also decides which entries of
    ///   `positional_names` are kept: names whose index is outside the range are dropped.
    /// - `positional_names`: `(name, index)` pairs that name positional indices, allowing for
    ///   access via [`named_positional`](Parser::named_positional).
    /// - `is_first_prog`: callback that identifies the program executable in the first arg. If it
    ///   returns `false`, the first argument is parsed like any other.
    /// - `allow_multiple_short_vals`: whether a bundle of shorts may contain several that take
    ///   values, as in `-nm 100 200` (`true`), or a short that takes a value ends the bundle, as in
    ///   `-vn1000` (`false`). For a parser more similar to existing standards, this should be
    ///   `false`.
    ///
    /// Whether options that match no rule are an error was decided when the parser was created
    /// with [`Parser::new`].
    ///
    /// # Errors
    ///
    /// - [`Error::InvalidStr`] if any argument contains invalid UTF-8. Parsing aborted.
    /// - [`Error::UnknownOption`] if an option matched no rule and unknown options are not allowed.
    ///   Parsing aborted.
    /// - [`Error::MissingRequired`] if any required options were missing. A required option that
    ///   takes values counts as missing unless all of its values were found. Parsing was otherwise
    ///   successful.
    /// - [`Error::WrongPositionalCount`] if the number of found positionals was not in
    ///   `positional_range`. Parsing was otherwise successful. If required options were also
    ///   missing, `MissingRequired` is returned instead.
    pub fn parse(
        &mut self,
        rules: &[OptRule],
        positional_range: impl RangeBounds<usize>,
        positional_names: &[(&'static str, usize)],
        is_first_prog: impl Fn(&'static str) -> bool,
        allow_multiple_short_vals: bool
    ) -> Result<(), Error> {
        if !self.option_index.is_empty()
            || !self.positionals.is_empty()
            || !self.prog.is_empty()
            || !self.positional_names.is_empty()
        {
            // already parsed
            return Ok(());
        }
        #[cfg(debug_assertions)]
        {
            self.known = rules.iter().map(|r| r.name()).collect();
        }
        let (argc, argv) = argc_argv();
        let len = argc as usize;
        let max_idx = match len.checked_sub(1) {
            Some(n) => n,
            None => {
                #[cfg(debug_assertions)]
                panic!("argc is zero?");
            }
        };
        assert_ne!(argv, null());

        let mut i = 0;
        let mut end_of_args = false;

        // so we can reuse the pre-str'd next which we need for using values
        let mut next = None;

        let mut found_required = rules
            .iter()
            .filter_map(|r| if r.required() { Some((r.name, false)) } else { None })
            .collect::<HashMap<_, _>>();
        self.positional_names = HashMap::new();
        for &(name, idx) in positional_names {
            if positional_range.contains(&idx) {
                self.positional_names.insert(name, idx);
            } else {
                // not an error (names outside the allowed range are intentionally dropped), but it
                // is almost certainly a mistake in the parser's configuration, so say so. debug
                // builds only: this is a programmer error, not something end users can fix.
                #[cfg(debug_assertions)]
                panic!(
                    "snailx: named positional `{}`'s index ({}) is outside the allowed positional \
                     range",
                    name, idx
                );
            }
        }

        unsafe {
            loop {
                let current_raw = argv.add(i);
                let current = current_raw.read();
                // TODO: maybe allow non-UTF8? will require byte matching instead of char matching
                let str = if let Some(next) = next {
                    next
                } else {
                    tri!(str:i CStr::from_ptr(current).to_stdlib().to_str())
                };

                if i < max_idx {
                    let i = i + 1;
                    next = Some(
                        tri!(str:i CStr::from_ptr(current_raw.add(1).read()).to_stdlib().to_str())
                    );
                }

                let before_i = i;
                if i == 0 && is_first_prog(str) {
                    self.prog = str;
                } else if end_of_args {
                    self.push_positional(str);
                } else {
                    let mut chars = str.chars();
                    match (chars.next(), chars.next(), chars.next()) {
                        (Some(INDICATOR), Some(INDICATOR), Some(_)) => {
                            // long
                            self.push_long(
                                str,
                                current_raw,
                                rules,
                                &mut found_required,
                                max_idx - i,
                                &mut i,
                                next
                            )?;
                        }
                        (Some(INDICATOR), Some(INDICATOR), None) => {
                            // end-of-args marker --
                            end_of_args = true;
                        }
                        (Some(INDICATOR), Some(_), _) => {
                            // single short
                            self.push_short(
                                str,
                                current_raw,
                                rules,
                                &mut found_required,
                                max_idx - i,
                                &mut i,
                                next,
                                allow_multiple_short_vals
                            )?;
                        }
                        // no need for (Some('-'), None, None), the stdin shorthand as it's just a
                        //  positional, so the below catches it
                        _ => {
                            self.push_positional(str);
                        }
                    }
                }

                // option handlers may consume following args by advancing `i`; the cached peek
                // is then stale, so drop it.
                if i != before_i {
                    next = None;
                }
                i += 1;
                if i == len {
                    let missing = found_required
                        .iter()
                        .filter_map(|(name, found)| if *found { None } else { Some(*name) });
                    if missing.clone().count() != 0 {
                        return Err(Error::MissingRequired(missing.collect()));
                    } else if !positional_range.contains(&self.positional_count()) {
                        return Err(Error::WrongPositionalCount(self.positional_count()));
                    }
                    return Ok(());
                }
            }
        }
    }

    // special accessors

    /// Returns the positional that was given `name` with
    /// [`ParserBuilder::push_positional_name`] (or the `positional_names` argument of
    /// [`parse`](Parser::parse)).
    ///
    /// # Errors
    ///
    /// - [`Error::NoValue`] if `name` is registered, but fewer arguments were given than its index
    ///   needs. For example, a positional named for index 1 has no value when only one positional
    ///   was given. If the name is optional, treat this as "not provided".
    #[inline]
    pub fn named_positional(&self, name: &'static str) -> Result<&'static str, Error> {
        self.positional_names.get(name).map_or_else(
            || {
                #[cfg(debug_assertions)]
                panic!("snailx: no positional is named `{}`", name);
                #[allow(unreachable_code)]
                Ok(EMPTY_STR)
            },
            |n| self.positional(*n).ok_or(Error::NoValue)
        )
    }

    /// Returns the program name if the first argument was identified as the program executable by
    /// `is_first_prog` during [`parse`](Parser::parse). Otherwise `None`.
    #[inline]
    pub fn prog_name(&self) -> Option<&'static str> {
        if self.prog.is_empty() { None } else { Some(self.prog) }
    }

    /// Returns the number of positional arguments parsed. The program name is not counted.
    #[inline]
    pub fn positional_count(&self) -> usize {
        self.positionals.len()
    }

    /// Returns the positional at index `n` (zero-based, not counting the program name or options),
    /// or `None` if there are not that many positionals.
    #[inline]
    pub fn positional(&self, n: usize) -> Option<&'static str> {
        self.positionals.get(n).copied()
    }

    /// Returns a slice of all positionals, in the order they were given. This includes positionals
    /// that have a name.
    #[inline]
    pub fn all_positionals(&self) -> &[&'static str] {
        &self.positionals
    }

    /// Returns an iterator over all unnamed positionals.
    ///
    /// If you want all positionals, including named ones, use [`Parser::all_positionals`].
    pub fn positionals(&self) -> () {
        todo!()
    }

    /// Returns `true` if the option named `name` was present without any values. This is how to
    /// check a flag, an option whose rule takes no values.
    ///
    /// This returns `false` if the option was not given, or if it was given along with values. To
    /// check whether an option was given at all, whether or not it has values, use
    /// [`Parser::was_specified`]. To read an option's values, use [`Parser::option`].
    ///
    /// An option whose rule takes values, but which was given with none (`--output` at the very
    /// end of the arguments, say), also counts as present without values, so this returns `true`
    /// for it.
    ///
    /// # Panics
    ///
    /// In debug builds, panics if `name` is not the name of any rule, to catch typos. Release
    /// builds do not check and return `false`.
    #[inline]
    pub fn flag(&self, name: &'static str) -> bool {
        self.assert_known(name);
        self.option_index.get(name).map_or(false, |v| matches!(v, Argument::Flag))
    }

    /// Returns an iterator over the values of the option named `name`, in the order given.
    ///
    /// For `--output=file` forms, the values are the part after the `=`.
    ///
    /// # Errors
    ///
    /// - [`Error::NotFound`] if the option was not given.
    /// - [`Error::NoValue`] if the option was given but has no values. This happens when `name` is
    ///   a flag, or when an option that takes values was given with none. Use [`Parser::flag`] to
    ///   check flags.
    #[inline]
    pub fn option(&self, name: &'static str) -> Result<OptValues, Error> {
        self.option_index.get(name).map_or(Err(Error::NotFound), |arg| {
            let val = tri!(opt_err:arg.val(), Error::NoValue);
            Ok(OptValues {
                cur: val.cast::<*const u8>(),
                end: unsafe { val.cast::<*const u8>().add((&*val).len()) },
                offset: arg.val_offset()
            })
        })
    }

    /// Returns the first value of the option named `name`. If the option has several values, the
    /// rest are ignored; use [`Parser::option`] to read all of them.
    ///
    /// This is the same as calling `.next()` on the result of [`Parser::option`].
    ///
    /// # Errors
    ///
    /// - [`Error::NotFound`] if the option was not given.
    /// - [`Error::NoValue`] if the option was given but has no values (see [`Parser::option`]).
    pub fn value(&self, name: &'static str) -> Result<&'static str, Error> {
        self.option(name).and_then(|mut s| s.next().ok_or(Error::NoValue))
    }

    /// Returns `true` if the option named `name` was given, whether it is a flag or an option with
    /// values, and whether or not any values were found for it.
    ///
    /// # Panics
    ///
    /// In debug builds, panics if `name` is not the name of any rule, to catch typos. Release
    /// builds do not check and return `false`.
    pub fn was_specified(&self, name: &'static str) -> bool {
        self.assert_known(name);
        self.option_index.contains_key(name)
    }

    fn correction(&self, found: &'static str) -> Option<&'static str> {
        todo!("rule has long --verbose, found=--vrbose -> return verbose")
    }

    // helpers

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn push_positional(&mut self, s: &'static str) {
        self.positionals.push(s);
    }

    // TODO: don't allow this, do something better
    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn push_long(
        &mut self,
        s: &'static str,
        raw: *const *const u8,
        rules: &[OptRule],
        found_required: &mut HashMap<&'static str, bool>,
        remaining: usize,
        i: &mut usize,
        next_peek: Option<&str>
    ) -> Result<(), Error> {
        let eq_form = s.find('=');

        let mut found = false;
        for rule in rules {
            match rule.long() {
                Some(rule_s) if rule_s == eq_form.map_or_else(|| &s[2..], |eq| &s[2..eq]) => {
                    let ((val, enough_vals), val_offset) = eq_form.map_or_else(
                        || (Parser::parse_vals(raw, rules, rule, remaining, i, next_peek), 0),
                        // i + 1 works here because = is a single-byte character
                        |i| ((ptr::slice_from_raw_parts(raw, 1), rule.val_count() == 1), i + 1)
                    );
                    if rule.required() {
                        // SAFETY: if the rule is required, it must be in the found_required map
                        // from the start.
                        unsafe {
                            *tri!(unrp found_required.get_mut(rule.name())) = enough_vals;
                        }
                    }
                    self.option_index.insert(rule.name(), Argument::new_maybe_opt(val, val_offset));
                    found = true;
                    break;
                }
                _ => {}
            }
        }

        if !found && !self.allow_unknown {
            return Err(Error::UnknownOption(s));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn push_short(
        &mut self,
        s: &'static str,
        raw: *const *const u8,
        rules: &[OptRule],
        found_required: &mut HashMap<&'static str, bool>,
        remaining: usize,
        i: &mut usize,
        next_peek: Option<&str>,
        allow_multiple_vals: bool
    ) -> Result<(), Error> {
        // cut off '-'
        let cut = &s[1..];

        'chars: for (c_i, c) in s.char_indices().skip(1) {
            // TODO: more efficient rule matching than a for loop (both in here and in push_long)
            //  already tried a HashMap but it was slower (25x slower). might have done smth wrong
            let mut found = false;
            for rule in rules {
                match rule.short() {
                    Some(rule_c) if rule_c == c => {
                        // if it has a value, we end the bundle and parse the rest of the arg or the
                        // next as the value. this allows for "-vn1000" but not "-nm 100 100", more
                        // standard and expected behavior
                        let ((val, enough_vals), val_offset, consumed_remaining_arg) =
                            match (allow_multiple_vals, rule.val_count() != 0, c_i < cut.len()) {
                                // we only use the rest of the argument if the current both has a
                                // value, there are more characters, and the caller doesn't want
                                // -nm 100 100 syntax.
                                (false, true, true) => (
                                    (ptr::slice_from_raw_parts(raw, 1), rule.val_count() == 1),
                                    c_i + 1,
                                    true
                                ),
                                // otherwise, we use the next argument (if the current has a value).
                                // parse_vals will handle the case where it has no value, slightly
                                // faster than handling it here despite slight redundancy.
                                _ => (
                                    Parser::parse_vals(raw, rules, rule, remaining, i, next_peek),
                                    0,
                                    false
                                )
                            };
                        if rule.required() {
                            // SAFETY: if the rule is required, it must be in the found_required map
                            // from the start.
                            unsafe {
                                *tri!(unrp found_required.get_mut(rule.name())) = enough_vals;
                            }
                        }
                        self.option_index
                            .insert(rule.name(), Argument::new_maybe_opt(val, val_offset));
                        found = true;
                        if consumed_remaining_arg {
                            // the rest of the arg was this option's value, not more shorts.
                            break 'chars;
                        }
                        break;
                    }
                    _ => {}
                }
            }

            if !found && !self.allow_unknown {
                return Err(Error::UnknownOption(s));
            }
        }
        Ok(())
    }

    // whether `s` is an option (or the end-of-options marker) rather than something that can be
    // used as the value of the option before it. anything that isn't is a value, so negative
    // numbers (`-n -1`), unknown `--names`, `-`, and empty args are all fine as values.
    // for the rare value which really is a known option, use the attached forms: `-n-v` or
    // `--name=-v`.
    #[inline]
    fn is_special(rules: &[OptRule], s: &str) -> bool {
        let mut chars = s.chars();
        match (chars.next(), chars.next(), chars.next()) {
            // end-of-args marker
            (Some(INDICATOR), Some(INDICATOR), None) => true,
            // longs are only special if a rule actually uses that name
            (Some(INDICATOR), Some(INDICATOR), Some(_)) => {
                let end = s.find('=').unwrap_or(s.len());
                rules.iter().any(|rule| rule.long() == Some(&s[2..end]))
            }
            // shorts and bundles are only special if the first char matches a rule
            (Some(INDICATOR), Some(c), _) => rules.iter().any(|rule| rule.short() == Some(c)),
            // anything else (including -/stdin shorthand and empty arg) isn't
            _ => false
        }
    }

    #[inline]
    fn parse_vals(
        raw: *const *const u8,
        rules: &[OptRule],
        rule: &OptRule,
        remaining: usize,
        i: &mut usize,
        next_peek: Option<&str>
    ) -> (*const [*const u8], bool) {
        let n = rule.val_count();
        if n == 0 {
            // a flag has no values to find, so it can't be missing any
            return (null_slice(), true);
        }

        // take values until we have enough, run out of args, or hit something that is itself an
        // option. every value is checked, not just the first.
        let max = min(n, remaining);
        let mut taken = 0;
        while taken < max {
            let special = if taken == 0 {
                next_peek.map_or(false, |s| Parser::is_special(rules, s))
            } else {
                // SAFETY: taken < max <= remaining, so this is in bounds.
                try_to_str(unsafe { raw.add(taken + 1).read() })
                    .map_or(false, |s| Parser::is_special(rules, s))
            };
            if special {
                break;
            }
            taken += 1;
        }

        if taken == 0 {
            return (null_slice(), false);
        }
        *i += taken;
        // SAFETY: taken <= remaining, so all `taken` values after `raw` are in bounds.
        (unsafe { ptr::slice_from_raw_parts(raw.add(1), taken) }, taken == n)
    }

    #[cfg(debug_assertions)]
    #[inline]
    fn assert_known(&self, name: &str) {
        if !self.known.contains(&name) {
            panic!("snailx: no rule is named `{}` (rules: {:?})", name, self.known);
        }
    }

    #[cfg(not(debug_assertions))]
    #[inline(always)]
    fn assert_known(&self, _name: &str) {}

    // TODO: make below better in general.

    fn write_vals(f: &mut Formatter<'_>, vals: *const [*const u8], val_offset: usize) -> FmtRes {
        let slice = unsafe { &*vals };
        write!(f, "[")?;
        for (i, &p) in slice.iter().enumerate() {
            if i != 0 {
                write!(f, ", ")?;
            }
            match try_to_str(unsafe { p.add(val_offset) }) {
                Some(s) => write!(f, "{:?}", s)?,
                None => write!(f, "{:p}(invalid)", p)?
            }
        }
        write!(f, "]")
    }

    fn debug_alt(&self, f: &mut Formatter<'_>) -> FmtRes {
        writeln!(f, "Parser(")?;

        if !self.prog.is_empty() {
            writeln!(f, "    Program executable: {}", self.prog)?;
        }
        for (i, arg) in self.positionals.iter().enumerate() {
            writeln!(f, "    Positional #{}: {}", i, arg)?;
        }
        for (id, arg) in &self.option_index {
            if let Some(val) = arg.val() {
                write!(f, "    ?Option?: \"{}\": ", id)?;
                Parser::write_vals(f, val, arg.val_offset())?;
                writeln!(f)?;
            } else {
                writeln!(f, "    ?Flag?: \"{}\"", id)?;
            }
        }

        writeln!(f, ")")
    }

    fn debug_norm(&self, f: &mut Formatter<'_>) -> FmtRes {
        fn write_sep(first: &mut bool, f: &mut Formatter<'_>) -> FmtRes {
            if *first {
                *first = false;
            } else {
                write!(f, ", ")?;
            }
            Ok(())
        }

        write!(f, "Parser(")?;
        let mut first = true;

        if !self.prog.is_empty() {
            write_sep(&mut first, f)?;
            write!(f, "program={:?}", self.prog)?;
        }
        for (i, arg) in self.positionals.iter().enumerate() {
            write_sep(&mut first, f)?;
            write!(f, "{}={:?}", i, arg)?;
        }
        for (id, arg) in &self.option_index {
            write_sep(&mut first, f)?;

            if let Some(val) = arg.val() {
                write!(f, "{}=", id)?;
                Parser::write_vals(f, val, arg.val_offset())?;
            } else {
                write!(f, "?flag?=\"{}\"", id)?;
            }
        }

        write!(f, ")")
    }
}

impl Debug for Parser {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtRes {
        if self.option_index.is_empty() && self.positionals.is_empty() && self.prog.is_empty() {
            return write!(f, "Parser(unparsed)");
        }

        if f.alternate() {
            return self.debug_alt(f);
        }

        self.debug_norm(f)
    }
}

/// A parsing rule that describes one option. This includes the following metadata:
///
/// - `name`: the name used to look the option up on a [`Parser`] (with [`Parser::flag`],
///   [`Parser::option`], etc.). It does not have to match the long or short form.
/// - `long`: optional long form, written without the leading `--` (for example `verbose`).
/// - `short`: optional short form, a single character written without the leading `-` (for example
///   `v`).
/// - `val_count`: the number of values the option takes. Zero (the default) means this is a flag.
/// - `required`: whether the option must be given. Defaults to `false`.
/// - `description`: a description of the option. Reserved for generating usage messages; it is
///   stored but not used yet.
///
/// A rule with neither a long nor a short form can never match anything.
///
/// Rules are built with [`OptRule::new`] (or one of the `new_auto` constructors) followed by the
/// `set_*` methods:
///
/// ```
/// use snailx::parser::OptRule;
///
/// // `-v` / `--verbose`
/// let verbose = OptRule::new_auto("verbose");
/// // `-n <num>` / `--count <num>`, required
/// let count = OptRule::new("count")
///     .set_short('n')
///     .set_long("count")
///     .set_val_count(1)
///     .set_required(true);
/// # let _ = (verbose, count);
/// ```
#[derive(Debug)]
pub struct OptRule {
    name: &'static str,
    // if non-zero, the option accepts up to val_count following arguments
    val_count: usize,
    required: bool,
    // below are optional, where:
    // (_, 0) == None
    long: (*const u8, usize),
    // 0 == None
    short: char, /* why? users have no need for a null pointer, 0-sized long, or null short, and
                  *  making them Options adds 2 bytes */
    // TODO: string may be better, consider whether to make the other things options or this one
    // not TODO: actually use this
    description: Option<&'static str>
}

impl OptRule {
    /// Creates an `OptRule` with `name`. No short or long identifier is set, so use
    /// [`set_long`](OptRule::set_long) and/or [`set_short`](OptRule::set_short) to make it
    /// matchable.
    #[must_use]
    pub const fn new(name: &'static str) -> OptRule {
        OptRule {
            name,
            long: (null(), 0),
            short: '\0',
            val_count: 0,
            required: false,
            description: None
        }
    }

    /// Creates an `OptRule` whose long identifier equals `name`. No short identifier is set.
    #[must_use]
    pub const fn new_auto_long(name: &'static str) -> OptRule {
        OptRule {
            name,
            long: (name.as_ptr(), name.len()),
            short: '\0',
            val_count: 0,
            required: false,
            description: None
        }
    }

    /// Creates an `OptRule` with long equal to `name` and short set to the first character of
    /// `name`. For example, `new_auto("verbose")` matches `--verbose` and `-v`.
    ///
    /// # Panics
    ///
    /// Panics if `name` is empty.
    #[must_use]
    pub const fn new_auto(name: &'static str) -> OptRule {
        OptRule {
            name,
            long: (name.as_ptr(), name.len()),
            // i hate this a lot
            short: {
                const CONT_MASK: u8 = 0b0011_1111;

                #[inline]
                const fn utf8_acc_cont_byte(ch: u32, byte: u8) -> u32 {
                    (ch << 6) | (byte & CONT_MASK) as u32
                }

                #[inline]
                const fn first_char(bytes: &[u8]) -> u32 {
                    // Decode UTF-8
                    let x = bytes[0];
                    if x < 128 {
                        return x as u32;
                    }

                    // Multibyte case follows
                    // Decode from a byte combination out of: [[[x y] z] w]
                    // NOTE: Performance is sensitive to the exact formulation here
                    let init = (x & (0x7F >> 2)) as u32;
                    let y = bytes[1];
                    let mut ch = utf8_acc_cont_byte(init, y);
                    if x >= 0xE0 {
                        // [[x y z] w] case
                        // 5th bit in 0xE0 .. 0xEF is always clear, so `init` is still valid
                        let y_z = utf8_acc_cont_byte((y & CONT_MASK) as u32, bytes[2]);
                        ch = init << 12 | y_z;
                        if x >= 0xF0 {
                            // [x y z w] case
                            // use only the lower 3 bits of `init`
                            ch = (init & 7) << 18 | utf8_acc_cont_byte(y_z, bytes[3]);
                        }
                    }

                    ch
                }

                // janky way to get a const-stable transmute in 1.48.0
                const unsafe fn transmute<Src: Copy, Dst: Copy>(s: Src) -> Dst {
                    *(&s as *const Src).cast::<Dst>()
                }

                unsafe {
                    #[allow(unnecessary_transmutes)]
                    transmute::<u32, char>(first_char(name.as_bytes()))
                }
            },
            val_count: 0,
            required: false,
            description: None
        }
    }

    /// Sets the long identifier, written without the leading `--`. Matches `--long`,
    /// `--long value`, and `--long=value`.
    #[must_use]
    pub const fn set_long(mut self, long: &'static str) -> OptRule {
        self.long = (long.as_ptr(), long.len());
        self
    }

    /// Sets the short identifier, a single character written without the leading `-`.
    /// `'\0'` is reserved to mean "no short identifier".
    #[must_use]
    pub const fn set_short(mut self, short: char) -> OptRule {
        self.short = short;
        self
    }

    /// Sets the number of values this option takes. Zero makes it a flag.
    ///
    /// The option takes up to this many following arguments, stopping early at the first one that
    /// is itself an option. Finding fewer is not an error on its own, but a
    /// [required](OptRule::set_required) option only counts as found if all of its values were.
    #[must_use]
    pub const fn set_val_count(mut self, val_count: usize) -> OptRule {
        self.val_count = val_count;
        self
    }

    /// Sets whether this option is required. If a required option is not given (or is given
    /// without all of its values), parsing fails with [`Error::MissingRequired`].
    #[must_use]
    pub const fn set_required(mut self, required: bool) -> OptRule {
        self.required = required;
        self
    }

    /// Sets the option's description, for use in usage messages. Not used yet.
    #[must_use]
    pub const fn set_description(mut self, description: &'static str) -> OptRule {
        self.description = Some(description);
        self
    }

    /// Returns the rule's name, the one used to look the option up on a [`Parser`].
    #[must_use]
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// Returns the long identifier (without the leading `--`), if any.
    #[must_use]
    pub fn long(&self) -> Option<&'static str> {
        if self.long.1 == 0 {
            None
        } else {
            Some(unsafe {
                #[allow(clippy::transmute_bytes_to_str)]
                transmute::<&[u8], &str>(slice::from_raw_parts(self.long.0, self.long.1))
            })
        }
    }

    /// Returns the short identifier (without the leading `-`), if any.
    #[must_use]
    pub const fn short(&self) -> Option<char> {
        if self.short == '\0' { None } else { Some(self.short) }
    }

    /// Returns how many values this option takes. Zero means it is a flag.
    #[must_use]
    pub const fn val_count(&self) -> usize {
        self.val_count
    }

    /// Returns whether this option is required.
    #[must_use]
    pub const fn required(&self) -> bool {
        self.required
    }

    /// Returns the description of this option, if any.
    #[must_use]
    pub const fn description(&self) -> Option<&'static str> {
        self.description
    }
}

enum Argument {
    Flag,
    Opt {
        val: *const [*const u8],
        // for long=value form. the index of the first char following the = sign.
        val_offset: usize
    }
}

#[allow(clippy::inline_always)]
impl Argument {
    fn new_maybe_opt(val: *const [*const u8], val_offset: usize) -> Argument {
        if val.is_null() { Argument::Flag } else { Argument::Opt { val, val_offset } }
    }

    #[inline(always)]
    const fn val(&self) -> Option<*const [*const u8]> {
        match self {
            Argument::Flag => None,
            Argument::Opt { val, .. } => Some(*val)
        }
    }

    #[inline(always)]
    const fn val_offset(&self) -> usize {
        match self {
            Argument::Flag => 0,
            Argument::Opt { val_offset, .. } => *val_offset
        }
    }
}
