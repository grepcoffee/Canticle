//! Thread-local gate for library writes.
//!
//! Practice mode turns this on for the UI thread so every store write of shows,
//! plans, props and themes fails instead of changing the real library. Other
//! threads, including parallel tests, keep writing as usual.

use std::cell::Cell;

thread_local! {
    static BLOCKED: Cell<bool> = const { Cell::new(false) };
}

/// Block or allow library writes on this thread.
pub fn set_library_writes_blocked(blocked: bool) {
    BLOCKED.with(|flag| flag.set(blocked));
}

pub fn library_writes_blocked() -> bool {
    BLOCKED.with(Cell::get)
}

/// Refuse a library write while Practice holds the gate.
pub fn refuse_if_library_writes_blocked() -> anyhow::Result<()> {
    if library_writes_blocked() {
        anyhow::bail!("Practice is on. Leave Practice to change the library.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_is_thread_local_and_refuses_writes() {
        assert!(!library_writes_blocked());
        set_library_writes_blocked(true);
        assert!(library_writes_blocked());
        assert!(refuse_if_library_writes_blocked().is_err());
        set_library_writes_blocked(false);
        assert!(refuse_if_library_writes_blocked().is_ok());
    }
}
