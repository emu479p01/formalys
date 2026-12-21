//! Business-table SQL stays inside the data engine and metadata sync.
use std::fs;
use std::path::Path;

#[test]
fn business_sql_stays_in_the_data_engine() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut stack = vec![root.clone()];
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
            let allowed = relative.starts_with("data") || relative.starts_with("meta");
            if allowed {
                continue;
            }
            let source = fs::read_to_string(&path).unwrap();
            for needle in ["FROM \"", "INTO \"", "UPDATE \"", "JOIN \""] {
                if source.contains(needle) {
                    panic!(
                        "{} contains business SQL ({needle}); only src/data and metadata sync may touch business tables",
                        relative.display()
                    );
                }
            }
        }
    }
}
