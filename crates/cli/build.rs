#[path = "../../packaging/windows/resources.rs"]
mod resources;

fn main() {
    resources::embed("edict", "Edict command line");
}
