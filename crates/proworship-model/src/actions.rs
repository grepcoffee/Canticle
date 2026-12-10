//! Task #17 (Functions drawer tab): a small, real subset of the action ids/display names
//! ported from the real app's `src/frontend/components/actions/actionData.ts`. The full
//! real system (triggers, MIDI bindings, per-action input types, incompatibility rules,
//! running-action history) is a project of its own; this covers the handful of core
//! navigation/clear actions a basic Functions tab needs to list and (for the
//! navigation ones) actually run, not the whole action engine.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionDef {
    pub id: &'static str,
    pub name: &'static str,
}

/// Ported verbatim (id + display name) from the real `actionData.ts` entries for
/// `next_slide`, `previous_slide`, `clear_all`, `clear_background`, `clear_slide`,
/// `clear_overlays`, `clear_audio`.
pub const CORE_ACTIONS: &[ActionDef] = &[
    ActionDef {
        id: "next_slide",
        name: "preview._next_slide",
    },
    ActionDef {
        id: "previous_slide",
        name: "preview._previous_slide",
    },
    ActionDef {
        id: "clear_all",
        name: "clear.all",
    },
    ActionDef {
        id: "clear_background",
        name: "clear.background",
    },
    ActionDef {
        id: "clear_slide",
        name: "clear.slide",
    },
    ActionDef {
        id: "clear_overlays",
        name: "clear.overlays",
    },
    ActionDef {
        id: "clear_audio",
        name: "clear.audio",
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_actions_include_the_real_navigation_ids() {
        assert!(CORE_ACTIONS.iter().any(|a| a.id == "next_slide"));
        assert!(CORE_ACTIONS.iter().any(|a| a.id == "previous_slide"));
    }
}
