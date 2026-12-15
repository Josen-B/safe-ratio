use std::collections::{HashMap, HashSet};
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

mod loc;

const HELP: &str = "\
safe-ratio - report Safe Code effective-line ratios for tracked Cargo packages

USAGE:
    safe-ratio [OPTIONS] <DIRECTORY|PACKAGE>...
    safe-ratio [OPTIONS] --list <FILE>

OPTIONS:
    --csv           Write CSV to stdout
    --list <FILE>   Read selectors from FILE (one directory or exact package
                    name per line; blank lines and lines starting with '#'
                    are ignored)
    -h, --help      Print this help

Selection paths are relative to the current directory. Directories recursively
select all tracked Cargo packages beneath them. Package names select one
package and must be globally unambiguous. Overlapping selections are counted
once, in request order.

Counts effective code lines (safe_lines, unsafe_lines, total_lines) and reports
safe_percent. Blank and comment-only lines are excluded. Explicit unsafe blocks,
whole unsafe fn bodies, and lines with other unsafe declarations are counted
as unsafe.
";

#[derive(Clone, Copy, Debug, Default)]
struct Totals {
    file_count: u64,
    safe_lines: u64,
    unsafe_lines: u64,
}

impl Totals {
    fn add(&mut self, other: Self) {
        self.file_count += other.file_count;
        self.safe_lines += other.safe_lines;
        self.unsafe_lines += other.unsafe_lines;
    }

    fn total_lines(self) -> u64 {
        self.safe_lines + self.unsafe_lines
    }

    fn safe_percent(self) -> String {
        let total = self.total_lines();
        if total == 0 {
            "N/A".to_string()
        } else {
            format!("{:.2}%", (self.safe_lines as f64 / total as f64) * 100.0)
        }
    }
}

#[derive(Clone, Debug)]
struct Package {
    name: String,
    dir: PathBuf,
    rel_path: String,
}

struct GroupPlan {
    label: String,
    rel_path: String,
    packages: Vec<usize>,
}

struct OutputRow {
    scope: &'static str,
    group: String,
    package: String,
    relative_path: String,
    totals: Totals,
}

struct Cli {
    csv: bool,
    help: bool,
    selectors: Vec<String>,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let cli = parse_args(env::args().skip(1))?;
    if cli.help {
        print!("{HELP}");
        return Ok(());
    }
    if cli.selectors.is_empty() {
        return Err(
            "no selectors provided; pass directories or package names, or use `--list <FILE>`"
                .to_string(),
        );
    }

    let files = tracked_files()?;
    let packages = discover_packages(&files)?;
    let by_name = package_name_index(&packages);
    let groups = plan_groups(&cli.selectors, &packages, &by_name)?;
    let totals = scan_packages(&files, &packages, &groups)?;
    let rows = build_rows(&groups, &packages, &totals);

    let output = if cli.csv {
        render_csv(&rows)
    } else {
        render_table(&rows)
    };

    let stdout = io::stdout();
    let mut handle = stdout.lock();
    handle
        .write_all(output.as_bytes())
        .map_err(|error| format!("failed to write output: {error}"))?;
    Ok(())
}

fn parse_args<I>(args: I) -> Result<Cli, String>
where
    I: IntoIterator<Item = String>,
{
    let mut cli = Cli {
        csv: false,
        help: false,
        selectors: Vec::new(),
    };
    let mut args = args.into_iter();
    let mut parse_options = true;

    while let Some(arg) = args.next() {
        if parse_options {
            if arg == "--" {
                parse_options = false;
                continue;
            }
            if arg == "-h" || arg == "--help" {
                cli.help = true;
                continue;
            }
            if arg == "--csv" {
                cli.csv = true;
                continue;
            }
            if arg == "--list" {
                let file = args
                    .next()
                    .ok_or_else(|| "option `--list` requires a file path".to_string())?;
                append_list_selectors(&file, &mut cli.selectors)?;
                continue;
            }
            if let Some(file) = arg.strip_prefix("--list=") {
                if file.is_empty() {
                    return Err("option `--list=` requires a file path".to_string());
                }
                append_list_selectors(file, &mut cli.selectors)?;
                continue;
            }
            if arg.starts_with('-') && arg != "-" {
                return Err(format!(
                    "unknown option `{arg}`; run `safe-ratio --help` for usage"
                ));
            }
        }
        cli.selectors.push(arg);
    }

    Ok(cli)
}

