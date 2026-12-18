use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

/// A single actionable item searchable via the `Ctrl+K` Command Palette.
#[derive(Debug, Clone)]
pub struct PaletteAction {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub shortcut: Option<String>,
    pub icon_name: &'static str,
}

/// Presents a fuzzy/substring-filtered `AdwDialog` command palette for rapid keyboard navigation.
pub fn present_command_palette<F>(
    parent: &gtk4::Window,
    actions: Vec<PaletteAction>,
    on_select: F,
) where
    F: Fn(&str) + 'static,
{
    let dialog = adw::Dialog::builder()
        .title("Command Palette")
        .content_width(540)
        .content_height(460)
        .build();

    let vbox = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(8)
        .margin_start(14)
        .margin_end(14)
        .margin_top(14)
        .margin_bottom(14)
        .build();

    let search_entry = gtk4::SearchEntry::builder()
        .placeholder_text("Jump to video, folder, command, or device action…")
        .hexpand(true)
        .build();
    vbox.append(&search_entry);

    let scroll = gtk4::ScrolledWindow::builder()
        .vexpand(true)
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .build();
    let list_box = gtk4::ListBox::builder()
        .selection_mode(gtk4::SelectionMode::Single)
        .build();
    list_box.add_css_class("boxed-list");
    scroll.set_child(Some(&list_box));
    vbox.append(&scroll);

    let status_label = gtk4::Label::builder()
        .halign(gtk4::Align::Start)
        .visible(false)
        .build();
    status_label.add_css_class("dim-label");
    status_label.add_css_class("caption");
    vbox.append(&status_label);

    dialog.set_child(Some(&vbox));

    let on_select: Rc<dyn Fn(&str)> = Rc::new(on_select);
    let visible_ids: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let all_actions = Rc::new(actions);

    let rebuild_list = {
        let list_box = list_box.clone();
        let all_actions = all_actions.clone();
        let visible_ids = visible_ids.clone();
        let on_select = on_select.clone();
        let dlg_weak = dialog.downgrade();
        let status_lbl = status_label.clone();

        Rc::new(move |query: &str| {
            while let Some(c) = list_box.first_child() {
                list_box.remove(&c);
            }
            visible_ids.borrow_mut().clear();

            let q = query.trim().to_ascii_lowercase();
            let mut total_matches = 0usize;
            let mut shown = 0usize;
            for act in all_actions.iter() {
                if !q.is_empty()
                    && !act.title.to_ascii_lowercase().contains(&q)
                    && !act.subtitle.to_ascii_lowercase().contains(&q)
                {
                    continue;
                }
                total_matches += 1;
                if shown >= 40 {
                    continue;
                }
                let row = adw::ActionRow::builder()
                    .title(glib::markup_escape_text(&act.title).as_str())
                    .subtitle(glib::markup_escape_text(&act.subtitle).as_str())
                    .activatable(true)
                    .build();
                row.add_prefix(&gtk4::Image::from_icon_name(act.icon_name));
                if let Some(ref sc) = act.shortcut {
                    let badge = gtk4::Label::builder()
                        .label(sc)
                        .valign(gtk4::Align::Center)
                        .build();
                    badge.add_css_class("shortcut-kbd");
                    row.add_suffix(&badge);
                }

                let act_id = act.id.clone();
                let cb = on_select.clone();
                let dw = dlg_weak.clone();
                row.connect_activated(move |_| {
                    if let Some(d) = dw.upgrade() {
                        d.close();
                    }
                    cb(&act_id);
                });

                list_box.append(&row);
                visible_ids.borrow_mut().push(act.id.clone());
                shown += 1;
            }

            if total_matches > shown {
                status_lbl.set_label(&format!(
                    "Showing {shown} of {total_matches} matches — type to refine"
                ));
                status_lbl.set_visible(true);
            } else if total_matches == 0 {
                status_lbl.set_label("No matching actions or media");
                status_lbl.set_visible(true);
            } else {
                status_lbl.set_visible(false);
            }

            if let Some(first) = list_box.row_at_index(0) {
                list_box.select_row(Some(&first));
            }
        })
    };

    rebuild_list("");

    {
        let rebuild = rebuild_list.clone();
        search_entry.connect_search_changed(move |entry| {
            rebuild(&entry.text());
        });
    }

    {
        let key_ctrl = gtk4::EventControllerKey::new();
        key_ctrl.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let list_ref = list_box.clone();
        let scroll_ref = scroll.clone();
        let count_ref = visible_ids.clone();
        key_ctrl.connect_key_pressed(move |_, keyval, _, _| {
            let total = count_ref.borrow().len() as i32;
            if total <= 0 {
                return glib::Propagation::Proceed;
            }
            let cur = list_ref.selected_row().map(|r| r.index()).unwrap_or(0);
            let next = match keyval {
                gtk4::gdk::Key::Down => (cur + 1).min(total - 1),
                gtk4::gdk::Key::Up => (cur - 1).max(0),
                gtk4::gdk::Key::Page_Down => (cur + 8).min(total - 1),
                gtk4::gdk::Key::Page_Up => (cur - 8).max(0),
                _ => return glib::Propagation::Proceed,
            };
            if let Some(row) = list_ref.row_at_index(next) {
                list_ref.select_row(Some(&row));
                if let Some(bounds) = row.compute_bounds(&list_ref) {
                    let adj = scroll_ref.vadjustment();
                    let top = bounds.y() as f64;
                    let bot = top + bounds.height() as f64;
                    let cur_top = adj.value();
                    let page = adj.page_size();
                    if top < cur_top {
                        adj.set_value(top);
                    } else if bot > cur_top + page {
                        adj.set_value((bot - page).max(0.0));
                    }
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        search_entry.add_controller(key_ctrl);
    }

    {
        let visible_ids = visible_ids.clone();
        let on_select = on_select.clone();
        let dlg_weak = dialog.downgrade();
        let list_ref = list_box.clone();
        search_entry.connect_activate(move |_| {
            let chosen_idx = list_ref
                .selected_row()
                .map(|r| r.index() as usize)
                .unwrap_or(0);
            if let Some(id) = visible_ids.borrow().get(chosen_idx).cloned() {
                if let Some(d) = dlg_weak.upgrade() {
                    d.close();
                }
                on_select(&id);
            }
        });
    }

    dialog.present(Some(parent));
    search_entry.grab_focus();
}
