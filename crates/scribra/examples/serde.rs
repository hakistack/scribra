//! Render a template from any `serde::Serialize` model and read typed
//! results back with `evaluate_as`.
//!
//! `cargo run -p scribra --example serde`

use serde::{Deserialize, Serialize};

#[derive(Serialize)]
struct Invoice {
    number: u32,
    customer: String,
    lines: Vec<Line>,
}

#[derive(Serialize)]
struct Line {
    description: String,
    quantity: u32,
    unit_price: f64,
}

#[derive(Deserialize)]
struct Totals {
    items: u32,
    total: f64,
}

fn main() -> Result<(), scribra::Error> {
    let invoice = Invoice {
        number: 42,
        customer: "ACME".into(),
        lines: vec![
            Line { description: "Widget".into(), quantity: 3, unit_price: 2.5 },
            Line { description: "Gadget".into(), quantity: 1, unit_price: 10.0 },
        ],
    };
    let engine = scribra::Engine::new();

    let text = engine.render(
        "Invoice #{{ number }} for {{ customer }}\n\
         {{ for line in lines -}}\n\
         - {{ line.quantity }} x {{ line.description }} @ {{ line.unit_price }}\n\
         {{ end -}}",
        &invoice,
    )?;
    print!("{text}");

    let script = engine.compile_script(
        "total = 0\nfor line in lines\n  total = total + line.quantity * line.unit_price\nend\n\
         { items: lines.size, total: total }",
    )?;
    let totals: Totals = script.evaluate_as(&invoice)?;
    println!("{} items, total {:.2}", totals.items, totals.total);
    Ok(())
}
