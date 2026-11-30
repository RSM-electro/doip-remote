//! Windows Firewall rule for inbound DoIP UDP traffic.
//!
//! The Car receives the vehicle's DoIP announcements as UDP broadcasts on port
//! `13400`. Windows blocks inbound UDP by default, so the rule is created
//! together with the drivers and removed again during cleanup.
//!
//! Firewall management is Windows-only. Other platforms get no-op stubs so the
//! client still builds and runs on Linux.

// The API mirrors the Windows lifecycle calls, which are compiled out on other
// platforms; the stubs are intentionally unused there.
#![cfg_attr(not(target_os = "windows"), allow(dead_code))]

/// Name of the rule shown in Windows Firewall.
pub const RULE_NAME: &str = "DoIP Remote UDP 13400";

/// Inbound UDP port used by DoIP vehicle announcements.
const DOIP_PORT: u16 = 13400;

/// Creates the inbound UDP `13400` rule for all profiles when it is missing.
///
/// The rule is idempotent: an existing rule with the same name is left alone.
#[cfg(target_os = "windows")]
pub fn ensure_rule_exists() -> Result<(), String> {
    use windows_firewall::{Action, Direction, FirewallRule, Profile, Protocol};

    let rule = FirewallRule::builder()
        .name(RULE_NAME)
        .description("Allow inbound DoIP vehicle announcements (UDP 13400).")
        .direction(Direction::In)
        .enabled(true)
        .action(Action::Allow)
        .protocol(Protocol::Udp)
        .local_ports([DOIP_PORT])
        .profiles(Profile::All)
        .build();

    windows_firewall::add_rule_if_not_exists(&rule)
        .map_err(|error| format!("failed to create the firewall rule: {error}"))?;

    tracing::info!("[INFO] Firewall rule ensured for UDP 13400");
    Ok(())
}

/// Removes the inbound UDP `13400` rule when it exists.
#[cfg(target_os = "windows")]
pub fn remove_rule() -> Result<(), String> {
    match windows_firewall::rule_exists(RULE_NAME) {
        Ok(false) => {
            tracing::info!("[INFO] Firewall rule already absent");
            return Ok(());
        }
        Ok(true) => {}
        Err(error) => return Err(format!("failed to query the firewall rule: {error}")),
    }

    windows_firewall::remove_rule(RULE_NAME)
        .map_err(|error| format!("failed to remove the firewall rule: {error}"))?;

    tracing::info!("[INFO] Firewall rule removed");
    Ok(())
}

/// Returns `true` when the DoIP firewall rule is present.
///
/// Probing does not require administrator rights. Any error is treated as
/// "missing" so the status panel never reports a rule it could not verify.
#[cfg(target_os = "windows")]
#[must_use]
pub fn rule_exists() -> bool {
    windows_firewall::rule_exists(RULE_NAME).unwrap_or(false)
}

/// No-op on non-Windows platforms.
#[cfg(not(target_os = "windows"))]
pub fn ensure_rule_exists() -> Result<(), String> {
    Ok(())
}

/// No-op on non-Windows platforms.
#[cfg(not(target_os = "windows"))]
pub fn remove_rule() -> Result<(), String> {
    Ok(())
}

/// Always `false` on non-Windows platforms.
#[cfg(not(target_os = "windows"))]
#[must_use]
pub fn rule_exists() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_name_matches_the_documented_rule() {
        assert_eq!(RULE_NAME, "DoIP Remote UDP 13400");
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn non_windows_stubs_are_no_ops() {
        assert!(ensure_rule_exists().is_ok());
        assert!(remove_rule().is_ok());
        assert!(!rule_exists());
    }
}
