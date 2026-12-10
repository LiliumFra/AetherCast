// SPDX-License-Identifier: GPL-3.0-only
//! Validation for Linux XDG ScreenCast selection options. This module does not
//! open a session or replace the user's consent in the desktop portal.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum CursorMode {
    Hidden = 1,
    Embedded = 2,
    Metadata = 4,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SelectionError {
    UnverifiedSourceTypes,
    UnsupportedSourceTypes,
    CursorRequiresVersionTwo,
    UnverifiedCursorModes,
    UnsupportedCursorMode,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Selection {
    pub source_types: u32,
    pub multiple: bool,
    pub cursor_mode: Option<u32>,
}

/// Validate before SelectSources: the portal can close a session on invalid
/// input, and the application only gets one selection attempt per session.
pub fn validate_selection(
    version: u32,
    advertised_sources: Option<u32>,
    advertised_cursors: Option<u32>,
    requested_sources: u32,
    multiple: bool,
    cursor: CursorMode,
) -> Result<Selection, SelectionError> {
    let available = advertised_sources.ok_or(SelectionError::UnverifiedSourceTypes)?;
    if requested_sources == 0 || requested_sources & !7 != 0 || requested_sources & !available != 0
    {
        return Err(SelectionError::UnsupportedSourceTypes);
    }
    let cursor_mode = if version < 2 {
        if cursor != CursorMode::Hidden {
            return Err(SelectionError::CursorRequiresVersionTwo);
        }
        None // Older portals only provide the default, hidden cursor.
    } else {
        let mode = cursor as u32;
        let available = advertised_cursors.ok_or(SelectionError::UnverifiedCursorModes)?;
        if mode & available == 0 {
            return Err(SelectionError::UnsupportedCursorMode);
        }
        Some(mode)
    };
    Ok(Selection {
        source_types: requested_sources,
        multiple,
        cursor_mode,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combines_only_known_advertised_sources_and_one_cursor_mode() {
        assert_eq!(
            validate_selection(6, Some(11), Some(14), 3, true, CursorMode::Embedded),
            Ok(Selection {
                source_types: 3,
                multiple: true,
                cursor_mode: Some(2),
            })
        );
        for bits in [0, 4, 8, 9] {
            assert_eq!(
                validate_selection(6, Some(11), Some(14), bits, false, CursorMode::Embedded),
                Err(SelectionError::UnsupportedSourceTypes)
            );
        }
    }

    #[test]
    fn distinguishes_legacy_default_and_unverified_v2_options() {
        assert_eq!(
            validate_selection(1, Some(1), None, 1, false, CursorMode::Hidden)
                .unwrap()
                .cursor_mode,
            None
        );
        assert_eq!(
            validate_selection(1, Some(1), Some(2), 1, false, CursorMode::Embedded),
            Err(SelectionError::CursorRequiresVersionTwo)
        );
        assert_eq!(
            validate_selection(2, Some(1), None, 1, false, CursorMode::Hidden),
            Err(SelectionError::UnverifiedCursorModes)
        );
        assert_eq!(
            validate_selection(2, Some(1), Some(2), 1, false, CursorMode::Hidden),
            Err(SelectionError::UnsupportedCursorMode)
        );
        assert_eq!(
            validate_selection(2, None, Some(1), 1, false, CursorMode::Hidden),
            Err(SelectionError::UnverifiedSourceTypes)
        );
    }
}
