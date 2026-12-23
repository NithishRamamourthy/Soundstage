//! Checks on what the window may send to the engine. The window is Soundstage's own page,
//! but it renders text that comes from outside (device names, headphone names), so the
//! shell treats its messages as untrusted input: one JSON object of bounded size with a
//! plausible command name, and never a request id or command the shell keeps for itself.
//! The engine checks every argument again on its side.

use serde_json::Value;

/// Longest message the window may send, in bytes of JSON (the engine's own line limit).
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;
/// Longest string request id (the engine's own limit).
pub const MAX_ID_CHARS: usize = 128;
/// Request ids starting with this belong to the shell; replies to them are not forwarded.
pub const SHELL_ID_PREFIX: &str = "shell-";

/// Checks one message from the window. Returns the message to show if it is refused.
pub fn check_window_message(message: &Value) -> Result<(), String> {
    let Some(obj) = message.as_object() else {
        return Err("A command must be a JSON object.".into());
    };
    let Some(cmd) = obj.get("cmd").and_then(Value::as_str) else {
        return Err("A command needs a \"cmd\" name.".into());
    };
    let name_ok = !cmd.is_empty()
        && cmd.len() <= 64
        && cmd
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_');
    if !name_ok {
        return Err("That is not a valid command name.".into());
    }
    if cmd == "shutdown" {
        return Err("Use exit_app to quit.".into());
    }
    // selectOutput/selectSource use "id" for the device unless "deviceId" is given.
    let legacy_device =
        matches!(cmd, "selectOutput" | "selectSource") && !obj.contains_key("deviceId");
    if let Some(id) = obj.get("id").filter(|_| !legacy_device) {
        match id {
            Value::Null | Value::Number(_) => {}
            Value::String(s)
                if !s.is_empty()
                    && s.chars().count() <= MAX_ID_CHARS
                    && !s.starts_with(SHELL_ID_PREFIX) => {}
            _ => return Err("\"id\" must be a number or a short string.".into()),
        }
    }
    let size = serde_json::to_string(message)
        .map(|s| s.len())
        .unwrap_or(usize::MAX);
    if size > MAX_MESSAGE_BYTES {
        return Err("That command is too large.".into());
    }
    Ok(())
}

/// The capabilities an `engineInfo` event lists, or none (an engine that predates
/// protocol 2 sends no `engineInfo`).
pub fn capabilities_of(info: Option<&Value>) -> Vec<String> {
    info.and_then(|i| i.get("capabilities"))
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn accepts_ordinary_commands() {
        assert!(check_window_message(&json!({"cmd": "toggleSpatial"})).is_ok());
        assert!(
            check_window_message(&json!({"cmd": "hp.volume", "value": 3, "id": "ui-1"})).is_ok()
        );
        assert!(
            check_window_message(&json!({"cmd": "profile.apply", "name": "Gaming", "id": 5}))
                .is_ok()
        );
        assert!(check_window_message(
            &json!({"cmd": "selectOutput", "id": "{0.0.0.00000000}.{guid}"})
        )
        .is_ok());
        assert!(
            check_window_message(&json!({"cmd": "selectOutput", "id": "shell-looking-device"}))
                .is_ok(),
            "a device id is not a request id"
        );
    }

    #[test]
    fn refuses_malformed_or_reserved_messages() {
        assert!(check_window_message(&json!([1, 2])).is_err());
        assert!(check_window_message(&json!({"id": 1})).is_err());
        assert!(check_window_message(&json!({"cmd": 5})).is_err());
        assert!(check_window_message(&json!({"cmd": ""})).is_err());
        assert!(check_window_message(&json!({"cmd": "bad name"})).is_err());
        assert!(check_window_message(&json!({"cmd": "x".repeat(65)})).is_err());
        assert!(check_window_message(&json!({"cmd": "shutdown"})).is_err());
        assert!(check_window_message(&json!({"cmd": "recenter", "id": {}})).is_err());
        assert!(check_window_message(&json!({"cmd": "recenter", "id": "shell-hello-1"})).is_err());
        assert!(check_window_message(
            &json!({"cmd": "selectOutput", "deviceId": "d", "id": "shell-1"})
        )
        .is_err());
        assert!(check_window_message(&json!({"cmd": "recenter", "id": "x".repeat(129)})).is_err());
        assert!(check_window_message(
            &json!({"cmd": "recenter", "pad": "y".repeat(MAX_MESSAGE_BYTES)})
        )
        .is_err());
    }

    #[test]
    fn reads_capabilities() {
        let info = json!({"protocol": 2, "capabilities": ["protocol.ids", "profiles", 3]});
        assert_eq!(
            capabilities_of(Some(&info)),
            vec!["protocol.ids", "profiles"]
        );
        assert!(capabilities_of(None).is_empty());
    }
}