fn append_list_selectors(file: &str, selectors: &mut Vec<String>) -> Result<(), String> {
    let contents = fs::read_to_string(file)
        .map_err(|error| format!("failed to read selector list `{file}`: {error}"))?;
    for line in contents.lines() {
        let item = line.trim();
        if item.is_empty() || item.starts_with('#') {
            continue;
        }
        selectors.push(item.to_string());
    }
    Ok(())
}

fn tracked_files() -> Result<Vec<PathBuf>, String> {
    let output = Command::new("git")
        .args(["ls-files", "-z"])
        .output()
        .map_err(|error| format!("failed to run `git ls-files -z`: {error}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "`git ls-files -z` failed with {}: {}",
            output.status,
            stderr.trim()
        ));
    }

    let stdout = String::from_utf8(output.stdout)
        .map_err(|_| "`git ls-files -z` returned a path that is not valid UTF-8".to_string())?;
    Ok(stdout
        .split('\0')
        .filter(|entry| !entry.is_empty())
        .map(PathBuf::from)
        .collect())
}

fn discover_packages(files: &[PathBuf]) -> Result<Vec<Package>, String> {
    let mut manifests: Vec<&PathBuf> = files
        .iter()
        .filter(|path| path.file_name() == Some(OsStr::new("Cargo.toml")))
        .collect();
    manifests.sort();

    let mut packages = Vec::new();
    for manifest in manifests {
        let source = fs::read_to_string(manifest)
            .map_err(|error| format!("failed to read `{}`: {error}", manifest.display()))?;
        let document: toml::Table = source
            .parse()
            .map_err(|error| format!("failed to parse `{}`: {error}", manifest.display()))?;

        let Some(package_value) = document.get("package") else {
            continue;
        };
        let package_table = package_value
            .as_table()
            .ok_or_else(|| format!("`{}`: [package] must be a TOML table", manifest.display()))?;
        let name = package_table
            .get("name")
            .and_then(|value| value.as_str())
            .ok_or_else(|| {
                format!(
                    "`{}`: [package] must define a string `name`",
                    manifest.display()
                )
            })?;

        let dir = manifest
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_path_buf();
        let rel_path = slash_path(&dir);
        packages.push(Package {
            name: name.to_string(),
            dir,
            rel_path,
        });
    }

    packages.sort_by(|left, right| {
        left.rel_path
            .cmp(&right.rel_path)
            .then_with(|| left.name.cmp(&right.name))
    });
    Ok(packages)
}

fn package_name_index(packages: &[Package]) -> HashMap<String, Vec<usize>> {
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, package) in packages.iter().enumerate() {
        by_name.entry(package.name.clone()).or_default().push(index);
    }
    by_name
}

fn plan_groups(
    selectors: &[String],
    packages: &[Package],
    by_name: &HashMap<String, Vec<usize>>,
) -> Result<Vec<GroupPlan>, String> {
    let mut seen = HashSet::new();
    let mut groups = Vec::with_capacity(selectors.len());

    for selector in selectors {
        let resolved = resolve_selector(selector, packages, by_name)?;
        let mut fresh_packages = Vec::new();
        for index in resolved.packages {
            if seen.insert(index) {
                fresh_packages.push(index);
            }
        }
        groups.push(GroupPlan {
            label: selector.clone(),
            rel_path: resolved.rel_path,
            packages: fresh_packages,
        });
    }

    Ok(groups)
}

struct ResolvedSelector {
    rel_path: String,
    packages: Vec<usize>,
}

