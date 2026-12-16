#![windows_subsystem = "windows"]
fn main() {
    std::process::exit(invid_setup::engine::Setup::main(invid_setup::ui::run));
}
