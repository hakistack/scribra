//! Renders a template file with the fixture model: `cargo run -p scribra-tests --example run -- file.txt`.
fn main() {
    let path = std::env::args().nth(1).expect("path");
    let input = std::fs::read_to_string(path).expect("read");
    let engine = scribra_tests::fixture_engine(scribra::Language::Default);
    print!("{}", scribra_tests::render_like_reference(&engine, &input, &scribra_tests::default_model()));
}
