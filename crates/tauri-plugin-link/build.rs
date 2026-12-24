// What the interface may call. Allow each one in permissions/default.toml.
// The last four are Tauri's own commands, answered by the Kotlin side.
const COMMANDS: &[&str] = &[
    "join",
    "leave",
    "status",
    "host",
    "unhost",
    "host_status",
    "register_listener",
    "remove_listener",
    "check_permissions",
    "request_permissions",
];

fn main() {
    tauri_plugin::Builder::new(COMMANDS)
        .android_path("android")
        .build();
}
