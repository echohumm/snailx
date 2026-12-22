# snailx

This README is a work in progress and may be out of date. The API documentation on docs.rs (or `cargo doc`) is the
authoritative reference; the argument parser is described in [Argument parsing](#argument-parsing) below.

## General information

- MSRV: 1.48.0
    - Only benchmarked on latest nightly.
- Licenses: GPL-3.0, MIT

## Overview

`snailx` provides a simple, zero-allocation, zero-dependency API for iterating over program arguments on Unix and macOS.

### Benefits

- No allocations necessary
    - Theoretically faster than `std::env::args()`, but optimization is in its early stages.
- Small code and binary size

### Downsides

- No Windows support - While Windows support is planned for the future, it is not currently a priority, and use would
  require allocation.
- Unstable API - The API and entire crate is still undergoing heavy changes, and speed, APIs, and other aspects may
  change.

### Example usage

```rust
use snailx::Args;

fn main() {
    // Iterate over arguments, skipping the first one.
    // Because `snailx` uses its own, minimal and intermediary `CStr` type, it must be converted to a `std::ffi::CStr` 
    // before usage. This behavior is planned to be improved in the future.
    let mut args = Args::new().skip(1).filter_map(|arg| arg.to_stdlib().to_str().ok());
    match args.next() {
        Some("run") => println!("Running"),
        Some("build") => println!("Building"),
        Some(_) => println!("Unknown subcommand"),
        None => println!("No subcommand provided"),
    }
}
```

## Features

- Zero-allocation argument access
- Iterators over multiple string types
    - CStr
    - OsStr
    - str
- `no_std` support
- Better performance
    - You can, under most circumstances, expect `snailx` iterators to be at least twice as fast as `std::env::args()`,
      but you should benchmark yourself. In certain cases, `snailx` is up to 6x faster than stdlib, but much slower in
      others.

- Optional argument parser (`indexing_parser` feature) that parses `argv` once and gives fast lookups by name. See
  [Argument parsing](#argument-parsing).

## API

### Functions

- `Args::new() -> Args` - The basic iterator over the program arguments as `snailx::CStr<'static>`
- `MappedArgs::os() -> MappedArgs<&'static OsStr, fn(*const u8) -> Option<&'static std::ffi::OsStr>` - Iterator over
  the program arguments as `&'static std::ffi::OsStr`
- `MappedArgs::utf8() -> MappedArgs<&'static str, fn(*const u8) -> Option<&'static str>` - Iterator over the program
  arguments as `&'static str`
- `MappedArgs::new<T, F: Fn(*const u8) -> Option<T>>(map: F)` - Iterator over the program arguments as `T`
- `MappedArgs::stdlib_cstr() -> MappedArgs<&'static StdCStr, fn(*const u8) -> Option<&'static StdCStr>>` - Iterator
  over the program arguments as `&'static StdCStr` (requires `std` or `to_core_cstr`)
- `MappedArgs::new_infallible<T, F: Fn(*const u8) -> Option<T>>(map: F)` - Like `MappedArgs::new`, but promises that
  `map` never returns `None`, so `size_hint` is exact (`unsafe`, requires `infallible_map`)
- `direct::argc_argv() -> (u32, *const *const u8)` - Raw access to `(argc, argv)`
- `direct::set_argc_argv(argc: u32, argv: *const *const u8) -> (u32, *const *const u8)` - Overrides the `(argc, argv)`
  that `snailx` uses, returning the previous values (`unsafe`; mostly useful for tests)

`Args` and `MappedArgs` also have conversion methods (`Args::map_utf8`, `Args::map_os`, `MappedArgs::unmap`, ...) to
switch an existing iterator to another item type.

### Feature flags

- `std` - Enables the `std` feature, which enables all functions relating to `OsStr` and is one way to enable
  `snailx::CStr::to_stdlib`
- `no_cold` - Removes the `#[cold]` attribute from several functions
- `to_core_cstr` (MSRV 1.64.0) - Enables `snailx::CStr::to_stdlib`
- `assume_valid_str` - This massively speeds up the iterator returned by `MappedArgs::utf8()` by disabling validity
  checks, but can cause UB if the program arguments are invalid UTF-8. Not recommended unless you can guarantee the
  returned `&'static str`s will be used safely or invalid UTF-8 will never be used.

- `indexing_parser` - Enables `snailx::parser` and `snailx::parser::indexing` (implies `alloc` and `std`)
- `alloc` - Allows the use of the `alloc` crate
- `infallible_map` - Enables infallible maps in `MappedArgs` with a boolean flag
- `rev_iter` - Enables `DoubleEndedIterator` for the iterators

## Performance and benchmarks

Benchmarks run with: cargo bench -F __full_pure_opt_bench,indexing_parser (bench profile, latest nightly). Numbers below
use the reported medians. Speedups > 1.0x indicate snailx is faster.

Relative to stdlib (compares `snailx::MappedArgs::utf8() -> impl Iterator<&'static str>` to `std::env::args() -> impl
Iterator<String>` and `snailx::MappedArgs::os() -> impl Iterator<&'static OsStr>` to `std::env::args_os() -> impl
Iterator<OsString>`.) Major differences come from `snailx`'s lack of allocation.

| Operation | OsStr speedup | str speedup |
|-----------|---------------|-------------|
| iterate   | 3.40x         | 6.84x       |
| nth       | 1.98x         | 2.26x       |
| fold      | 1.98x         | 3.40x       |

Notes

- Results can vary by CPU, compiler version, and environment; treat them as indicative.
- CStr iteration has no direct stdlib counterpart. If using the raw `snailx::CStr`s returned by the `Args` iterator, you
  can expect extremely fast performance as they require only bounds checking and pointer arithmetic. If you are
  converting them to stdlib types, you can expect performance similar to `MappedArgs::os()`'s iterator.

### Types

- `Args` - Iterator over program arguments as `snailx::CStr<'static>`
- `MappedArgs<T, F>` - Generic iterator that applies a mapping function to each argument
- `CStr<'static>` - Minimal C-style string type for zero-allocation argument access. This exists because this crate is
  `no_std`, but `core_cstr` was stabilized after its MSRV.
- `StdCStr` - Alias for the standard library's `CStr` (`core::ffi::CStr` with `to_core_cstr`, otherwise
  `std::ffi::CStr`). This is what `CStr::to_stdlib` returns. Requires `std` or `to_core_cstr`.

With `indexing_parser`, in `snailx::parser`:

- `indexing::Parser` - Parses `argv` once and indexes the results for lookup by name
- `indexing::ParserBuilder` - Collects the parser's configuration, then builds a `Parser`
- `indexing::OptRule` - Describes one recognized option (name, short and long forms, number of values, whether it is
  required)
- `OptValues` - Iterator over the values of one option, returned by `Parser::option`
- `Error` - Everything that can go wrong while parsing or looking things up

## Platform support

- Unix-like systems: Fully supported
    - Linux with GNU: Fully supported and tested
    - Other variants: Fully supported in theory but untested
- macOS: Fully supported but untested
- Windows: Not yet supported (planned for future releases)

### Platform-specific notes

- GNU vs non-GNU: The distinction refers to whether the system uses GNU libc (glibc) or alternative C libraries (musl,
  uClibc, etc.). `snailx` works on both in theory but is tested with glibc.

## Safety

`snailx` uses `unsafe` code to access OS-provided argument storage. The safety guarantees are:

- Arguments are read-only and never modified
- All pointer arithmetic is bounds-checked
- UTF-8 validation is performed unless `assume_valid_str` is enabled
- The `assume_valid_str` feature trades safety for performance and should only be used when you can guarantee valid
  UTF-8 input

## Examples

### Basic argument iteration

```rust
use snailx::Args;

fn main() {
    for (i, arg) in Args::new().enumerate() {
        println!("Argument {}: {:?}", i, arg);
    }
}
```

### String arguments with error handling

```rust
use snailx::MappedArgs;

fn main() {
    for arg in MappedArgs::utf8() {
        match arg {
            "help" => println!("Usage: ..."),
            "version" => println!("Version 0.1.0"),
            other => println!("Unknown argument: {}", other),
        }
    }
}
```

### Custom argument mapping

```rust
use snailx::MappedArgs;

fn main() {
    // alternatively, if `infallible_map` is enabled, you can use `MappedArgs::new_infallible()` if you want 
    // `size_hint` to return an accurate lower bound.
    let lengths: Vec<usize> = MappedArgs::new(|ptr| {
        unsafe {
            // simple strlen implementation
            let mut i = 0;
            while *ptr.add(i) != 0 {
                i += 1;
            }
            Some(i)
        }
    }).collect();

    println!("Argument lengths: {:?}", lengths);
}
```

## Argument parsing

Enable the `indexing_parser` feature (which enables `std` and `alloc`) for a parser that parses `argv` once and then
gives fast lookups by name. It allocates to store its results; if you need zero allocation, use the iterators above.

Each recognized option is described by an `OptRule`. A rule has a *name*, which is what you look the option up by, and
optionally a short form (`-v`) and a long form (`--verbose`). An option is a *flag* if its rule takes no values (the
default) and an *option with values* if `set_val_count(n)` was used.

```rust
use snailx::parser::indexing::{OptRule, ParserBuilder};

fn main() {
    let parser = ParserBuilder::new()
        // treat argv[0] as the program name
        .set_first_prog_check(|_| true)
        // `-v` / `--verbose`, a flag
        .push_rule(OptRule::new_auto("verbose"))
        // `-o <val>` / `--output <val>` / `--output=<val>`, required
        .push_rule(OptRule::new_auto("output").set_val_count(1).set_required(true))
        // `-n <val>` / `--count <val>`: the short and long forms don't have to match the name
        .push_rule(OptRule::new("count").set_short('n').set_long("count").set_val_count(1))
        // 0 to 2 positionals, and the first can be fetched by name
        .set_positional_range(0..=2)
        .push_positional_name("input", 0)
        .build();

    let parser = match parser {
        Ok(p) => p,
        Err(e) => {
            // Error::MissingRequired(names), Error::WrongPositionalCount(n), Error::UnknownOption(arg), or
            // Error::InvalidStr(..)
            eprintln!("error: {:?}", e);
            std::process::exit(2);
        }
    };

    let verbose = parser.flag("verbose");
    let output = parser.option("output").ok().and_then(|mut v| v.next());
    let count = parser.option("count").ok().and_then(|mut v| v.next());
    let input = parser.named_positional("input");
    let all_positionals = parser.all_positionals();
}
```

Looking things up afterwards:

- `parser.flag(name)` - `true` if the option was given without any values (the way to check a flag).
- `parser.was_specified(name)` - `true` if the option was given at all, with or without values.
- `parser.option(name)` - Iterator over the option's values. `Err(Error::NotFound)` if it was not given, and
  `Err(Error::NoValue)` if it was given with no values (for example, it is a flag).
- `parser.value(name)` - Just the first value of `parser.option(name)`.
- `parser.positional(n)`, `parser.named_positional(name)`, `parser.all_positionals()`, `parser.positional_count()` -
  Positionals, by index, by name, all at once, and how many. Positionals are counted from zero and do not include the
  program name, which is available from `parser.prog_name()`.

`flag` and `was_specified` panic in debug builds if `name` is not the name of any rule, to catch typos. Release builds
return `false`.

Rules of thumb:

- `-vn5` and `-vn 5` both work (a short that takes a value ends the bundle), as does `--output=file`.
- `--` ends option parsing; everything after it is positional.
- Option values may start with `-` (`-n -1`, `--output -`), unless the value is itself one of the parser's options
  (or `--`), in which case the option is considered to be missing its value. To pass such a value, attach it:
  `-n-v` or `--count=-v`.
- Options that take multiple values (`set_val_count(n)`) take up to `n` following args, stopping at the first one that
  is an option.
- Names given to `push_positional_name` must have an index inside the positional range; others are ignored (with a
  message on stderr in debug builds).
- Options which no rule matches make parsing fail with `Error::UnknownOption`. Use `set_allow_unknown(true)` on the
  builder to ignore them instead.
- A required option that takes values only counts as found if all of its values were found.

[//]: # (## Contributing)

[//]: # ()
[//]: # (See [CONTRIBUTING.md]&#40;CONTRIBUTING.md&#41;)

## License

`snailx` is dual licensed under GPLv3 and MIT.
