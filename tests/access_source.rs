//! Business-table SQL stays inside the data engine and metadata sync.
use std::fs;
use std::path::Path;

#[test]
fn business_sql_stays_in_the_data_engine() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut stack = vec![root.clone()];
    let mut failures = Vec::new();
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
                continue;
            }
            let relative = path.strip_prefix(&root).unwrap();
            if relative.starts_with("data")
                || relative.starts_with("web")
                || relative == Path::new("store.rs")
                || relative == Path::new("server.rs")
            {
                continue;
            }
            let source = fs::read_to_string(&path).unwrap();
            for literal in string_literals(&source) {
                if !looks_like_sql(&literal) {
                    continue;
                }
                for table in table_names(&literal) {
                    if allowed_table(&table) || known_orphan_purge(relative, &literal, &table) {
                        continue;
                    }
                    failures.push(format!("{} touches '{table}'", relative.display()));
                }
            }
        }
    }
    failures.sort();
    failures.dedup();
    assert!(
        failures.is_empty(),
        "business SQL outside src/data:\n{}",
        failures.join("\n")
    );
}

// The designer worker owns this physical orphan purge. Keep the exception
// specific to its existing statement until the operation moves to src/data.
fn known_orphan_purge(path: &Path, sql: &str, table: &str) -> bool {
    path == Path::new("http/routes/designer.rs")
        && sql == "DROP TABLE IF EXISTS \"{ident}\""
        && table == "{ident}"
}

fn allowed_table(name: &str) -> bool {
    let trimmed = name.trim_matches('"');
    trimmed.to_ascii_lowercase().starts_with("fw_")
        || trimmed.eq_ignore_ascii_case("web_identity")
        || trimmed.to_ascii_lowercase().starts_with("sqlite_")
        || trimmed == "test_owner"
}

fn string_literals(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = source.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            i += 1;
            let mut literal = String::new();
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    literal.push(bytes[i + 1] as char);
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    break;
                }
                literal.push(bytes[i] as char);
                i += 1;
            }
            out.push(literal);
        }
        i += 1;
    }
    out
}

fn table_names(source: &str) -> Vec<String> {
    let mut names = Vec::new();
    // Pad to match keywords at the very start of the SQL, including UPDATE.
    let source = format!(
        " {}",
        source.split_whitespace().collect::<Vec<_>>().join(" ")
    );
    let lowered = source.to_ascii_lowercase();
    for keyword in [
        " from ",
        " into ",
        " update ",
        " join ",
        "drop table if exists ",
        "drop table ",
        "alter table ",
        "create table ",
    ] {
        let mut search = 0;
        while let Some(index) = lowered[search..].find(keyword) {
            let start = search + index + keyword.len();
            if let Some(name) = read_ident(&source[start..])
                && (looks_like_table(&name) || name.starts_with('{'))
            {
                names.push(name);
            }
            search = start;
        }
    }
    names
}

fn looks_like_sql(literal: &str) -> bool {
    let lowered = literal
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    lowered.contains("select ")
        || lowered.contains("insert ")
        || lowered.contains("update ")
        || lowered.contains("delete ")
        || lowered.contains("drop table")
        || lowered.contains("alter table")
        || lowered.contains("create table")
}

fn looks_like_table(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && name.chars().any(|c| c.is_ascii_alphabetic())
        && !matches!(
            upper.as_str(),
            "SET" | "WHERE" | "SELECT" | "FROM" | "INTO" | "TABLE" | "VALUES" | "JOIN" | "IF"
        )
}

fn read_ident(source: &str) -> Option<String> {
    let trimmed = source.trim_start();
    if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"')?;
        return Some(rest[..end].to_string());
    }
    if let Some(rest) = trimmed.strip_prefix('{') {
        let end = rest.find('}')? + 2;
        return Some(trimmed[..end].to_string());
    }
    let ident: String = trimmed
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    if ident.is_empty() { None } else { Some(ident) }
}

#[test]
fn source_check_detects_escaped_quotes_and_multiple_sql_spellings() {
    let source = r#"let a = "select name from \"Business_Table\"";
                    let b = "uPdAtE Business_Table SET name=?1";
                    let c = "select name
                               from Business_Table";
                    let d = "delete from Business_Table";"#;
    for literal in string_literals(source) {
        assert!(looks_like_sql(&literal));
        assert_eq!(table_names(&literal), ["Business_Table"], "{literal}");
    }
}

#[test]
fn source_check_detects_dynamic_table_identifiers() {
    assert_eq!(table_names("DROP TABLE IF EXISTS \"{ident}\""), ["{ident}"]);
    assert_eq!(
        table_names("SELECT * FROM {quoted_table}"),
        ["{quoted_table}"]
    );
}
