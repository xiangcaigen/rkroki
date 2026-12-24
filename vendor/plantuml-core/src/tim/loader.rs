//! Running the preprocessor over one diagram block (`TimLoader`, `BlockUml`).

use super::context::{PreprocessingArtifact, TContext};
use super::expr::TValue;
use super::memory::{TMemory, TVariableScope};
use super::resolver::Resolver;
use super::EaterException;
use crate::text::StringLocated;
use std::collections::HashMap;
use std::rc::Rc;

/// Predefined variables and environment (`Defines`).
#[derive(Debug, Clone, Default)]
pub struct Defines {
    pub environment: HashMap<String, String>,
    pub values: Vec<(String, TValue)>,
}

impl Defines {
    pub fn new() -> Self {
        let mut d = Defines::default();
        d.environment
            .insert("PLANTUML_VERSION".to_string(), crate::VERSION.to_string());
        d
    }

    pub fn define(&mut self, name: &str, value: &str) {
        self.values.push((name.to_string(), TValue::text(value)));
    }

    pub fn override_filename(&mut self, filename: &str) {
        self.environment
            .insert("filename".to_string(), filename.to_string());
        let no_ext = filename.rsplit_once('.').map_or(filename, |(n, _)| n);
        self.environment
            .insert("filenameNoExtension".to_string(), no_ext.to_string());
    }

    pub fn override_dir_path(&mut self, dir: &str) {
        self.environment
            .insert("dirpath".to_string(), dir.replace('\\', "/"));
    }
}

/// Result of preprocessing one block.
pub struct Preprocessed {
    pub lines: Vec<StringLocated>,
    pub artifact: PreprocessingArtifact,
    pub error: Option<EaterException>,
}

/// Splits lines holding `Jaws.BLOCK_E1_BREAKLINE` outside of `{{ }}` (`mutateExpandsBreakline`).
pub fn mutate_expands(lines: &mut Vec<StringLocated>) {
    let mut i = 0;
    while i < lines.len() {
        if !lines[i].string().contains('\u{e103}') {
            i += 1;
            continue;
        }
        let sl = lines[i].clone();
        let chars: Vec<char> = sl.string().chars().collect();
        let mut pending = String::new();
        let mut level = 0;
        let mut first_written = false;
        let mut inserted = 0;
        let mut j = 0;
        while j < chars.len() {
            let ch = chars[j];
            if ch == '{' && chars.get(j + 1) == Some(&'{') {
                level += 1;
            } else if ch == '}' && chars.get(j + 1) == Some(&'}') {
                level -= 1;
            }
            if level > 0 {
                pending.push(ch);
            } else if ch == '\u{e103}' {
                let piece = StringLocated::new(std::mem::take(&mut pending), sl.location());
                if !first_written {
                    lines[i] = piece;
                    first_written = true;
                } else {
                    lines.insert(i + 1 + inserted, piece);
                    inserted += 1;
                }
            } else {
                pending.push(ch);
            }
            j += 1;
        }
        let tail = StringLocated::new(pending, sl.location());
        if !first_written {
            lines[i] = tail;
        } else {
            lines.insert(i + 1 + inserted, tail);
            inserted += 1;
        }
        i += inserted + 1;
    }
}

// Keep a small working set per thread. Retain only the literal imports and immutable library
// state, never user statements, their results or the caller's resolver.
struct Prelude {
    charge: usize,
    namespace: std::any::TypeId,
    header: Vec<StringLocated>,
    context: TContext,
    memory: TMemory,
}

