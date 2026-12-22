// tests for the indexing parser.
//
// `set_argc_argv` swaps a process-global, so everything runs in one #[test] (one thread, one case
// at a time) instead of one test per case.

extern crate snailx;

use {
    snailx::parser::{Error, OptRule, Parser, ParserBuilder},
    std::{ffi::CString, panic::UnwindSafe}
};

fn parse<F>(args: &[&str], configure: F) -> Result<Parser, Error>
where
    F: FnOnce(ParserBuilder) -> ParserBuilder
{
    // leaked on purpose: the parser hands out &'static str's pointing into argv.
    let ptrs: Vec<*const u8> =
        args.iter().map(|a| CString::new(*a).unwrap().into_raw() as *const u8).collect();
    let ptrs: &'static [*const u8] = Box::leak(ptrs.into_boxed_slice());
    unsafe {
        snailx::direct::set_argc_argv(ptrs.len() as u32, ptrs.as_ptr());
    }
    configure(ParserBuilder::new().set_first_prog_check(|_| true)).build()
}

fn std_rules(b: ParserBuilder) -> ParserBuilder {
    b.push_rule(OptRule::new_auto("verbose"))
        .push_rule(OptRule::new("count").set_short('n').set_long("count").set_val_count(1))
        .push_rule(OptRule::new_auto("output").set_val_count(1).set_required(true))
        .push_rule(OptRule::new("pair").set_short('p').set_long("pair").set_val_count(2))
        .set_positional_range(0..=3)
        .push_positional_name("input", 0)
}

