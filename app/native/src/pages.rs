use crate::{
    locale::Language,
    model::Action,
    shell_pages::ShellPages,
    transfers::{globe, TransferPages},
    ui::{page_header, Page},
};
use eframe::egui::Ui;
use serde_json::Value;

#[derive(Default)]
pub struct Pages {
    transfer_pages: TransferPages,
    shell_pages: ShellPages,
}

impl Pages {
    pub(crate) fn show_backdrop(&self, ui: &mut Ui, page: Page, state: &Value) {
        let torrent = if page == Page::Downloads {
            self.transfer_pages.torrent_backdrop(state)
        } else {
            None
        };
        globe::scene(ui, page, state, torrent, state["restartRequired"] == true);
    }

    pub fn show(&mut self, ui: &mut Ui, page: Page, state: &Value, out: &mut Vec<Action>) {
        if state["restartRequired"] == true {
            self.shell_pages.show(ui, page, state, out);
            return;
        }

        let subtitle = match page {
            // @personal-begin
            Page::Search => "Search the providers you enable. Add your own Torznab indexer in Search settings to get started.",
            // @personal-end
            Page::Downloads => "Downloads can use several networks at once. If you allow direct traffic, eligible networks can carry downloads without a tunnel.",
            _ => {
                self.shell_pages.show(ui, page, state, out);
                return;
            }
        };
        self.shell_pages.leave();
        ui.spacing_mut().item_spacing.y = 6.0;
        if page != Page::Downloads || !self.transfer_pages.torrent_detail_open() {
            page_header(ui, Language::from_state(state).page(page), subtitle, None);
        }

        match page {
            // @personal-begin
            Page::Search => self.transfer_pages.search(ui, state, out),
            // @personal-end
            Page::Downloads => self.transfer_pages.downloads(ui, state, out),
            _ => {}
        }
    }

    pub fn leave_shell(&mut self) {
        self.shell_pages.leave();
    }
}
