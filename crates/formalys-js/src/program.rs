//! The executable artifacts of one metadata revision, in Emu's execution order.

use std::cmp::Ordering;
use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const LAYERS: [&str; 5] = ["SYS", "ISV", "LOC", "DEV", "CUS"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Transactional,
    Async,
}

#[derive(Clone, Debug, Serialize)]
pub struct Script {
    pub name: String,
    pub code: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Function {
    pub name: String,
    pub code: String,
    pub mode: Mode,
    /// Chain of command, innermost first.
    pub extensions: Vec<Script>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Program {
    /// Have the host authorize record initialization before handlers run.
    #[serde(rename = "authorizeCreate")]
    pub authorize_create: bool,
    /// `{ name, fields: [{ name, type, default?, encrypted? }] }` of effective tables.
    pub tables: Vec<Value>,
    pub scripts: Vec<Script>,
    pub functions: Vec<Function>,
}

#[derive(Deserialize)]
struct Artifact {
    kind: String,
    name: String,
    #[serde(default)]
    layer: Option<String>,
    #[serde(default)]
    code: String,
    #[serde(default, rename = "executionMode")]
    mode: Mode,
    #[serde(default)]
    script: Option<String>,
    #[serde(default)]
    function: Option<String>,
}

impl Artifact {
    fn rank(&self) -> usize {
        let layer = self.layer.as_deref().unwrap_or("SYS");
        LAYERS.iter().position(|l| *l == layer).unwrap_or(0)
    }
    fn by_layer_name(&self, other: &Self) -> Ordering {
        self.rank()
            .cmp(&other.rank())
            .then_with(|| compare_names(&self.name, &other.name))
    }
    fn unit(&self) -> Script {
        Script {
            name: self.name.clone(),
            code: self.code.clone(),
        }
    }
}

impl Program {
    /// Orders `script`, `scriptExtension`, `function` and `functionExtension`
    /// artifacts as Emu does. Each artifact carries its resolved `layer`; other
    /// kinds are ignored. Validation belongs to the metadata registry.
    pub fn new(tables: Vec<Value>, artifacts: &[Value]) -> Result<Self, serde_json::Error> {
        let mut all = Vec::new();
        for value in artifacts {
            let artifact = Artifact::deserialize(value)?;
            if matches!(
                artifact.kind.as_str(),
                "script" | "scriptExtension" | "function" | "functionExtension"
            ) {
                all.push(artifact);
            }
        }
        all.sort_by(Artifact::by_layer_name);
        let of = |kind: &'static str| all.iter().filter(move |a| a.kind == kind);

        // Each base script is followed by its extensions; extensions of an
        // unknown base run last.
        let mut scripts = Vec::new();
        for base in of("script") {
            scripts.push(base.unit());
            scripts.extend(
                of("scriptExtension")
                    .filter(|e| e.script.as_deref() == Some(&base.name))
                    .map(Artifact::unit),
            );
        }
        scripts.extend(
            of("scriptExtension")
                .filter(|e| !of("script").any(|b| e.script.as_deref() == Some(&b.name)))
                .map(Artifact::unit),
        );

        // A function with the same name in a higher layer replaces the lower one.
        let functions = of("function")
            .enumerate()
            .filter(|(index, f)| !of("function").skip(index + 1).any(|o| o.name == f.name))
            .map(|(_, f)| Function {
                name: f.name.clone(),
                code: f.code.clone(),
                mode: f.mode,
                extensions: of("functionExtension")
                    .filter(|e| e.function.as_deref() == Some(&f.name))
                    .map(Artifact::unit)
                    .collect(),
            })
            .collect();

        Ok(Self {
            authorize_create: false,
            tables,
            scripts,
            functions,
        })
    }
}

#[derive(Serialize)]
struct Wire<'a> {
    #[serde(rename = "authorizeCreate")]
    authorize_create: bool,
    #[serde(rename = "checkWords")]
    check_words: bool,
    tables: &'a [Value],
    scripts: &'a [Script],
    functions: Vec<Value>,
}

/// A program as workers receive it: written once, sent to every worker of the
/// same metadata.
#[derive(Debug)]
pub struct Prepared {
    pub(crate) wire: String,
    /// Functions whose code a worker asks for when it is first used.
    pub(crate) on_demand: HashMap<String, String>,
    pub(crate) modes: HashMap<String, Mode>,
    code_bytes: usize,
    load_bytes: usize,
}

impl Prepared {
    /// Every function is compiled at the start, and a product program is
    /// refused the words the runtime does not offer: the check of code before
    /// it is published.
    pub fn to_check(program: &Program) -> Self {
        Self::write(program, false)
    }

    /// For published code, which passed that check. Only scripts are sent at
    /// the start: they register handlers, so they always load.
    pub fn to_serve(program: &Program) -> Self {
        Self::write(program, true)
    }

    fn write(program: &Program, on_demand: bool) -> Self {
        let size =
            |f: &Function| f.code.len() + f.extensions.iter().map(|e| e.code.len()).sum::<usize>();
        let scripts: usize = program.scripts.iter().map(|s| s.code.len()).sum();
        let functions: usize = program.functions.iter().map(size).sum();
        let mut held = HashMap::new();
        let entries = program
            .functions
            .iter()
            .map(|f| {
                if on_demand && !f.code.is_empty() {
                    held.insert(f.name.clone(), json!(f).to_string());
                    json!({ "name": f.name, "mode": f.mode, "lazy": true })
                } else {
                    json!(f)
                }
            })
            .collect();
        let wire = serde_json::to_string(&Wire {
            authorize_create: program.authorize_create,
            check_words: program.authorize_create && !on_demand,
            tables: &program.tables,
            scripts: &program.scripts,
            functions: entries,
        })
        .expect("strings, numbers and lists");
        Self {
            wire,
            on_demand: held,
            modes: program
                .functions
                .iter()
                .map(|f| (f.name.clone(), f.mode))
                .collect(),
            code_bytes: scripts + functions,
            load_bytes: scripts + if on_demand { 0 } else { functions },
        }
    }

    /// The bytes a worker receives: the program as JSON, in which some
    /// characters take up to six bytes.
    pub fn wire_bytes(&self) -> usize {
        self.wire.len()
    }

    /// All script code of the metadata.
    pub fn code_bytes(&self) -> usize {
        self.code_bytes
    }

    /// The code a worker compiles before it can serve a request.
    pub fn load_bytes(&self) -> usize {
        self.load_bytes
    }
}

/// Emu orders names with `localeCompare`. For the characters artifact names may
/// use (`A-Z a-z 0-9 _ - .`) that is: `_` < `-` < `.` < digits < letters without
/// case, then lowercase before uppercase.
pub fn compare_names(a: &str, b: &str) -> Ordering {
    fn primary(c: char) -> (u8, char) {
        match c {
            '_' => (0, c),
            '-' => (1, c),
            '.' => (2, c),
            '0'..='9' => (3, c),
            _ => (4, c.to_ascii_lowercase()),
        }
    }
    a.chars()
        .map(primary)
        .cmp(b.chars().map(primary))
        .then_with(|| {
            a.chars()
                .map(|c| c.is_ascii_uppercase())
                .cmp(b.chars().map(|c| c.is_ascii_uppercase()))
        })
}
