//! Application menu command handlers
//!
//! The menu's structure is static (see `crate::menu`); the frontend supplies
//! the enabled state, active history view and current keyboard bindings.

use tauri::{AppHandle, Manager};

use crate::error::{GitnadoError, Result};
use crate::menu::{AppMenuState, MenuItemUpdate};

/// Update application menu items for the active repository.
#[tauri::command]
pub fn sync_app_menu(
    app: AppHandle,
    items: Vec<MenuItemUpdate>,
    history_mode: Option<String>,
    history_labels: Option<std::collections::HashMap<String, String>>,
) -> Result<()> {
    // `try_state` rather than `state`: the menu is not installed when the menu
    // build failed at startup (or on a platform without one), and a missing
    // state must be a plain error the frontend can log, not a panic that takes
    // the whole command bridge down.
    let state = app
        .try_state::<AppMenuState>()
        .ok_or_else(|| GitnadoError::OperationFailed("application menu is not available".into()))?;

    state.apply_with_history(
        &items,
        history_mode.as_deref(),
        &history_labels.unwrap_or_default(),
    )
}

#[cfg(test)]
mod tests {
    use crate::menu::{AppMenuState, MenuItemUpdate};

    #[test]
    fn applying_an_update_for_a_missing_item_is_reported() {
        let state = AppMenuState::default();
        let result = state.apply(&[MenuItemUpdate {
            id: "no-such-item".into(),
            enabled: false,
            accelerator: None,
        }]);
        assert!(result.is_err());
    }
}