const MAX_PRELUDES: usize = 4;
const SOURCE_LIMIT: usize = 96 * 1024;
// Charge the source, header and expanded lines (including line storage).
// This is a retention budget, not an estimate of allocator or process RSS.
const PRELUDE_BUDGET: usize = 384 * 1024;
thread_local! {
    static PRELUDES: std::cell::RefCell<Vec<Prelude>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn remember(saved: Prelude) {
    if saved.charge > PRELUDE_BUDGET {
        return;
    }
    PRELUDES.with(|slot| {
        let mut entries = slot.borrow_mut();
        let mut used = entries.iter().map(|p| p.charge).sum::<usize>();
        while entries.len() >= MAX_PRELUDES || used + saved.charge > PRELUDE_BUDGET {
            used -= entries.remove(0).charge;
        }
        entries.push(saved);
    });
}

fn literal_include(line: &StringLocated) -> Option<&str> {
    if line.len() > 192 {
        return None;
    }
    let path = line
        .trimmed_str()
        .strip_prefix("!include <")?
        .strip_suffix('>')?;
    (path.len() <= 160
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/_.-".contains(&b)))
    .then_some(path)
}

fn load_prelude(raw: &[StringLocated], cx: &mut TContext, mem: &mut TMemory) -> Option<usize> {
    if raw.first()?.string() != "@startuml" {
        return None;
    }
    let resolver = &cx.resolver;
    let namespace = resolver.immutable_stdlib_namespace(literal_include(raw.get(1)?)?)?;
    let paths: Vec<_> = raw[1..]
        .iter()
        .take(12)
        .map_while(literal_include)
        .take_while(|p| resolver.immutable_stdlib_namespace(p) == Some(namespace))
        .collect();
    let end = paths.len() + 1;
    let header = &raw[..end];
    let hit = PRELUDES.with(|slot| {
        let mut entries = slot.borrow_mut();
        let pos = entries.iter().rposition(|saved| {
            saved.namespace == namespace
                && saved.header == header
                && saved.context.environment == cx.environment
        })?;
        entries[pos..].rotate_left(1);
        let saved = entries.last()?;
        Some((
            saved.context.library_snapshot(resolver.clone())?,
            saved.memory.detached_globals()?,
        ))
    });
    if let Some((context, memory)) = hit {
        *cx = context;
        *mem = memory;
        return Some(end);
    }
    // Bound source size as well as import count. Avoid retaining large packs.
    let mut budget = SOURCE_LIMIT;
    for path in paths {
        for line in resolver.stdlib_lines(path)?.iter() {
            budget = budget.checked_sub(line.len() + std::mem::size_of::<StringLocated>())?;
        }
    }
    let mut context = TContext::new(cx.environment.clone(), resolver.clone());
    let mut memory = TMemory::new_global();
    // A failed or incomplete import goes through the original full-block path
    // to preserve error locations and open control-flow scopes.
    context
        .execute_lines(&mut memory, header, None, false)
        .ok()?;
    if context.result_list.len() > 2048
        || context
            .result_list
            .iter()
            .map(StringLocated::len)
            .sum::<usize>()
            > 128 * 1024
    {
        return None;
    }
    let charge = SOURCE_LIMIT - budget
        + header
            .iter()
            .chain(&context.result_list)
            .map(|line| line.len() + std::mem::size_of::<StringLocated>())
            .sum::<usize>();
    let saved = Prelude {
        charge,
        namespace,
        header: header.to_vec(),
        context: context.library_snapshot(Rc::new(super::resolver::NoResolver))?,
        memory: memory.detached_globals()?,
    };
    remember(saved);
    *cx = context;
    *mem = memory;
    Some(end)
}

pub fn preprocess(
    block: Vec<StringLocated>,
    defines: &Defines,
    resolver: Rc<dyn Resolver>,
    definitions: HashMap<String, Vec<String>>,
) -> Preprocessed {
    let mut raw = crate::preproc::remove_yaml_header_lines(block);
    // No variable definitions, directives, comments or builtin calls:
    // the TIM filters would only copy these lines and their locations.
    if defines.values.is_empty()
        && raw.iter().all(|line| {
            let s = line.string();
            !s.trim_start().starts_with(['!', '\''])
                && !s.contains("/'")
                && !s.contains(['%', '\n'])
        })
    {
        mutate_expands(&mut raw);
        return Preprocessed {
            lines: raw,
            artifact: Default::default(),
            error: None,
        };
    }
    let mut cx = TContext::new(defines.environment.clone(), resolver);
    cx.definitions = definitions;
    let mut global = TMemory::new_global();
    let first = raw
        .first()
        .cloned()
        .unwrap_or_else(|| StringLocated::new("", None));
    let mut error = None;
    for (name, value) in &defines.values {
        if let Err(e) =
            global.put_variable(name, value.clone(), Some(TVariableScope::Global), &first)
        {
            error = Some(e);
        }
    }
    if error.is_none() {
        let start = if defines.values.is_empty()
            && cx.definitions.is_empty()
            && defines.environment.len() == 1
            && defines
                .environment
                .get("PLANTUML_VERSION")
                .map(String::as_str)
                == Some(crate::VERSION)
        {
            load_prelude(&raw, &mut cx, &mut global).unwrap_or(0)
        } else {
            0
        };
        if let Err(e) = cx.execute_lines(&mut global, &raw[start..], None, false) {
            cx.result_list.push(e.location.clone());
            error = Some(e);
        }
    }
    let mut lines = std::mem::take(&mut cx.result_list);
    mutate_expands(&mut lines);
    Preprocessed {
        lines,
        artifact: cx.artifact,
        error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tim::resolver::{MemoryResolver, NoResolver};

    #[test]
    fn cached_imports_restore_globals_and_functions_without_user_writes() {
        #[derive(Default)]
        struct Fixed(std::cell::Cell<usize>);
        impl Resolver for Fixed {
            fn read_file(
                &self,
                _: &str,
                _: Option<&str>,
            ) -> Option<super::super::resolver::ResolvedFile> {
                None
            }
            fn immutable_stdlib_namespace(&self, _: &str) -> Option<std::any::TypeId> {
                Some(std::any::TypeId::of::<Self>())
            }
            fn read_stdlib(&self, name: &str) -> Option<String> {
                self.0.set(self.0.get() + 1);
                match name {
                    "a" => Some("!$color = \"blue\"\n!define Label(x) x-$color".into()),
                    "b" => Some("!$color = \"green\"\n!define Label(x) x-$color".into()),
                    "c" | "d" | "e" => Some("!$color = \"other\"".into()),
                    _ => None,
                }
            }
        }
        let lib = Rc::new(Fixed::default());
        let render = |text: &str| {
            let raw = crate::preproc::read_lines(text);
            let p = preprocess(raw, &Defines::new(), lib.clone(), HashMap::new());
            assert!(p.error.is_none(), "{:?}", p.error);
            p.lines
                .into_iter()
                .map(|l| l.string().to_owned())
                .collect::<Vec<_>>()
        };
        let first = render("@startuml\n!include <a>\n!$color = \"red\"\n!define Label(x) changed\nLabel(test)\n@enduml");
        assert_eq!(first[1], "changed");
        let count = lib.0.get();
        assert!(count > 0);
        assert_eq!(
            render("@startuml\n!include <a>\nLabel(test)\n@enduml")[1],
            "test-blue"
        );
        assert_eq!(lib.0.get(), count, "expected a cached import");
        assert_eq!(
            render("@startuml\n!include <b>\nLabel(test)\n@enduml")[1],
            "test-green"
        );
        assert!(lib.0.get() > count);
        let count = lib.0.get();
        assert_eq!(
            render("@startuml\n!include <a>\nLabel(test)\n@enduml")[1],
            "test-blue"
        );
        assert_eq!(lib.0.get(), count);
        for name in ["c", "d", "e"] {
            render(&format!("@startuml\n!include <{name}>\n@enduml"));
        }
        let count = lib.0.get();
        render("@startuml\n!include <a>\n@enduml");
        assert_eq!(lib.0.get(), count, "recently used entry should survive");
        render("@startuml\n!include <b>\n@enduml");
        assert!(lib.0.get() > count, "least recent entry must be reloaded");
    }

    #[test]
    fn prelude_budget_evicts_before_the_entry_limit() {
        PRELUDES.with(|s| s.borrow_mut().clear());
        let make = |charge| Prelude {
            charge,
            namespace: std::any::TypeId::of::<NoResolver>(),
            header: vec![],
            context: TContext::without_resolver(HashMap::new()),
            memory: TMemory::new_global(),
        };
        remember(make(PRELUDE_BUDGET / 2));
        remember(make(PRELUDE_BUDGET / 2 + 1));
        remember(make(PRELUDE_BUDGET + 1));
        PRELUDES.with(|s| {
            assert_eq!(s.borrow().len(), 1);
            assert_eq!(s.borrow()[0].charge, PRELUDE_BUDGET / 2 + 1);
        });
    }

    fn run(src: &str) -> Vec<String> {
        let blocks = crate::preproc::split_blocks(src, &[]);
        let p = preprocess(
            blocks[0].clone(),
            &Defines::new(),
            Rc::new(NoResolver),
            HashMap::new(),
        );
        assert!(p.error.is_none(), "{:?}", p.error);
        p.lines.iter().map(|l| l.string().to_string()).collect()
    }

    #[test]
    fn plain_blocks_preserve_breaks_and_do_not_skip_macros() {
        assert_eq!(
            run("@startuml\nA\u{e103}B\n@enduml"),
            ["@startuml", "A", "B", "@enduml"]
        );
        assert_eq!(
            run("@startuml\n!define ABCDEFAB ok\nABCDEFAB\nABCDEFABC\n@enduml"),
            ["@startuml", "ok", "ABCDEFABC", "@enduml"]
        );
        assert_eq!(
            run("@startuml\n%upper(\"test\")\nABCDEFAB\n@enduml"),
            ["@startuml", "TEST", "ABCDEFAB", "@enduml"]
        );
        let mut defines = Defines::new();
        defines.define("ABCDEFAB", "replacement");
        let raw = crate::preproc::read_lines("@startuml\nABCDEFAB\n@enduml");
        let p = preprocess(raw, &defines, Rc::new(NoResolver), HashMap::new());
        assert_eq!(p.lines[1].string(), "replacement");
    }

    #[test]
    fn variables_and_expressions() {
        let out = run("@startuml\n!$a = 2\n!$b = $a * 3 + 1\nA -> B : $a $b\n' c\n@enduml");
        assert_eq!(out, ["@startuml", "A -> B : 2 7", "@enduml"]);
    }

    #[test]
    fn conditionals_and_loops() {
        let out = run(
            "@startuml\n!$i = 0\n!while $i < 3\nX$i\n!$i = $i + 1\n!endwhile\n!if $i == 3\nyes\n!elseif 1\nno\n!else\nelse\n!endif\n@enduml",
        );
        assert_eq!(out, ["@startuml", "X0", "X1", "X2", "yes", "@enduml"]);
    }

    #[test]
    fn functions_and_procedures() {
        let out = run(
            "@startuml\n!function $double($x)\n!return $x * 2\n!endfunction\n!procedure $p($a, $b=5)\nP $a $b\n!endprocedure\nvalue $double(21)\n$p(1)\n$p(1, 2)\n!define SQ(x) x*x\nSQ(3)\n!define K 7\nK\n@enduml",
        );
        assert_eq!(
            out,
            [
                "@startuml",
                "value 42",
                "P 1 5",
                "P 1 2",
                "3*3",
                "7",
                "@enduml"
            ]
        );
    }

    #[test]
    fn builtins_and_json() {
        let out = run(
            "@startuml\n!$j = {\"a\": [1, 2], \"b\": \"x\"}\n%upper(\"ab\") %strlen(\"abc\") $j.b $j.a[1]\n!foreach $k in $j.a\nitem $k\n!endfor\n%substr(\"hello\", 1, 3) %strpos(\"abc\", \"c\")\n@enduml",
        );
        assert_eq!(
            out,
            [
                "@startuml",
                "AB 3 x 2",
                "item 1",
                "item 2",
                "ell 2",
                "@enduml"
            ]
        );
    }

    #[test]
    fn includes_and_subs() {
        let mut r = MemoryResolver::default();
        r.files.insert(
            "a.puml".to_string(),
            "from a\n!startsub X\nsubx\n!endsub\n".to_string(),
        );
        let blocks = crate::preproc::split_blocks(
            "@startuml\n!include a.puml\n!includesub a.puml!X\n@enduml",
            &[],
        );
        let p = preprocess(
            blocks[0].clone(),
            &Defines::new(),
            Rc::new(r),
            HashMap::new(),
        );
        assert!(p.error.is_none());
        let out: Vec<String> = p.lines.iter().map(|l| l.string().to_string()).collect();
        assert_eq!(out, ["@startuml", "from a", "subx", "subx", "@enduml"]);
    }

    #[test]
    fn errors_and_options() {
        let blocks = crate::preproc::split_blocks("@startuml\n!assert 1 == 2 : boom\n@enduml", &[]);
        let p = preprocess(
            blocks[0].clone(),
            &Defines::new(),
            Rc::new(NoResolver),
            HashMap::new(),
        );
        assert_eq!(p.error.unwrap().message, "Assertion error : boom");
        let blocks = crate::preproc::split_blocks(
            "@startuml\n!option handwritten\n!option nothing 1\n@enduml",
            &[],
        );
        let p = preprocess(
            blocks[0].clone(),
            &Defines::new(),
            Rc::new(NoResolver),
            HashMap::new(),
        );
        assert_eq!(p.artifact.warnings.len(), 1);
        assert!(p
            .artifact
            .options
            .contains_key(&crate::tim::context::OptionKey::Handwritten));
    }

    #[test]
    fn imports_zip_archives() {
        use std::io::{Cursor, Write};
        use zip::write::SimpleFileOptions;

        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, body) in [
            ("lib/a.iuml", "!include sub/b.iuml\nAlice -> Bob : A"),
            ("lib/sub/b.iuml", "Bob -> Carol : B"),
            ("d.puml", "@startuml\nDave -> Eve : D\n@enduml"),
        ] {
            zip.start_file(name, SimpleFileOptions::default())
                .expect("entry");
            zip.write_all(body.as_bytes()).expect("write");
        }
        let archive = zip.finish().expect("finish").into_inner();

        let mut r = MemoryResolver::default();
        r.binaries.insert("a.zip".to_string(), archive);
        let blocks = crate::preproc::split_blocks(
            "@startuml\n!import a.zip\n!include lib/a.iuml\n!include d.puml\n@enduml",
            &[],
        );
        let p = preprocess(
            blocks[0].clone(),
            &Defines::new(),
            Rc::new(r),
            HashMap::new(),
        );
        assert!(p.error.is_none(), "{:?}", p.error);
        let out: Vec<String> = p.lines.iter().map(|l| l.string().to_string()).collect();
        assert_eq!(
            out,
            [
                "@startuml",
                "Bob -> Carol : B",
                "Alice -> Bob : A",
                "Dave -> Eve : D",
                "@enduml"
            ]
        );
    }

    #[test]
    fn import_errors() {
        for (src, archives) in [
            ("!import missing.zip", vec![]),
            ("!import bad.zip", vec![("bad.zip", b"not a zip".to_vec())]),
        ] {
            let mut r = MemoryResolver::default();
            for (name, bytes) in archives {
                r.binaries.insert(name.to_string(), bytes);
            }
            let blocks = crate::preproc::split_blocks(&format!("@startuml\n{src}\n@enduml"), &[]);
            let p = preprocess(
                blocks[0].clone(),
                &Defines::new(),
                Rc::new(r),
                HashMap::new(),
            );
            assert_eq!(p.error.unwrap().message, "Cannot import");
        }
    }
}
