//! Pure scheduling state: no browser or Windows calls.

#[derive(Default)]
pub(super) struct Activity {
    pub display_off: bool,
    pub locked: bool,
    pub disconnected: bool,
}

impl Activity {
    pub fn suspended(&self) -> bool {
        self.display_off || self.locked || self.disconnected
    }
}

pub(super) fn needs_address_bar(active_blocks: bool, pending_restores: usize) -> bool {
    active_blocks || pending_restores != 0
}

/// Live blocks wait this many ticks for the user to leave the address bar,
/// as on macOS; parking the cursor there must not keep a blocked page open.
pub(super) const MAX_ADDRESS_BAR_DEFERRALS: u32 = 2;

/// Whether to leave a window alone while its address bar has focus. Restores
/// always wait: a page left parked a little longer costs nothing.
pub(super) fn defer_while_editing(to_block_page: bool, deferrals: u32) -> bool {
    !to_block_page || deferrals < MAX_ADDRESS_BAR_DEFERRALS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focused_address_bar_delays_a_block_two_ticks_but_a_restore_indefinitely() {
        assert!(defer_while_editing(true, 0));
        assert!(defer_while_editing(true, 1));
        assert!(!defer_while_editing(true, 2));
        assert!(!defer_while_editing(true, 9));
        assert!(defer_while_editing(false, 0));
        assert!(defer_while_editing(false, 1_000));
    }

    #[test]
    fn idle_does_not_query_but_expired_blocks_still_restore() {
        assert!(!needs_address_bar(false, 0));
        assert!(needs_address_bar(true, 0));
        assert!(needs_address_bar(false, 2));
        assert!(needs_address_bar(false, 1));
        assert!(!needs_address_bar(false, 0));
    }

    #[test]
    fn unlock_does_not_override_display_off_or_disconnection() {
        let mut activity = Activity::default();
        assert!(!activity.suspended());
        activity.locked = true;
        assert!(activity.suspended());
        activity.display_off = true;
        activity.locked = false;
        assert!(activity.suspended());
        activity.disconnected = true;
        activity.display_off = false;
        assert!(activity.suspended());
        activity.disconnected = false;
        assert!(!activity.suspended());
    }
}
