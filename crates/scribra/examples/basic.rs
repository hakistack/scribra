//! Parse a template once and render it with a model built by `context!`.
//!
//! `cargo run -p scribra --example basic`

use scribra::{Template, context};

fn main() -> Result<(), scribra::Error> {
    let template = Template::parse(
        "Hello {{ name | string.capitalize }}!\n\
         {{ for item in items -}}\n\
         - {{ item.name }}: {{ item.price | math.format '0.00' }}\n\
         {{ end -}}",
    )?;
    let output = template.render(&context! {
        name: "world",
        items: [{ name: "apple", price: 1.5 }, { name: "pear", price: 2 }],
    })?;
    print!("{output}");
    Ok(())
}
