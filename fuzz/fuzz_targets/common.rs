//! Shared sandbox configuration: tight budgets so every input terminates
//! quickly; any panic, abort or hang is a bug.

use std::time::Duration;

use scribra::{Capabilities, Engine, Limits, MemoryLoader};

pub fn engine() -> Engine {
    Engine::builder()
        .limits(Limits {
            loop_limit: 1_000,
            recursion_limit: 50,
            limit_to_string: 64 * 1024,
            output_limit: Some(64 * 1024),
            max_instructions: Some(200_000),
            timeout: Some(Duration::from_secs(1)),
            max_collection_size: Some(10_000),
            ..Limits::default()
        })
        .capabilities(Capabilities { include: true, clock: false, raw_html: true })
        .loader(MemoryLoader::new().with("partial", "{{ x = (x ?? 0) + 1 }}{{ include 'partial' }}"))
        .build()
}
