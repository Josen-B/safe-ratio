# safe-ratio

Count safe and unsafe lines of Rust code across Cargo packages. Get a table in
your terminal or export a CSV with per-package counts, group subtotals, and a
weighted total. The scan reads source files directly, so you can inspect a
cross-platform project without building it.

[简体中文](https://github.com/Josen-B/safe-ratio/blob/main/README.zh-CN.md)

## Install

You need Rust 1.85 or newer with Cargo to build the tool, and Git on your
`PATH` to run it.

For a published release, install from crates.io.

```sh
cargo install safe-ratio --locked
```

For the latest revision, including changes before the first release, install from GitHub.

```sh
cargo install --git https://github.com/Josen-B/safe-ratio.git --locked
```

## Quick start

Run this from the root of a Git checkout containing one or more Cargo packages.

```sh
safe-ratio .
```

For example, a package with this single source file has five effective lines.
Three belong to the `unsafe` block, including its opening and closing lines.

```rust
fn first(bytes: &[u8; 4]) -> u8 {
    // SAFETY: The array has four elements, so index zero is in bounds.
    unsafe {
        *bytes.get_unchecked(0)
    }
}
```

The last row reports **40.00%** safe lines. With `safe-ratio --csv .`, a
package named `demo` at the repository root produces the following report.

```csv
scope,group,package,relative_path,file_count,safe_lines,unsafe_lines,total_lines,safe_percent
component,.,demo,.,1,2,3,5,40.00%
group,.,,.,1,2,3,5,40.00%
overall,,,.,1,2,3,5,40.00%
```

## Select packages

Pass relative directories, exact Cargo package names, or both. This example
selects two directories and a package named `my-cli`.

```sh
safe-ratio crates/core crates/io my-cli
```

For repeated scans, save one directory or package name per line in
`components.txt`. Blank lines and lines starting with `#` are ignored.

```text
# Libraries
crates/core
crates/io

# Command-line package
my-cli
```

```sh
safe-ratio --list components.txt
safe-ratio --list components.txt --csv > safe-lines.csv
```

- Paths are relative to the directory where you run the command, including
  paths read from a list. A directory selects all packages beneath it.
- An existing directory takes precedence over a package name. Use a path
  when multiple packages share a name.
- Each package appears in the first matching group only. Put specific
  selections before broader ones to break out a subset.
- When aggregating CSV data yourself, sum only the `component` rows.
  The `group` and `overall` rows already include those counts.

## Counting rules

**Safe percentage = 100 × safe lines / total effective lines.** Each subtotal
and the overall result use summed line counts. An empty denominator yields
`N/A`.

The tool scans the working-tree contents of Git-tracked `.rs` files. Each file
belongs to the nearest enclosing Cargo package. Tracked tests, examples,
generated Rust files, and `build.rs` count. Untracked files are skipped.

- Blank lines and comment-only lines, including doc comments, are skipped.
  A line containing code and a comment counts once. Braces count as code.
- An explicit `unsafe { ... }` block or `unsafe fn` counts from the line
  containing `unsafe` through the closing brace, including the signature.
- Other uses such as `unsafe impl`, `unsafe trait`, and `unsafe extern`
  mark the keyword line. Text inside comments and strings cannot introduce
  an unsafe region.
- A line shared by safe and unsafe code counts once as unsafe. Nested
  regions never double-count a line.

This is a lexical measure of source code. It includes conditional branches
before feature selection and reads macros before expansion. The percentage
describes how much code falls inside these regions. It cannot establish
memory safety.

## License

Copyright 2026 Josen-B

Licensed under the [Apache License 2.0](https://github.com/Josen-B/safe-ratio/blob/main/LICENSE).
