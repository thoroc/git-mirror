//! The Rust toolchain is pinned in two files so that both install paths agree:
//! `mise.toml` for CI (via `jdx/mise-action`) and `rust-toolchain.toml` for
//! shells that go through rustup. Two pins can drift, so this test fails when
//! they disagree. It runs from `cargo test` in CI on every platform and from
//! the `toolchain-pin` step in the hk pre-commit hook.

use std::fs;
use std::path::Path;

fn read(relative: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
    fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
}

/// Returns the first double-quoted value on the first line starting with
/// `prefix`, which is enough for the one-line `key = "value"` shape both files
/// use.
fn quoted_value(source: &str, prefix: &str, file: &str) -> String {
    let line = source
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with(prefix))
        .unwrap_or_else(|| panic!("{file} has no line starting with `{prefix}`"));
    line.split('"')
        .nth(1)
        .unwrap_or_else(|| panic!("{file}: no quoted value on `{line}`"))
        .to_string()
}

fn pins() -> (String, String) {
    let mise = quoted_value(&read("mise.toml"), "rust = ", "mise.toml");
    let toolchain = quoted_value(
        &read("rust-toolchain.toml"),
        "channel = ",
        "rust-toolchain.toml",
    );
    (mise, toolchain)
}

#[test]
fn toolchain_pin_matches_mise() {
    let (mise, toolchain) = pins();
    assert_eq!(
        mise, toolchain,
        "mise.toml pins Rust {mise} but rust-toolchain.toml pins {toolchain}; bump both together"
    );
}

#[test]
fn toolchain_pin_is_an_exact_version() {
    let (mise, toolchain) = pins();
    for (file, pin) in [("mise.toml", &mise), ("rust-toolchain.toml", &toolchain)] {
        let exact = pin.starts_with(|c: char| c.is_ascii_digit()) && pin.contains('.');
        assert!(
            exact,
            "{file} pins Rust as {pin:?}; an exact version such as \"1.100.0\" keeps CI and \
             contributors from resolving different compilers"
        );
    }
}
