// The interface is given no commands yet. Add their names here, and allow them
// in permissions/default.toml.
const COMMANDS: &[&str] = &[];

fn main() {
    tauri_plugin::Builder::new(COMMANDS)
        .android_path("android")
        .build();
}
