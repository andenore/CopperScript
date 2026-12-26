//! `copper query BOARD obligations`: what the packages a board uses ask of the board that uses them.
//!
//! A part's README may carry a `## Board obligations` section (any `##` heading ending in "obligations", with or
//! without a remark in brackets): copper to clear, lands to add, parts to place near a pin. No check knows them, so
//! this lists each one for every imported package, with the components that use it.

use std::collections::VecDeque;
use std::path::Path;

use copper_json::{Object, Value};
use copper_lang::packages::PackageResolver;
use copper_lang::syntax::Location;
use indexmap::{IndexMap, IndexSet};

/// The items under the obligation headings of a README, each on one line.
fn section_items(readme: &str) -> Vec<String> {
    let (mut items, mut inside, mut open) = (Vec::<String>::new(), false, false);
    for line in readme.lines() {
        if let Some(heading) = line.strip_prefix("## ").or_else(|| line.strip_prefix("# ")) {
            let name = heading.split('(').next().unwrap_or_default().trim().to_ascii_lowercase();
            (inside, open) = (name.ends_with("obligations"), false);
            continue;
        }
        if !inside {
            continue;
        }
        let text = line.trim();
        if let Some(item) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            items.push(item.trim().to_owned());
            open = true;
        } else if text.is_empty() {
            open = false;
        } else if open && let Some(last) = items.last_mut() {
            last.push(' ');
            last.push_str(text);
        } else {
            // A paragraph beside the list can hold a condition: keep it.
            items.push(text.to_owned());
            open = true;
        }
    }
    items
}

fn imports(source: &str) -> impl Iterator<Item = &str> {
    source.lines().filter_map(|line| {
        let rest = line.trim_start().strip_prefix("import ")?;
        rest.split('"').nth(1)
    })
}

fn declared_parts(source: &str) -> impl Iterator<Item = &str> {
    source.lines().filter_map(|line| line.strip_prefix("part ")?.split([' ', '{', ':']).find(|name| !name.is_empty()))
}

/// `components`: reference and part (`alias.NAME`) of every component.
pub fn obligations(
    board: &Path,
    components: &[(String, String)],
    locked: bool,
    offline: bool,
) -> Result<Value, String> {
    let mut resolver = PackageResolver::for_source(board, locked, offline).map_err(|e| e.to_string())?;
    let mut users: IndexMap<&str, Vec<&str>> = IndexMap::new();
    for (reference, part) in components {
        users.entry(part.rsplit('.').next().unwrap_or(part)).or_default().push(reference);
    }
    let read = |path: &Path| std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()));
    let mut queue: VecDeque<String> = imports(&read(board)?).map(str::to_owned).collect();
    let mut seen: IndexSet<String> = IndexSet::new();
    let mut packages: Vec<(String, Value)> = Vec::new();
    while let Some(import) = queue.pop_front() {
        if !seen.insert(import.clone()) {
            continue;
        }
        let at = Location { filename: board.display().to_string().into(), offset: 0, line: 1, column: 1 };
        // The compiler's built-in libraries are no packages and carry no README.
        let Ok(package) = resolver.resolve(&import, &at) else { continue };
        let mut references: IndexSet<&str> = IndexSet::new();
        for path in resolver.source_paths(&package.directory) {
            let source = read(&path)?;
            queue.extend(imports(&source).map(str::to_owned));
            for part in declared_parts(&source) {
                references.extend(users.get(part).into_iter().flatten().copied());
            }
        }
        let items = match std::fs::read_to_string(package.directory.join("README.md")) {
            Ok(readme) => section_items(&readme),
            Err(_) => continue,
        };
        if items.is_empty() {
            continue;
        }
        let texts = |items: &mut dyn Iterator<Item = &str>| Value::Array(items.map(Value::from).collect());
        let mut entry = Object::new();
        entry.insert("package".into(), Value::from(import.as_str()));
        entry.insert("components".into(), texts(&mut references.iter().copied()));
        entry.insert("obligations".into(), texts(&mut items.iter().map(String::as_str)));
        packages.push((import, Value::Object(entry)));
    }
    packages.sort_by(|a, b| a.0.cmp(&b.0));
    let mut result = Object::new();
    result.insert("schema".into(), Value::from("copperscript.query/v1"));
    result.insert("query".into(), Value::from("obligations"));
    result.insert("packages".into(), Value::Array(packages.into_iter().map(|(_, value)| value).collect()));
    Ok(Value::Object(result))
}

pub fn render(result: &Value) -> String {
    let list = |value: &Value, key: &str| -> Vec<String> {
        let items = value.get(key).and_then(Value::as_array);
        items.into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
    };
    let packages = result.get("packages").and_then(Value::as_array).unwrap_or_default();
    let mut lines = Vec::new();
    for package in packages {
        let name = package.get("package").and_then(Value::as_str).unwrap_or_default();
        let users = list(package, "components");
        lines.push(if users.is_empty() { name.to_owned() } else { format!("{name}: {}", users.join(", ")) });
        lines.extend(list(package, "obligations").iter().map(|item| format!("  - {item}")));
    }
    lines.push(format!(
        "{} package(s) with obligations; no check covers them: settle each in the source or record why not",
        packages.len()
    ));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_come_from_obligation_headings_only_and_join_their_lines() {
        let readme = "# Jack\n- not this\n\n## Board obligations (edge launch)\n\n- Clear the ground\n  under it.\n- Solder both.\n\nOnly on thin boards.\n\n## Evidence\n- nor this\n";
        assert_eq!(section_items(readme), ["Clear the ground under it.", "Solder both.", "Only on thin boards."]);
        assert!(section_items("# Jack\n\nObligations: none\n").is_empty());
    }

    #[test]
    fn imports_and_parts_are_read_from_source() {
        let source =
            "part JACK {\n}\nmodule M {\n    import a \"host/lib/a\";\n    // import b\n}\npart PLUG: base {\n";
        assert_eq!(imports(source).collect::<Vec<_>>(), ["host/lib/a"]);
        assert_eq!(declared_parts(source).collect::<Vec<_>>(), ["JACK", "PLUG"]);
    }
}
