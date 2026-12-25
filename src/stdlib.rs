use plantuml_core::tim::resolver::{BundledResolver, ResolvedFile, Resolver};
use std::{
    io::{Cursor, Read},
    sync::LazyLock,
};
use zip::ZipArchive;

static PACK: LazyLock<ZipArchive<Cursor<&[u8]>>> = LazyLock::new(|| {
    ZipArchive::new(Cursor::new(
        include_bytes!(concat!(env!("OUT_DIR"), "/stdlib.zip")).as_slice(),
    ))
    .expect("bundled standard library")
});

#[cfg(test)]
fn skip_without_cloud_archive(name: &str) -> bool {
    if std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets/stdlib.zip")
        .is_file()
    {
        false
    } else {
        eprintln!("skipping {name}: assets/stdlib.zip not built; see README");
        true
    }
}

pub struct Offline {
    pub root: Option<std::path::PathBuf>,
}
impl Offline {
    fn library_key(name: &str) -> String {
        let mut key = name.to_ascii_lowercase();
        if !key.ends_with(".puml") {
            key.push_str(".puml")
        }
        if let Some(tail) = key.strip_prefix("awslib/") {
            return format!("awslib20/{tail}");
        }
        if let Some(tail) = key.strip_prefix("gcp/") {
            return format!("gcp2026/{tail}");
        }
        key
    }

    fn local(&self, name: &str, dir: Option<&str>) -> Option<std::path::PathBuf> {
        let root = self.root.as_ref()?;
        // On Windows canonicalize() returns a \\?\-prefixed verbatim path, so
        // root must be canonicalized too for starts_with to match.
        let root = root.canonicalize().ok()?;
        let path = root
            .join(dir.unwrap_or_default())
            .join(name)
            .canonicalize()
            .ok()?;
        if !path.starts_with(root)
            || !path.is_file()
            || path.metadata().ok()?.len() > 4 * 1024 * 1024
        {
            return None;
        }
        Some(path)
    }
}
impl Resolver for Offline {
    fn immutable_stdlib_namespace(&self, name: &str) -> Option<std::any::TypeId> {
        // Only the embedded, deterministic cloud libraries. A configured
        // include root can change between requests, even in the same process.
        let (lib, _) = name.split_once('/')?;
        (self.root.is_none()
            && ["awslib", "awslib20", "azure"]
                .iter()
                .any(|v| lib.eq_ignore_ascii_case(v)))
        .then(std::any::TypeId::of::<Self>)
    }

    fn read_file(&self, name: &str, dir: Option<&str>) -> Option<ResolvedFile> {
        let path = self.local(name, dir)?;
        if !matches!(
            path.extension()?.to_str()?,
            "puml" | "iuml" | "uml" | "plantuml"
        ) {
            return None;
        }
        Some(ResolvedFile {
            content: std::fs::read_to_string(&path).ok()?,
            dir: Some(path.parent()?.to_str()?.into()),
            identity: path.to_str()?.into(),
        })
    }
    fn read_binary(&self, name: &str, dir: Option<&str>) -> Option<Vec<u8>> {
        let path = self.local(name, dir)?;
        if path.extension()? != "zip" {
            return None;
        }
        let bytes = std::fs::read(path).ok()?;
        let mut archive = ZipArchive::new(Cursor::new(&bytes)).ok()?;
        if archive.len() > 512 {
            return None;
        }
        let mut budget = 8 * 1024 * 1024u64;
        for i in 0..archive.len() {
            budget = budget.checked_sub(archive.by_index(i).ok()?.size())?;
        }
        Some(bytes)
    }
    fn stdlib_lines(
        &self,
        name: &str,
    ) -> Option<std::rc::Rc<Vec<plantuml_core::text::StringLocated>>> {
        use plantuml_core::{preproc, text::StringLocated};
        use std::{cell::RefCell, collections::HashMap, rc::Rc};
        #[derive(Default)]
        struct Libraries {
            lines: HashMap<String, Rc<Vec<StringLocated>>>,
            bytes: usize,
        }
        thread_local! {static LIBS:RefCell<Libraries>=Default::default();}
        let key = Self::library_key(name);
        if let Some(lines) = LIBS.with(|c| c.borrow().lines.get(&key).cloned()) {
            return Some(lines);
        }
        let source = self.read_stdlib(name)?;
        let lines = Rc::new(preproc::remove_yaml_header_lines(preproc::read_lines(
            &source,
        )));
        let cost = source.len() + lines.len() * std::mem::size_of::<StringLocated>() + key.len();
        const LIMIT: usize = 8 * 1024 * 1024;
        if cost <= LIMIT {
            LIBS.with(|cache| {
                let mut c = cache.borrow_mut();
                if c.bytes + cost > LIMIT || c.lines.len() >= 128 {
                    *c = Libraries::default();
                }
                c.bytes += cost;
                c.lines.insert(key, lines.clone());
            });
        }
        Some(lines)
    }
    fn read_stdlib(&self, name: &str) -> Option<String> {
        if let Some(text) = BundledResolver.read_stdlib(name) {
            return Some(text);
        }
        let key = Self::library_key(name);
        let mut archive = PACK.clone();
        let mut file = archive.by_name(&key).ok()?;
        let mut text = String::new();
        file.read_to_string(&mut text).ok()?;
        // Reuse the official service sprite. The core does not parse inline <img data:...>.
        if key == "awslib20/awscommon.puml" {
            text = text
                .replace("$AWSImg(e_sprite)", "<color:e_color><$e_sprite></color>")
                .replace("$AWSImg(p_sprite)", "<color:p_color><$p_sprite></color>");
        }
        Some(text)
    }
    fn read_theme(&self, name: &str, from: Option<&str>, dir: Option<&str>) -> Option<String> {
        BundledResolver.read_theme(name, from, dir)
    }
    fn all_theme_names(&self) -> Vec<String> {
        BundledResolver.all_theme_names()
    }
    fn all_stdlib_names(&self) -> Vec<String> {
        ["c4", "awslib", "awslib20", "azure", "gcp", "gcp2026", "k8s"]
            .map(String::from)
            .to_vec()
    }
}

