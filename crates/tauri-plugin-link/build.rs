// What the interface may call. Allow each one in permissions/default.toml.
// `scan` and the four after it are answered by the Kotlin side alone.
const COMMANDS: &[&str] = &[
    "join",
    "leave",
    "status",
    "host",
    "unhost",
    "host_status",
    "scan",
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
