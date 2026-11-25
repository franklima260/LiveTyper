//! For the Text Trace: reads back what the Target Text Box shows around the cursor after a paste,
//! through UI Automation. The Windows counterpart of the AT-SPI read-back in `src/linux/a11y.rs`.
//!
//! Only the pasted characters, up to `CONTEXT_CHARS` before them and 2 after them are read, and
//! `ReadBack::from_text` hides the user's own text at once (ADR 0010).

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationTextPattern, IUIAutomationTextPattern2,
    IUIAutomationTextRange, TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start,
    TextUnit_Character, UIA_TextPattern2Id, UIA_TextPatternId,
};
use windows::core::BOOL;

use crate::trace::{CONTEXT_CHARS, ReadBack};

/// Reads the focused text box. Call it on a worker thread, not the UI thread: UI Automation
/// calls into the target app and can wait for it.
pub fn read_back(sent_chars: usize) -> ReadBack {
    unsafe {
        let initialized = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let result = read(sent_chars);
        if initialized {
            CoUninitialize();
        }
        result
    }
}

unsafe fn read(sent_chars: usize) -> ReadBack {
    let automation: IUIAutomation = match unsafe {
        CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
    } {
        Ok(automation) => automation,
        Err(e) => return ReadBack::Unavailable(format!("UI Automation is not available ({e})")),
    };
    let Ok(element) = (unsafe { automation.GetFocusedElement() }) else {
        return ReadBack::Unavailable("no element has the keyboard focus".into());
    };
    let Some(caret) = (unsafe { caret_range(&element) }) else {
        return ReadBack::Unavailable(
            "the focused app did not report its text box over UI Automation".into(),
        );
    };
    unsafe {
        let before = caret.Clone();
        let after = caret.Clone();
        let (Ok(before), Ok(after)) = (before, after) else {
            return ReadBack::Unavailable("the focused app did not return its text".into());
        };
        let back = -((sent_chars + CONTEXT_CHARS) as i32);
        if before
            .MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, back)
            .is_err()
            || after
                .MoveEndpointByUnit(TextPatternRangeEndpoint_End, TextUnit_Character, 2)
                .is_err()
        {
            return ReadBack::Unavailable("the focused object has no text cursor".into());
        }
        let (Ok(before), Ok(after)) = (before.GetText(-1), after.GetText(-1)) else {
            return ReadBack::Unavailable("the focused app did not return its text".into());
        };
        let before = before.to_string();
        let cursor = before.chars().count();
        ReadBack::from_text(&format!("{before}{after}"), cursor, sent_chars)
    }
}

/// An empty range at the text cursor: from the TextPattern2 caret, or else from the end of the
/// selection of a TextPattern.
unsafe fn caret_range(
    element: &windows::Win32::UI::Accessibility::IUIAutomationElement,
) -> Option<IUIAutomationTextRange> {
    unsafe {
        if let Ok(pattern) =
            element.GetCurrentPatternAs::<IUIAutomationTextPattern2>(UIA_TextPattern2Id)
        {
            let mut active = BOOL::default();
            if let Ok(caret) = pattern.GetCaretRange(&mut active) {
                return Some(caret);
            }
        }
        let pattern = element
            .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
            .ok()?;
        let selection = pattern.GetSelection().ok()?;
        if selection.Length().ok()? < 1 {
            return None;
        }
        let range = selection.GetElement(0).ok()?;
        let caret = range.Clone().ok()?;
        caret
            .MoveEndpointByRange(
                TextPatternRangeEndpoint_Start,
                &range,
                TextPatternRangeEndpoint_End,
            )
            .ok()?;
        Some(caret)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With nothing focused that has text (a test runner), the read-back says why, instead of
    /// failing or hanging.
    #[test]
    fn read_back_without_a_text_box_gives_a_reason() {
        match read_back(5) {
            ReadBack::Unavailable(reason) => assert!(!reason.is_empty()),
            // A developer may run the tests from an editor that has a text cursor.
            ReadBack::Read { .. } => {}
        }
    }
}
