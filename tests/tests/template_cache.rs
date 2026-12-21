//! The engine's compiled-template cache (ADR 0026): the loader's cache
//! policy, `Engine::get_template`, and sharing with `include`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use scribra::{CachePolicy, Engine, FileSystemLoader, IncludeRequest, TemplateLoader, Value, context};

/// A loader over a map that changes, counting loads and fingerprints.
#[derive(Clone, Default)]
struct Changing {
    templates: Arc<Mutex<HashMap<String, String>>>,
    /// Bumped by `set`: the fingerprint of every path.
    version: Arc<AtomicU64>,
    loads: Arc<AtomicUsize>,
    fingerprints: Arc<AtomicUsize>,
    policy: CachePolicy,
}

impl Changing {
    fn new(policy: CachePolicy) -> Self {
        Self { policy, ..Self::default() }
    }

    fn set(&self, name: &str, text: &str) {
        self.templates.lock().unwrap().insert(name.into(), text.into());
        self.version.fetch_add(1, Ordering::SeqCst);
    }

    fn loads(&self) -> usize {
        self.loads.load(Ordering::SeqCst)
    }
}

impl TemplateLoader for Changing {
    fn resolve(&self, request: IncludeRequest<'_>) -> Result<Option<String>, String> {
        Ok(self.templates.lock().unwrap().contains_key(request.name).then(|| request.name.to_string()))
    }

    fn load(&self, path: &str) -> Result<Option<String>, String> {
        self.loads.fetch_add(1, Ordering::SeqCst);
        Ok(self.templates.lock().unwrap().get(path).cloned())
    }

    fn cache_policy(&self) -> CachePolicy {
        self.policy
    }

    fn fingerprint(&self, _path: &str) -> Result<Option<u64>, String> {
        self.fingerprints.fetch_add(1, Ordering::SeqCst);
        Ok(Some(self.version.load(Ordering::SeqCst)))
    }
}

#[test]
fn content_policy_reparses_only_changed_text() {
    let loader = Changing::new(CachePolicy::Content);
    loader.set("a", "one {{ x }}");
    let engine = Engine::builder().loader(loader.clone()).build();
    let first = engine.get_template("a").unwrap();
    let second = engine.get_template("a").unwrap();
    assert!(std::ptr::eq(first.page(), second.page()), "same text, same compiled template");
    assert_eq!(loader.loads(), 2, "the content policy loads every time");
    loader.set("a", "two {{ x }}");
    let third = engine.get_template("a").unwrap();
    assert!(!std::ptr::eq(first.page(), third.page()));
    assert_eq!(third.render(&context! { x: 1 }).unwrap(), "two 1");
    // the earlier template is a snapshot
    assert_eq!(first.render(&context! { x: 1 }).unwrap(), "one 1");
    assert_eq!(loader.fingerprints.load(Ordering::SeqCst), 0);
}

#[test]
fn fingerprint_policy_skips_the_load_while_unchanged() {
    let loader = Changing::new(CachePolicy::Fingerprint);
    loader.set("part", "[{{ x }}]");
    let engine = Engine::builder().loader(loader.clone()).build();
    let template = engine.compile("{{ include 'part' }}{{ include 'part' }}").unwrap();
    for x in 0..5 {
        assert_eq!(template.render(&context! { x: x }).unwrap(), format!("[{x}][{x}]"));
    }
    assert_eq!(loader.loads(), 1);
    // once per render and path: the render's own cache answers the second include
    assert_eq!(loader.fingerprints.load(Ordering::SeqCst), 5);
    loader.set("part", "<{{ x }}>");
    assert_eq!(template.render(&context! { x: 7 }).unwrap(), "<7><7>");
    assert_eq!(loader.loads(), 2);
    // a new fingerprint with the same text keeps the compiled template
    let before = engine.get_template("part").unwrap();
    loader.set("part", "<{{ x }}>");
    let after = engine.get_template("part").unwrap();
    assert!(std::ptr::eq(before.page(), after.page()));
    assert_eq!(loader.loads(), 3);
}

#[test]
fn immutable_policy_never_asks_again() {
    let loader = Changing::new(CachePolicy::Immutable);
    loader.set("a", "one");
    let engine = Engine::builder().loader(loader.clone()).build();
    assert_eq!(engine.get_template("a").unwrap().render_value(&Value::Null).unwrap(), "one");
    loader.set("a", "two");
    assert_eq!(engine.get_template("a").unwrap().render_value(&Value::Null).unwrap(), "one");
    assert_eq!(loader.loads(), 1);
    engine.invalidate_template("a");
    assert_eq!(engine.get_template("a").unwrap().render_value(&Value::Null).unwrap(), "two");
    assert_eq!(loader.loads(), 2);
}

