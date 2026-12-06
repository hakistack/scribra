//! Run code without `{{ }}` delimiters (script mode) and get its value.
//!
//! `cargo run -p scribra --example script`

use scribra::{Engine, Value, context};

fn main() -> Result<(), scribra::Error> {
    let engine = Engine::new();
    let script = engine.compile_script(
        r#"
func fib(n)
  if n < 2
    ret n
  end
  ret fib(n - 1) + fib(n - 2)
end

result = []
for i in 0..count
  result = result | array.add (fib i)
end
result
"#,
    )?;
    // The value of the last statement, as a dynamic `Value`...
    let value = script.evaluate(&context! { count: 10 })?;
    println!("value: {} with {} items", value.type_name(), value.as_array().map_or(0, |a| a.len()));

    // ...or deserialized into any `serde::Deserialize` type.
    let numbers: Vec<i64> = script.evaluate_as(&context! { count: 10 })?;
    println!("fib: {numbers:?}");

    // Output written by a script is returned by `run_value`.
    let printed = engine.compile_script("for x in 1..3\n  $\"{x}^2={x * x}; \"\nend")?.run_value(&Value::Null)?;
    println!("printed: {printed}");
    Ok(())
}
