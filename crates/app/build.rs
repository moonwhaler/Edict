#[path = "../../packaging/windows/resources.rs"]
mod resources;

fn main() {
    // Element debug info lets the UI tests find elements and click them like a
    // user; release builds leave it out.
    let debug_info = std::env::var("PROFILE").is_ok_and(|p| p == "debug");
    let config =
        slint_build::CompilerConfiguration::new().with_bundled_translations("i18n").with_debug_info(debug_info);
    slint_build::compile_with_config("ui/app.slint", config).expect("Slint UI compiles");
    resources::embed("edict-app", "Edict");
}
