//! Unit tests for the harness's own building blocks.
//!
//! These cover the parts whose failure would silently weaken every verdict:
//! the JSON reader, the field parser, the CLI parser and the timeout runner.

use std::time::Duration;

use utiny_acceptance::cli;
use utiny_acceptance::json::{self, Json};
use utiny_acceptance::proc::{self, Invocation};
use utiny_acceptance::utiny;

#[test]
fn json_parses_nested_documents() {
    let text = r#"{"a":1,"b":[true,null,"x"],"c":{"d":-2.5}}"#;
    let value = json::parse(text).expect("valid json");
    assert_eq!(value.get("a").and_then(Json::as_f64), Some(1.0));
    let array = value.get("b").and_then(Json::as_array).expect("array");
    assert_eq!(array.len(), 3);
    assert_eq!(array[2].as_str(), Some("x"));
    assert_eq!(
        value
            .get("c")
            .and_then(|c| c.get("d"))
            .and_then(Json::as_f64),
        Some(-2.5)
    );
}

#[test]
fn json_rejects_trailing_data() {
    assert!(json::parse("{} {}").is_err());
    assert!(json::parse("{\"a\":}").is_err());
}

#[test]
fn json_round_trips_escapes() {
    let original = json::parse(r#"{"k":"line\nbreak \"quoted\""}"#).expect("valid");
    let text = original.to_compact();
    let again = json::parse(&text).expect("round trip");
    assert_eq!(original, again);
}

#[test]
fn json_ndjson_skips_blank_lines() {
    let stream = "{\"code\":\"A\"}\n\n{\"code\":\"B\"}\n";
    let values = json::parse_ndjson(stream).expect("valid ndjson");
    assert_eq!(values.len(), 2);
    assert_eq!(values[1].get("code").and_then(Json::as_str), Some("B"));
}

#[test]
fn ndjson_reports_the_offending_line() {
    let stream = "{\"code\":\"A\"}\nnot json\n";
    let error = json::parse_ndjson(stream).expect_err("must fail");
    assert!(error.contains("line 2"), "unexpected error: {error}");
}

#[test]
fn field_parser_reads_key_value_lines_only() {
    let stdout = "target: utiny-vm64-v2\n\
                  snapshot_id: sha256:abc\n\
                  artifact_digest: sha256:def\n\
                  language_result: 0\n\
                  error[E-X]: something\n\
                    --> src/main.c:1:1\n";
    let fields = utiny::parse_fields(stdout);
    assert_eq!(
        fields.get("target").map(String::as_str),
        Some("utiny-vm64-v2")
    );
    assert_eq!(fields.get("language_result").map(String::as_str), Some("0"));
    assert_eq!(
        fields.get("artifact_digest").map(String::as_str),
        Some("sha256:def")
    );
    assert!(!fields.contains_key("error[E-X]"));
}

#[test]
fn cli_rejects_unknown_flags() {
    let args = vec!["--nope".to_owned()];
    assert!(cli::parse(&args).is_err());
}

#[test]
fn cli_collects_repeated_groups() {
    let args = vec![
        "--group".to_owned(),
        "security".to_owned(),
        "--group".to_owned(),
        "functional".to_owned(),
        "--verbose".to_owned(),
    ];
    let options = cli::parse(&args).expect("valid");
    assert_eq!(options.groups, vec!["security", "functional"]);
    assert!(options.verbose);
}

#[test]
fn cli_requires_values_for_path_flags() {
    let args = vec!["--markdown".to_owned()];
    assert!(cli::parse(&args).is_err());
}

#[test]
fn timeout_kills_a_hanging_child() {
    let args = vec!["30".to_owned()];
    let invocation = Invocation::new("sleep", &args, Duration::from_millis(300));
    let outcome = proc::run(&invocation).expect("spawned");
    assert!(outcome.timed_out, "a 30s sleep must hit a 300ms deadline");
    assert!(outcome.elapsed_ms < 5_000, "kill took too long");
}

#[test]
fn successful_child_reports_exit_code_zero() {
    let args = vec!["-c".to_owned(), "exit 0".to_owned()];
    let invocation = Invocation::new("/bin/sh", &args, Duration::from_secs(10));
    let outcome = proc::run(&invocation).expect("spawned");
    assert!(outcome.success());
    assert_eq!(outcome.code, Some(0));
    assert!(!outcome.timed_out);
}

#[test]
fn failing_child_reports_non_zero_exit_code() {
    let args = vec!["-c".to_owned(), "exit 7".to_owned()];
    let invocation = Invocation::new("/bin/sh", &args, Duration::from_secs(10));
    let outcome = proc::run(&invocation).expect("spawned");
    assert_eq!(outcome.code, Some(7));
    assert!(!outcome.success());
}

#[test]
fn stdout_and_stderr_are_both_captured() {
    let args = vec!["-c".to_owned(), "printf out; printf err >&2".to_owned()];
    let invocation = Invocation::new("/bin/sh", &args, Duration::from_secs(10));
    let outcome = proc::run(&invocation).expect("spawned");
    assert_eq!(outcome.stdout, "out");
    assert_eq!(outcome.stderr, "err");
    assert_eq!(outcome.combined(), "out\nerr");
}

#[test]
fn missing_program_is_an_error_not_a_panic() {
    let args: Vec<String> = Vec::new();
    let invocation = Invocation::new("utiny-no-such-program-xyz", &args, Duration::from_secs(2));
    assert!(proc::run(&invocation).is_err());
}