fn resolve_selector(
    raw: &str,
    packages: &[Package],
    by_name: &HashMap<String, Vec<usize>>,
) -> Result<ResolvedSelector, String> {
    if Path::new(raw).is_dir() {
        let selected_dir = normalize_directory(raw)?;
        let matched: Vec<usize> = packages
            .iter()
            .enumerate()
            .filter(|(_, package)| is_within(&package.dir, &selected_dir))
            .map(|(index, _)| index)
            .collect();
        if matched.is_empty() {
            return Err(format!(
                "directory `{raw}` does not contain any tracked Cargo packages"
            ));
        }
        return Ok(ResolvedSelector {
            rel_path: display_rel_path(&selected_dir),
            packages: matched,
        });
    }

    if let Some(matches) = by_name.get(raw) {
        if matches.len() > 1 {
            let mut paths: Vec<String> = matches
                .iter()
                .map(|&index| display_rel_path(&packages[index].dir))
                .collect();
            paths.sort();
            return Err(format!(
                "ambiguous Cargo package name `{raw}`: matches {}",
                paths.join(", ")
            ));
        }
        let index = matches[0];
        return Ok(ResolvedSelector {
            rel_path: display_rel_path(&packages[index].dir),
            packages: vec![index],
        });
    }

    Err(format!(
        "unknown selector `{raw}`: not a directory and no Cargo package has that exact name"
    ))
}

fn normalize_directory(raw: &str) -> Result<PathBuf, String> {
    let mut normalized = PathBuf::new();
    for component in Path::new(raw).components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => normalized.push(part),
            Component::ParentDir => {
                if !normalized.pop() {
                    return Err(format!(
                        "directory selector `{raw}` escapes the current directory"
                    ));
                }
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "directory selector `{raw}` must be relative to the current directory"
                ));
            }
        }
    }
    Ok(normalized)
}

fn is_within(package_dir: &Path, selected_dir: &Path) -> bool {
    if selected_dir.as_os_str().is_empty() {
        return true;
    }
    package_dir.starts_with(selected_dir)
}

fn scan_packages(
    files: &[PathBuf],
    packages: &[Package],
    groups: &[GroupPlan],
) -> Result<Vec<Totals>, String> {
    let selected: HashSet<usize> = groups
        .iter()
        .flat_map(|group| group.packages.iter().copied())
        .collect();

    let mut package_dirs: HashMap<PathBuf, usize> = HashMap::with_capacity(packages.len());
    for (index, package) in packages.iter().enumerate() {
        package_dirs.insert(package.dir.clone(), index);
    }

    let mut totals = vec![Totals::default(); packages.len()];
    let mut rust_files: Vec<&PathBuf> = files
        .iter()
        .filter(|path| path.extension() == Some(OsStr::new("rs")))
        .collect();
    rust_files.sort();

    for file in rust_files {
        let Some(package_index) = nearest_package(file, &package_dirs) else {
            continue;
        };
        if !selected.contains(&package_index) {
            continue;
        }

        let source = fs::read_to_string(file)
            .map_err(|error| format!("failed to read `{}`: {error}", file.display()))?;
        let (safe_lines, unsafe_lines) = loc::count_lines(&source)
            .map_err(|error| format!("failed to count lines in `{}`: {error}", file.display()))?;
        let entry = &mut totals[package_index];
        entry.file_count += 1;
        entry.safe_lines += safe_lines as u64;
        entry.unsafe_lines += unsafe_lines as u64;
    }

    Ok(totals)
}

fn nearest_package(file: &Path, package_dirs: &HashMap<PathBuf, usize>) -> Option<usize> {
    let mut current = file.parent();
    while let Some(dir) = current {
        if let Some(&index) = package_dirs.get(dir) {
            return Some(index);
        }
        current = dir.parent();
    }
    None
}

fn build_rows(groups: &[GroupPlan], packages: &[Package], totals: &[Totals]) -> Vec<OutputRow> {
    let mut rows = Vec::new();
    let mut overall = Totals::default();

    for group in groups {
        let mut subtotal = Totals::default();
        for &index in &group.packages {
            let package_total = totals[index];
            subtotal.add(package_total);
            overall.add(package_total);
            rows.push(OutputRow {
                scope: "component",
                group: group.label.clone(),
                package: packages[index].name.clone(),
                relative_path: display_rel_path(&packages[index].dir),
                totals: package_total,
            });
        }
        rows.push(OutputRow {
            scope: "group",
            group: group.label.clone(),
            package: String::new(),
            relative_path: group.rel_path.clone(),
            totals: subtotal,
        });
    }

    rows.push(OutputRow {
        scope: "overall",
        group: String::new(),
        package: String::new(),
        relative_path: ".".to_string(),
        totals: overall,
    });
    rows
}

