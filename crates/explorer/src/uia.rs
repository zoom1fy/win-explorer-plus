use std::collections::{HashMap, VecDeque};

use uiautomation::UIAutomation;
use uiautomation::core::UIElement;
use uiautomation::patterns::{UIInvokePattern, UISelectionItemPattern, UIWindowPattern};
use uiautomation::types::{ControlType, Handle, TreeScope, UIProperty};
use uiautomation::variants::Variant;
use wxp_core::ExplorerError;

const TAB_VIEW_CLASS: &str = "Microsoft.UI.Xaml.Controls.TabView";
const ADD_BUTTON_ID: &str = "AddButton";
const CLOSE_BUTTON_ID: &str = "CloseButton";
const MAX_TREE_DEPTH: usize = 8;

/// UI Automation access to the WinUI `TabView` of an Explorer window.
///
/// Everything here runs on the worker thread and is never sent elsewhere:
/// `UIElement` values stay inside this struct.
pub(crate) struct Uia {
    /// Cached elements must be dropped before the automation object.
    tab_views: HashMap<isize, UIElement>,
    automation: UIAutomation,
}

impl Uia {
    /// Creates the UIA client. COM must already be initialized as MTA.
    pub(crate) fn new() -> Result<Self, ExplorerError> {
        let automation = UIAutomation::new_direct()
            .map_err(|error| ExplorerError::uia("create IUIAutomation", error.to_string()))?;
        Ok(Self {
            automation,
            tab_views: HashMap::new(),
        })
    }

    /// Index of the selected tab, or `None` when no tab reports selection.
    pub(crate) fn active_tab(&mut self, handle: isize) -> Result<Option<usize>, ExplorerError> {
        self.with_tab_view(handle, "active_tab", |automation, tab_view| {
            let items = tab_items(automation, tab_view, "active_tab")?;
            for (index, item) in items.iter().enumerate() {
                let selected = item
                    .get_pattern::<UISelectionItemPattern>()
                    .and_then(|pattern| pattern.is_selected())
                    .unwrap_or(false);
                if selected {
                    return Ok(Some(index));
                }
            }
            Ok(None)
        })
    }

    /// Screen rectangles of the tab items, in strip order.
    pub(crate) fn tab_bounds(
        &mut self,
        handle: isize,
    ) -> Result<Vec<(u32, wxp_core::PixelRect)>, ExplorerError> {
        self.with_tab_view(handle, "tab_bounds", |automation, tab_view| {
            let items = tab_items(automation, tab_view, "tab_bounds")?;
            let mut bounds = Vec::new();
            for (index, item) in items.iter().enumerate() {
                let rect = item.get_bounding_rectangle().map_err(|error| {
                    ExplorerError::uia("tab_bounds: bounding_rectangle", error.to_string())
                })?;
                let width = rect.get_right() - rect.get_left();
                let height = rect.get_bottom() - rect.get_top();
                if let Ok(area) = wxp_core::PixelRect::new(
                    rect.get_left(),
                    rect.get_top(),
                    width.max(1),
                    height.max(1),
                ) {
                    bounds.push((index as u32, area));
                }
            }
            Ok(bounds)
        })
    }

    pub(crate) fn add_tab(&mut self, handle: isize) -> Result<(), ExplorerError> {
        self.with_tab_view(handle, "add_tab", |automation, tab_view| {
            let button = find_by_automation_id(automation, tab_view, ADD_BUTTON_ID, "add_tab")?;
            button
                .get_pattern::<UIInvokePattern>()
                .map_err(|error| ExplorerError::uia("add_tab: UIInvokePattern", error.to_string()))?
                .invoke()
                .map_err(|error| ExplorerError::uia("add_tab: invoke", error.to_string()))
        })
    }

    pub(crate) fn select_tab(&mut self, handle: isize, index: u32) -> Result<(), ExplorerError> {
        self.with_tab_view(handle, "select_tab", |automation, tab_view| {
            let item = find_tab_item(automation, tab_view, index, "select_tab")?;
            item.get_pattern::<UISelectionItemPattern>()
                .map_err(|error| {
                    ExplorerError::uia("select_tab: UISelectionItemPattern", error.to_string())
                })?
                .select()
                .map_err(|error| ExplorerError::uia("select_tab: select", error.to_string()))
        })
    }

    pub(crate) fn close_tab(&mut self, handle: isize, index: u32) -> Result<(), ExplorerError> {
        self.with_tab_view(handle, "close_tab", |automation, tab_view| {
            let item = find_tab_item(automation, tab_view, index, "close_tab")?;
            let button = find_by_automation_id(automation, &item, CLOSE_BUTTON_ID, "close_tab")?;
            button
                .get_pattern::<UIInvokePattern>()
                .map_err(|error| {
                    ExplorerError::uia("close_tab: UIInvokePattern", error.to_string())
                })?
                .invoke()
                .map_err(|error| ExplorerError::uia("close_tab: invoke", error.to_string()))
        })
    }