#[test]
fn cloud_prelude_is_reused_but_messages_are_not() {
    if skip_without_cloud_archive("cloud_prelude_is_reused_but_messages_are_not") {
        return;
    }
    use std::{cell::Cell, rc::Rc};
    struct Counting(Cell<usize>);
    impl Resolver for Counting {
        fn immutable_stdlib_namespace(&self, name: &str) -> Option<std::any::TypeId> {
            Offline { root: None }.immutable_stdlib_namespace(name)
        }
        fn read_file(&self, _: &str, _: Option<&str>) -> Option<ResolvedFile> {
            None
        }
        fn read_stdlib(&self, name: &str) -> Option<String> {
            self.0.set(self.0.get() + 1);
            Offline { root: None }.read_stdlib(name)
        }
    }
    let counter = Rc::new(Counting(Cell::new(0)));
    let draw = |label: &str| {
        let src = include_str!("../examples/cloud.puml").replace(": sync", &format!(": {label}"));
        plantuml_core::render_with_metrics(&src, counter.clone(), false).unwrap()
    };
    let a = draw("oldMessage");
    let reads = counter.0.get();
    let b = draw("newMessage");
    assert!(reads >= 4);
    assert_eq!(counter.0.get(), reads);
    assert!(a.contains("oldMessage") && !b.contains("oldMessage") && b.contains("newMessage"));
    assert_eq!(b.matches("<image ").count(), 2);
    let other = include_str!("../examples/cloud.puml").replace("EC2", "Lambda");
    let lambda = plantuml_core::render_with_metrics(&other, counter.clone(), false).unwrap();
    assert!(lambda.contains("Lambda"));
    let reads = counter.0.get();
    assert_eq!(a, draw("oldMessage"));
    assert_eq!(
        lambda,
        plantuml_core::render_with_metrics(&other, counter.clone(), false).unwrap()
    );
    assert_eq!(
        counter.0.get(),
        reads,
        "alternating libraries should stay hot"
    );
}

#[test]
fn library_aliases_share_only_immutable_source_lines() {
    if skip_without_cloud_archive("library_aliases_share_only_immutable_source_lines") {
        return;
    }
    let offline = Offline { root: None };
    for (a, b) in [
        ("awslib/Compute/EC2", "AWSLIB20/compute/ec2.puml"),
        ("azure/AzureCommon", "Azure/azurecommon.PUML"),
    ] {
        let first = offline.stdlib_lines(a).unwrap();
        let second = offline.stdlib_lines(b).unwrap();
        assert!(std::rc::Rc::ptr_eq(&first, &second));
    }
}
