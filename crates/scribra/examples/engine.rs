//! Configure an engine once (limits, strict variables, globals, includes)
//! and share it between threads.
//!
//! `cargo run -p scribra --example engine`

use std::sync::Arc;
use std::time::Duration;

use scribra::{Engine, Limits, MemoryLoader, context};

fn main() -> Result<(), scribra::Error> {
    let engine = Engine::builder()
        .strict_variables(true)
        .limits(Limits {
            loop_limit: 10_000,
            timeout: Some(Duration::from_secs(1)),
            output_limit: Some(1 << 20),
            ..Limits::default()
        })
        .global("site", "Scribra docs")
        .loader(MemoryLoader::new().with("layout", "<title>{{ site }} | {{ title }}</title>"))
        .build();

    let page = Arc::new(engine.compile("{{ include 'layout' }}<h1>{{ title }}</h1>")?);
    let handles: Vec<_> = ["Intro", "Guide", "API"]
        .into_iter()
        .map(|title| {
            let page = Arc::clone(&page);
            std::thread::spawn(move || page.render(&context! { title: title }))
        })
        .collect();
    for handle in handles {
        println!("{}", handle.join().expect("render thread")?);
    }

    // Strict variables turn typos into errors with a source location.
    let error = engine.compile("{{ titel }}")?.render(&context! { title: "x" }).unwrap_err();
    println!("error: {error}");
    Ok(())
}
