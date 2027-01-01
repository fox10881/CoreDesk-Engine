//! Mobile hotspot: sharing the machine's internet connection over Wi-Fi.
//!
//! The documented `Windows.Networking.NetworkOperators` surface — the same one
//! the settings page drives. Facts of the mechanism: the tethering manager is
//! created from the *current* internet connection profile, so a machine with
//! no shareable connection simply has no manager — the honest answer the tile
//! uses to hide itself. Reads and writes both go through WinRT async; join on
//! a worker thread, never the UI thread.

use windows::Networking::Connectivity::NetworkInformation;
use windows::Networking::NetworkOperators::{
    NetworkOperatorTetheringManager as TetheringManager, TetheringOperationStatus,
    TetheringOperationalState,
};

/// The settings page fallback, for when the machine has no shareable
/// connection or the driver refuses — same degradation pattern as the tiles.
pub const SETTINGS_PAGE: &str = "ms-settings:network-mobilehotspot";

fn manager() -> Option<TetheringManager> {
    TetheringManager::CreateFromConnectionProfile(
        &NetworkInformation::GetInternetConnectionProfile().ok()?,
    )
    .ok()
}

/// Whether the hotspot is on. `None` when there is no connection to share —
/// a machine without internet cannot offer the feature at all. A transition
/// counts as on: the user asked for it and the driver is getting there.
pub fn is_on() -> Option<bool> {
    match manager()?.TetheringOperationalState().ok()? {
        TetheringOperationalState::Off => Some(false),
        TetheringOperationalState::On | TetheringOperationalState::InTransition => Some(true),
        _ => None,
    }
}

/// Starts or stops sharing. Takes a few seconds and answers with the driver's
/// own verdict — `false` when it refuses, so the caller can degrade to the
/// settings page where the error is at least explained.
pub fn set(on: bool) -> bool {
    let Some(m) = manager() else {
        return false;
    };
    let op = if on {
        m.StartTetheringAsync()
    } else {
        m.StopTetheringAsync()
    };
    op.and_then(|a| a.join())
        .and_then(|r| r.Status())
        .is_ok_and(|s| s == TetheringOperationStatus::Success)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The state read must never panic, with or without a shareable
    /// connection — the tile's hide/show decision depends on the Option.
    #[test]
    fn state_read_degrades_gracefully() {
        let _ = is_on();
    }
}