    /// Closes the whole top-level window (not just the active tab).
    pub(crate) fn close_window(&mut self, handle: isize) -> Result<(), ExplorerError> {
        self.tab_views.remove(&handle);
        let root = self
            .automation
            .element_from_handle(Handle::from(handle))
            .map_err(|error| {
                ExplorerError::uia("close_window: element_from_handle", error.to_string())
            })?;
        root.get_pattern::<UIWindowPattern>()
            .map_err(|error| {
                ExplorerError::uia("close_window: UIWindowPattern", error.to_string())
            })?
            .close()
            .map_err(|error| ExplorerError::uia("close_window: close", error.to_string()))
    }

    /// Runs `action` against the cached `TabView`, re-locating it once when
    /// the cached element is stale (for example after the window was replaced).
    fn with_tab_view<T>(
        &mut self,
        handle: isize,
        op: &'static str,
        action: impl Fn(&UIAutomation, &UIElement) -> Result<T, ExplorerError>,
    ) -> Result<T, ExplorerError> {
        if let Some(tab_view) = self.tab_views.get(&handle).cloned() {
            match action(&self.automation, &tab_view) {
                Ok(value) => return Ok(value),
                Err(error) => {
                    let handle_hex = format!("0x{handle:X}");
                    tracing::debug!(
                        window = %handle_hex,
                        operation = op,
                        %error,
                        "cached tab view failed, re-locating"
                    );
                    self.tab_views.remove(&handle);
                }
            }
        }

        let tab_view = self.find_tab_view(handle)?;
        let result = action(&self.automation, &tab_view);
        if result.is_ok() {
            self.tab_views.insert(handle, tab_view);
        }
        result
    }

    /// Breadth-first search for the tab strip through the control view.
    ///
    /// A full descendant query from the window costs ~2 seconds; walking
    /// children level by level finds the TabView in ~170 ms once per window,
    /// and every later operation is scoped to its subtree (1–17 ms).
    fn find_tab_view(&self, handle: isize) -> Result<UIElement, ExplorerError> {
        let root = self
            .automation
            .element_from_handle(Handle::from(handle))
            .map_err(|error| ExplorerError::uia("element_from_handle", error.to_string()))?;
        let condition = self
            .automation
            .create_true_condition()
            .map_err(|error| ExplorerError::uia("create_true_condition", error.to_string()))?;
        let mut queue = VecDeque::from([(root, 0usize)]);
        while let Some((element, depth)) = queue.pop_front() {
            if element
                .get_classname()
                .map(|class| class == TAB_VIEW_CLASS)
                .unwrap_or(false)
            {
                return Ok(element);
            }
            if depth < MAX_TREE_DEPTH {
                for child in element
                    .find_all(TreeScope::Children, &condition)
                    .unwrap_or_default()
                {
                    queue.push_back((child, depth + 1));
                }
            }
        }
        Err(ExplorerError::Other(format!(
            "Explorer tab view was not found in window 0x{handle:X}"
        )))
    }
}

fn tab_items(
    automation: &UIAutomation,
    tab_view: &UIElement,
    op: &'static str,
) -> Result<Vec<UIElement>, ExplorerError> {
    let condition = automation
        .create_property_condition(
            UIProperty::ControlType,
            Variant::from(ControlType::TabItem as i32),
            None,
        )
        .map_err(|error| ExplorerError::uia(op, error.to_string()))?;
    tab_view
        .find_all(TreeScope::Descendants, &condition)
        .map_err(|error| ExplorerError::uia(op, error.to_string()))
}

fn find_tab_item(
    automation: &UIAutomation,
    tab_view: &UIElement,
    index: u32,
    op: &'static str,
) -> Result<UIElement, ExplorerError> {
    let items = tab_items(automation, tab_view, op)?;
    items
        .into_iter()
        .nth(index as usize)
        .ok_or_else(|| ExplorerError::Other(format!("tab index {index} is out of range")))
}

fn find_by_automation_id(
    automation: &UIAutomation,
    root: &UIElement,
    automation_id: &str,
    op: &'static str,
) -> Result<UIElement, ExplorerError> {
    let condition = automation
        .create_property_condition(UIProperty::AutomationId, Variant::from(automation_id), None)
        .map_err(|error| ExplorerError::uia(op, error.to_string()))?;
    root.find_first(TreeScope::Descendants, &condition)
        .map_err(|error| ExplorerError::uia(op, error.to_string()))
}
