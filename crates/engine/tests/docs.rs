//! The documents under docs/ say what the program does.

use edict_engine::companions::Companions;
use edict_engine::docs;
use edict_engine::recipe;

#[test]
fn the_template_reference_is_the_generated_one() {
    let written = include_str!("../../../docs/reference.md").replace("\r\n", "\n");
    assert!(
        written == docs::reference_markdown(),
        "docs/reference.md is out of date: cargo run -p edict-cli -- docs --markdown > docs/reference.md"
    );
}

#[test]
fn the_companions_example_shows_the_defaults() {
    let doc = include_str!("../../../docs/recipe-format.md");
    let table = doc.split("```toml\n").find(|part| part.starts_with("[companions]\nenabled")).expect("the example");
    let table = table.split("```").next().expect("its end");
    let recipe = recipe::parse(&format!("schema = 1\nname = \"x\"\n{table}")).expect("a readable recipe").recipe;
    let (shown, real) = (recipe.companions.expect("a companions table"), Companions::default());
    assert_eq!((shown.sidecars, shown.primary), (real.sidecars, real.primary));
}
