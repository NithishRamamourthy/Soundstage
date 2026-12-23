//! Which window events an engine message becomes. Standard library only, so the tests run
//! without the Tauri toolchain: `rustc --edition 2021 --test src/forward.rs -o /tmp/forward && /tmp/forward`.
//!
//! Every engine event is forwarded generically as `engine://event` with `{type, data}`, so
//! the window sees event types this shell has never heard of (diagnostics, tracking, fx,
//! spectrum, spatial.layout, hrtf.*, mixer, devices, calibration, ...). The event types the
//! window listened to before (state, status, headphones, ...) are also still sent under
//! their own names, for compatibility.

/// The longest engine line the shell forwards to the window, in bytes. The engine's own
/// events are far smaller (a diagnostics snapshot is a few KB); a line beyond this is a
/// fault and is dropped rather than copied into the webview.
pub const MAX_FORWARD_BYTES: usize = 1024 * 1024;

/// Longest event type name forwarded.
pub const MAX_TYPE_CHARS: usize = 64;

/// What to do with one engine message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Route {
    /// The event name it has always been sent under, if any.
    pub specific: Option<&'static str>,
    /// Whether it also goes out as `engine://event` with `{type, data}`.
    pub generic: bool,
}

const NOTHING: Route = Route {
    specific: None,
    generic: false,
};

/// A plausible event type: letters, digits, `.`, `_` and `-`, at most 64 characters.
pub fn valid_type(kind: &str) -> bool {
    !kind.is_empty()
        && kind.chars().count() <= MAX_TYPE_CHARS
        && kind
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
}

/// The route for an engine message of type `kind`, `line_len` bytes long.
///
/// Replies are not generic: they settle a request (engine://reply), and replies to the
/// shell's own requests are handled by the caller. `bye` stays inside the shell.
pub fn route(kind: &str, line_len: usize) -> Route {
    if line_len > MAX_FORWARD_BYTES || !valid_type(kind) {
        return NOTHING;
    }
    let specific = match kind {
        "state" => Some("engine://state"),
        "status" => Some("engine://status"),
        "headphones" => Some("engine://headphones"),
        "error" | "fatal" => Some("engine://error"),
        "engineInfo" => Some("engine://info"),
        "health" => Some("engine://health"),
        "profiles" => Some("engine://profiles"),
        "protocolError" => Some("engine://protocol-error"),
        "reply" => {
            return Route {
                specific: Some("engine://reply"),
                generic: false,
            }
        }
        "bye" => return NOTHING,
        _ => None,
    };
    Route {
        specific,
        generic: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_events_keep_their_names_and_go_out_generically() {
        assert_eq!(
            route("state", 10),
            Route {
                specific: Some("engine://state"),
                generic: true
            }
        );
        assert_eq!(route("status", 10).specific, Some("engine://status"));
        assert_eq!(route("fatal", 10).specific, Some("engine://error"));
        assert_eq!(route("engineInfo", 10).specific, Some("engine://info"));
        assert_eq!(
            route("protocolError", 10).specific,
            Some("engine://protocol-error")
        );
        assert!(route("health", 10).generic);
    }

    #[test]
    fn new_event_types_are_forwarded() {
        for kind in [
            "diagnostics",
            "tracking",
            "fx",
            "fxPresets",
            "spectrum",
            "spatial.layout",
            "spatial.error",
            "hrtf.list",
            "mixer",
            "devices",
            "calibration",
        ] {
            assert_eq!(
                route(kind, 100),
                Route {
                    specific: None,
                    generic: true
                },
                "{}",
                kind
            );
        }
    }

    #[test]
    fn replies_and_bye_are_not_generic() {
        assert_eq!(
            route("reply", 10),
            Route {
                specific: Some("engine://reply"),
                generic: false
            }
        );
        assert_eq!(route("bye", 10), NOTHING);
    }

    #[test]
    fn oversized_or_odd_messages_are_dropped() {
        assert_eq!(route("diagnostics", MAX_FORWARD_BYTES + 1), NOTHING);
        assert!(route("diagnostics", MAX_FORWARD_BYTES).generic);
        assert_eq!(route("", 10), NOTHING);
        assert_eq!(route("bad type", 10), NOTHING);
        assert_eq!(route("x<script>", 10), NOTHING);
        assert_eq!(route(&"a".repeat(65), 10), NOTHING);
        assert!(route(&"a".repeat(64), 10).generic);
        assert!(valid_type("hrtf.import-progress_2"));
    }
}