#[test]
fn get_template_and_include_share_the_cache() {
    let loader = Changing::new(CachePolicy::Immutable);
    loader.set("header", "<h1>{{ title }}</h1>");
    let engine = Engine::builder().loader(loader.clone()).build();
    let header = engine.get_template("header").unwrap();
    let page = engine.compile("{{ include 'header' }}!").unwrap();
    assert_eq!(page.render(&context! { title: "Hi" }).unwrap(), "<h1>Hi</h1>!");
    assert_eq!(header.render(&context! { title: "Yo" }).unwrap(), "<h1>Yo</h1>");
    assert_eq!(loader.loads(), 1);
}

#[test]
fn a_zero_capacity_still_serves_templates() {
    let loader = Changing::new(CachePolicy::Immutable);
    loader.set("a", "x");
    let engine = Engine::builder().loader(loader.clone()).include_cache(0).build();
    let first = engine.get_template("a").unwrap();
    let second = engine.get_template("a").unwrap();
    assert!(!std::ptr::eq(first.page(), second.page()));
    assert_eq!(loader.loads(), 2);
}

#[test]
fn get_template_errors() {
    let error = Engine::new().get_template("a").unwrap_err();
    assert_eq!(error.message(), "No template loader is configured");
    let loader = Changing::new(CachePolicy::Content);
    loader.set("bad", "{{ if }}");
    let engine = Engine::builder().loader(loader).build();
    assert_eq!(engine.get_template("nope").unwrap_err().message(), "Template `nope` was not found");
    let error = engine.get_template("bad").unwrap_err();
    assert_eq!(error.kind(), scribra::ErrorKind::Parse);
    assert!(error.to_string().starts_with("bad("), "{error}");
}

#[test]
fn get_template_is_not_limited_by_the_include_capability() {
    let engine = Engine::builder()
        .loader(scribra::MemoryLoader::new().with("a", "x"))
        .capabilities(scribra::Capabilities::none())
        .build();
    assert_eq!(engine.get_template("a").unwrap().render_value(&Value::Null).unwrap(), "x");
    let error = engine.compile("{{ include 'a' }}").unwrap().render_value(&Value::Null).unwrap_err();
    assert_eq!(error.kind(), scribra::ErrorKind::Permission);
}

#[test]
fn filesystem_loaders_validate_by_fingerprint() {
    let dir = std::env::temp_dir().join(format!("scribra-template-cache-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("page.txt"), "one").unwrap();
    let engine = Engine::builder().loader(FileSystemLoader::new(&dir).unwrap()).build();
    let first = engine.get_template("page.txt").unwrap();
    let again = engine.get_template("page.txt").unwrap();
    assert!(std::ptr::eq(first.page(), again.page()));
    std::fs::write(dir.join("page.txt"), "three").unwrap();
    assert_eq!(engine.get_template("page.txt").unwrap().render_value(&Value::Null).unwrap(), "three");
    let content =
        Engine::builder().loader(FileSystemLoader::new(&dir).unwrap().cache_policy(CachePolicy::Content)).build();
    assert_eq!(content.get_template("page.txt").unwrap().render_value(&Value::Null).unwrap(), "three");
    std::fs::write(dir.join("page.txt"), "four!").unwrap();
    assert_eq!(content.get_template("page.txt").unwrap().render_value(&Value::Null).unwrap(), "four!");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn concurrent_changes_never_mix_templates() {
    let loader = Changing::new(CachePolicy::Content);
    loader.set("v", "0");
    let engine = Engine::builder().loader(loader.clone()).build();
    let template = engine.compile("{{ include 'v' }}").unwrap();
    let writer = {
        let loader = loader.clone();
        std::thread::spawn(move || {
            for i in 1..200 {
                loader.set("v", &i.to_string());
            }
        })
    };
    let readers: Vec<_> = (0..4)
        .map(|_| {
            let template = template.clone();
            std::thread::spawn(move || {
                for _ in 0..200 {
                    let out = template.render_value(&Value::Null).unwrap();
                    assert!(out.parse::<u32>().is_ok_and(|n| n < 200), "{out}");
                }
            })
        })
        .collect();
    writer.join().unwrap();
    for reader in readers {
        reader.join().unwrap();
    }
    assert_eq!(template.render_value(&Value::Null).unwrap(), "199");
}
