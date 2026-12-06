//! Evaluate standalone expressions, e.g. business rules.
//!
//! `cargo run -p scribra --example expression`

use scribra::{Engine, context};

fn main() -> Result<(), scribra::Error> {
    let engine = Engine::new();
    let rule = engine.compile_expression("order.total > 100 && order.country == 'ES'")?;
    for (total, country) in [(150, "ES"), (50, "ES"), (150, "FR")] {
        let free_shipping: bool = rule.evaluate_as(&context! { order: { total: total, country: country } })?;
        println!("total={total} country={country} free_shipping={free_shipping}");
    }

    let discount = engine.compile_expression("price * (1 - rate) | math.round 2")?;
    let value = discount.evaluate(&context! { price: 19.99, rate: 0.15 })?;
    println!("discounted price: {value:?}");
    Ok(())
}