fn render_csv(rows: &[OutputRow]) -> String {
    let mut output = String::from(
        "scope,group,package,relative_path,file_count,safe_lines,unsafe_lines,total_lines,safe_percent\n",
    );
    for row in rows {
        let fields = [
            row.scope.to_string(),
            row.group.clone(),
            row.package.clone(),
            row.relative_path.clone(),
            row.totals.file_count.to_string(),
            row.totals.safe_lines.to_string(),
            row.totals.unsafe_lines.to_string(),
            row.totals.total_lines().to_string(),
            row.totals.safe_percent(),
        ];
        for (index, field) in fields.iter().enumerate() {
            if index > 0 {
                output.push(',');
            }
            output.push_str(&escape_csv(field));
        }
        output.push('\n');
    }
    output
}

fn escape_csv(field: &str) -> String {
    let needs_quotes = field.contains(',')
        || field.contains('"')
        || field.contains('\n')
        || field.contains('\r')
        || field.trim() != field;
    if !needs_quotes {
        return field.to_string();
    }

    let mut escaped = String::with_capacity(field.len() + 2);
    escaped.push('"');
    for ch in field.chars() {
        if ch == '"' {
            escaped.push('"');
        }
        escaped.push(ch);
    }
    escaped.push('"');
    escaped
}

fn render_table(rows: &[OutputRow]) -> String {
    let headers = [
        "scope".to_string(),
        "group".to_string(),
        "package".to_string(),
        "relative_path".to_string(),
        "file_count".to_string(),
        "safe_lines".to_string(),
        "unsafe_lines".to_string(),
        "total_lines".to_string(),
        "safe_percent".to_string(),
    ];

    let mut data: Vec<[String; 9]> = Vec::with_capacity(rows.len());
    for row in rows {
        data.push([
            row.scope.to_string(),
            row.group.clone(),
            row.package.clone(),
            row.relative_path.clone(),
            row.totals.file_count.to_string(),
            row.totals.safe_lines.to_string(),
            row.totals.unsafe_lines.to_string(),
            row.totals.total_lines().to_string(),
            row.totals.safe_percent(),
        ]);
    }

    let mut widths: Vec<usize> = headers.iter().map(|field| field.len()).collect();
    for fields in &data {
        for (index, field) in fields.iter().enumerate() {
            widths[index] = widths[index].max(field.chars().count());
        }
    }

    let right_aligned = [false, false, false, false, true, true, true, true, true];
    let mut output = String::new();
    push_table_row(&mut output, &headers, &widths, &right_aligned);
    let mut separator = String::new();
    for (index, width) in widths.iter().enumerate() {
        if index > 0 {
            separator.push_str("  ");
        }
        separator.push_str(&"-".repeat(*width));
    }
    separator.push('\n');
    output.push_str(&separator);

    let multiple_groups = rows.iter().filter(|row| row.scope == "group").count() > 1;
    for (row, fields) in rows.iter().zip(&data) {
        push_table_row(&mut output, fields, &widths, &right_aligned);
        if multiple_groups && row.scope == "group" {
            output.push_str(&separator);
        }
    }
    output
}

fn push_table_row(
    output: &mut String,
    fields: &[String],
    widths: &[usize],
    right_aligned: &[bool],
) {
    for (index, field) in fields.iter().enumerate() {
        if index > 0 {
            output.push_str("  ");
        }
        let padding = widths[index].saturating_sub(field.chars().count());
        if right_aligned[index] {
            for _ in 0..padding {
                output.push(' ');
            }
            output.push_str(field);
        } else {
            output.push_str(field);
            for _ in 0..padding {
                output.push(' ');
            }
        }
    }
    output.push('\n');
}

fn slash_path(path: &Path) -> String {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn display_rel_path(path: &Path) -> String {
    let rendered = slash_path(path);
    if rendered.is_empty() {
        ".".to_string()
    } else {
        rendered
    }
}
