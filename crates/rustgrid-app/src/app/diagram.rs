//! Diagram ("Design") tabs: the ribbon's Design menu actions and the tab lifecycle. The canvas,
//! its toolbar and its undo history live in [`DiagramView`].

use std::path::PathBuf;

use gpui::point;
use rustgrid_diagram::{Diagram, Origin};

use super::diagram_view::DiagramView;
use super::*;

/// One open diagram tab.
pub(super) struct DiagramTab {
    /// Stable for the tab's lifetime (tab order, close by id).
    pub(super) id: u64,
    /// The `.graphml` file the tab is bound to; `None` until it is first saved.
    pub(super) path: Option<PathBuf>,
    pub(super) view: Entity<DiagramView>,
}

impl DiagramTab {
    /// The tab title: the file name (or the diagram's name), the kind, and `*` when unsaved.
    pub(super) fn title(&self, cx: &App) -> String {
        let view = self.view.read(cx);
        let name = self
            .path
            .as_ref()
            .and_then(|path| path.file_stem())
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| view.diagram().name.clone());
        let mut title = format!("{name} - {}", t!("diagram.kind"));
        if view.is_dirty() {
            title.push_str(" *");
        }
        title
    }
}

impl AppView {
    /// Design → New Design: an empty, unsaved free diagram named "Untitled Design N".
    pub(super) fn open_new_diagram(&mut self, cx: &mut Context<'_, Self>) {
        self.design_menu_open = false;
        self.untitled_diagrams += 1;
        let name = t!("diagram.untitled", n = self.untitled_diagrams).to_string();
        let id = self.next_diagram_id;
        self.next_diagram_id += 1;
        let app = cx.weak_entity();
        let runtime = self.runtime.clone();
        let theme = self.theme;
        let view = cx
            .new(|cx| DiagramView::new(app, runtime, theme, Diagram::new(name, Origin::Free), cx));
        self.diagrams.push(DiagramTab {
            id,
            path: None,
            view,
        });
        self.activate_diagram(self.diagrams.len() - 1, cx);
    }

    /// Show the diagram at `index` in the content pane.
    pub(super) fn activate_diagram(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        if index >= self.diagrams.len() {
            return;
        }
        self.active_diagram = Some(index);
        self.active_query = None;
        self.active_design = None;
        self.active_grid = None;
        self.active_notebook = None;
        cx.notify();
    }

    /// Close diagram `id`, keeping the shown tab in place (or settling on a neighbour when this
    /// one was shown).
    pub(super) fn close_diagram(&mut self, id: u64, cx: &mut Context<'_, Self>) {
        let Some(position) = self.diagrams.iter().position(|tab| tab.id == id) else {
            return;
        };
        self.diagrams.remove(position);
        match self.active_diagram {
            Some(active) if active == position => {
                self.active_diagram = if self.diagrams.is_empty() {
                    None
                } else {
                    Some(position.min(self.diagrams.len() - 1))
                };
            }
            Some(active) if active > position => self.active_diagram = Some(active - 1),
            _ => {}
        }
        self.settle_after_tab_closed(cx);
        cx.notify();
    }

    /// Close every diagram tab (Close Other / Close All Tabs).
    pub(super) fn close_all_diagrams(&mut self, cx: &mut Context<'_, Self>) {
        while let Some(id) = self.diagrams.last().map(|tab| tab.id) {
            self.close_diagram(id, cx);
        }
    }

    /// The ribbon's Design menu: New Design, then the entries the file and database stages
    /// enable (shown disabled until then).
    pub(super) fn render_design_menu(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        let anchor = self.design_menu_anchor.borrow().bottom_left();
        let items = div()
            .flex()
            .flex_col()
            .w(px(220.0))
            .p_0p5()
            .child(self.context_item(
                "design-new",
                t!("diagram.new").to_string(),
                cx.listener(|this, _event, _window, cx| this.open_new_diagram(cx)),
            ))
            .child(self.context_item_disabled(
                "design-from-database",
                t!("diagram.from_database").to_string(),
            ))
            .child(self.context_item_disabled("design-open", t!("diagram.open").to_string()));
        anchored()
            .position(anchor + point(px(0.0), px(2.0)))
            .anchor(Anchor::TopLeft)
            .child(
                ui::popup_panel(theme)
                    .relative()
                    .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                        // A press on the Design button itself is left to its click, which
                        // toggles the menu closed; closing here would let that click reopen it.
                        if this.design_menu_anchor.borrow().contains(&event.position) {
                            return;
                        }
                        this.design_menu_open = false;
                        cx.notify();
                    }))
                    .child(items),
            )
    }
}