fn vals(p: &Parser, name: &'static str) -> Result<Vec<&'static str>, Error> {
    p.option(name).map(|v| v.collect())
}

#[test]
fn indexing_parser() {
    // everything together
    let p = parse(&["prog", "-v", "-n", "5", "--output", "out.txt", "a.txt", "b.txt"], std_rules)
        .unwrap();
    assert_eq!(p.prog_name(), Some("prog"));
    assert!(p.flag("verbose"));
    assert_eq!(vals(&p, "count"), Ok(vec!["5"]));
    assert_eq!(vals(&p, "output"), Ok(vec!["out.txt"]));
    assert_eq!(p.all_positionals(), &["a.txt", "b.txt"]);
    assert_eq!(p.named_positional("input"), Ok("a.txt"));

    // regression: values used to be re-read as positionals and the arg after them was skipped
    let p = parse(&["prog", "--output", "o", "x", "y"], std_rules).unwrap();
    assert_eq!(p.all_positionals(), &["x", "y"]);

    // attached values
    let p = parse(&["prog", "--output=out.txt", "a"], std_rules).unwrap();
    assert_eq!(vals(&p, "output"), Ok(vec!["out.txt"]));
    assert_eq!(p.all_positionals(), &["a"]);
    let p = parse(&["prog", "-vn5", "--output", "o", "x"], std_rules).unwrap();
    assert!(p.flag("verbose"));
    assert_eq!(vals(&p, "count"), Ok(vec!["5"]));
    assert_eq!(p.all_positionals(), &["x"]);

    // `--` ends option parsing
    let p = parse(&["prog", "--output", "o", "--", "-weird", "--also"], std_rules).unwrap();
    assert_eq!(p.all_positionals(), &["-weird", "--also"]);

    // values that start with `-`
    // - negative numbers
    let p = parse(&["prog", "--output", "o", "-n", "-1", "x"], std_rules).unwrap();
    assert_eq!(vals(&p, "count"), Ok(vec!["-1"]));
    assert_eq!(p.all_positionals(), &["x"]);
    // - `--names` that no rule uses
    let p = parse(&["prog", "--output", "--not-a-rule", "x"], std_rules).unwrap();
    assert_eq!(vals(&p, "output"), Ok(vec!["--not-a-rule"]));
    // - a lone `-`
    let p = parse(&["prog", "--output", "-"], std_rules).unwrap();
    assert_eq!(vals(&p, "output"), Ok(vec!["-"]));
    // - a real option in value position is an option, not a value...
    let p = parse(&["prog", "--output", "o", "-n", "-v"], std_rules).unwrap();
    assert_eq!(vals(&p, "count"), Err(Error::NoValue));
    assert!(p.flag("verbose"));
    let p = parse(&["prog", "--output", "o", "-n", "--output=z"], std_rules).unwrap();
    assert_eq!(vals(&p, "count"), Err(Error::NoValue));
    assert_eq!(vals(&p, "output"), Ok(vec!["z"]));
    // - ...and the attached forms are the way to pass one as a value
    let p = parse(&["prog", "--output", "o", "-n-v"], std_rules).unwrap();
    assert_eq!(vals(&p, "count"), Ok(vec!["-v"]));
    assert!(!p.flag("verbose"));
    let p = parse(&["prog", "--output", "o", "--count=-v"], std_rules).unwrap();
    assert_eq!(vals(&p, "count"), Ok(vec!["-v"]));
    // - `--` is never a value
    let p = parse(&["prog", "--output", "o", "--count", "--", "x"], std_rules).unwrap();
    assert_eq!(vals(&p, "count"), Err(Error::NoValue));
    assert_eq!(p.all_positionals(), &["x"]);

    // multiple values: every one is checked, and taking stops at the first option
    let p = parse(&["prog", "--output", "o", "--pair", "a", "b", "x"], std_rules).unwrap();
    assert_eq!(vals(&p, "pair"), Ok(vec!["a", "b"]));
    assert_eq!(p.all_positionals(), &["x"]);
    let p = parse(&["prog", "--output", "o", "--pair", "a", "-v", "x"], std_rules).unwrap();
    assert_eq!(vals(&p, "pair"), Ok(vec!["a"]));
    assert!(p.flag("verbose"));
    assert_eq!(p.all_positionals(), &["x"]);

    // an option with no value at the very end
    let p = parse(&["prog", "--output", "o", "-n"], std_rules).unwrap();
    assert_eq!(vals(&p, "count"), Err(Error::NoValue));

    // errors
    assert_eq!(
        parse(&["prog", "a.txt"], std_rules).err(),
        Some(Error::MissingRequired(vec!["output"]))
    );
    assert_eq!(
        parse(&["prog", "--output", "o", "a", "b", "c", "d"], std_rules).err(),
        Some(Error::WrongPositionalCount(4))
    );
    // a required option with a missing value counts as missing
    assert_eq!(
        parse(&["prog", "--output"], std_rules).err(),
        Some(Error::MissingRequired(vec!["output"]))
    );

    // required flags can be satisfied (used to be impossible)
    let req_flag = |b: ParserBuilder| b.push_rule(OptRule::new_auto("yes").set_required(true));
    assert!(parse(&["prog", "-y"], req_flag).unwrap().flag("yes"));
    assert_eq!(parse(&["prog"], req_flag).err(), Some(Error::MissingRequired(vec!["yes"])));

    // names outside of the positional range are dropped (and noted on stderr in debug builds)
    should_panic(|| {
        let p = parse(&["prog", "a"], |b| {
            b.set_positional_range(0..=3).push_positional_name("in", 0).push_positional_name("far", 9)
        })
        .unwrap();
        assert_eq!(p.named_positional("in"), Ok("a"));
        let _ = p.named_positional("far");
    }, "");

    assert_eq!(parse(&["prog", "--val", "x"], |b| b).err(), Some(Error::UnknownOption("--val")));
    assert_eq!(parse(&["prog", "--val=3"], |b| b).err(), Some(Error::UnknownOption("--val=3")));
    assert_eq!(parse(&["prog", "-q"], |b| b).err(), Some(Error::UnknownOption("-q")));
    assert_eq!(
        parse(&["prog", "--output", "o", "-vq"], std_rules).err(),
        Some(Error::UnknownOption("-vq"))
    );
    let p =
        parse(&["prog", "--output", "o", "--val", "-qv"], |b| std_rules(b).set_allow_unknown(true))
            .unwrap();
    assert!(p.flag("verbose"));
    // an unknown-looking value is still a value
    let p = parse(&["prog", "--output", "--val"], std_rules).unwrap();
    assert_eq!(vals(&p, "output"), Ok(vec!["--val"]));

    // flag typo panics in debug builds
    should_panic(
        || {
            parse(&["prog", "--output", "o"], std_rules).unwrap().flag("verbos");
        },
        "no rule is named `verbos`"
    );
}

fn should_panic<F: FnMut() + UnwindSafe>(f: F, expected: &'static str) {
    let result = std::panic::catch_unwind(f);
    let panic = result.expect_err("test did not panic");
    let message = panic.downcast_ref::<String>().map(String::as_str).unwrap_or("");

    assert!(message.contains(expected), "unexpected panic message: \"{}\"", message);
}
