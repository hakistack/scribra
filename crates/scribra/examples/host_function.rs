//! Expose Rust functions to templates: typed closures for the common case,
//! explicit signatures for named/optional parameters and context access.
//!
//! `cargo run -p scribra --example host_function`

use scribra::{Args, Context, Engine, ParamInfo, ParamKind, Signature, Value, context};

fn main() -> Result<(), scribra::Error> {
    let engine = Engine::builder()
        // Arguments convert with `FromValue`; `Option` makes them optional.
        .function("slugify", |text: String, separator: Option<String>| {
            let sep = separator.unwrap_or_else(|| "-".to_string());
            text.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>().join(&sep)
        })
        // Returning `Result<_, E: Display>` reports a located runtime error.
        .function("percent", |part: f64, whole: f64| -> Result<f64, String> {
            if whole == 0.0 { Err("whole must not be zero".into()) } else { Ok(part / whole * 100.0) }
        })
        // A raw function declares its signature and gets the context.
        .raw_function(
            "repeat",
            Signature::new(vec![
                ParamInfo::new("text", ParamKind::String),
                ParamInfo::optional("times", ParamKind::Int, 2),
            ]),
            |_ctx: &mut Context<'_>, args: &mut Args| {
                // Arguments arrive converted to the declared kinds.
                let text = args.get(0).as_str().unwrap_or_default().to_string();
                let times = match args.get(1) {
                    Value::Int(n) => usize::try_from(*n).map_err(|_| args.error(1, "times must be positive"))?,
                    _ => 0,
                };
                Ok(Value::from(text.repeat(times)))
            },
        )
        .build();

    let template = engine.compile(
        "{{ title | slugify }} {{ slugify title '_' }} {{ percent 1 4 }}% {{ repeat 'ab' }} {{ repeat 'x' times: 3 }}",
    )?;
    println!("{}", template.render(&context! { title: "Hello Rust World" })?);

    let error = engine.compile("{{ percent 1 0 }}")?.render(&Value::Null).unwrap_err();
    println!("error: {error}");
    Ok(())
}
