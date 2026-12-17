//! The network as a page has it: a file of the machine's is for a page
//! that is one itself.

use std::sync::{Arc, Mutex};

use blitz_net::Provider;
use blitz_traits::navigation::{NavigationOptions, NavigationProvider};
use blitz_traits::net::{NetHandler, NetProvider, NetWaker, Request};
use blitz_vibey_script::document_may_load;
use url::Url;

use crate::{Event, Events, Waking};

/// What the page at `page` fetches: its pictures, styles and frames.
pub struct OfPage {
    pub page: Option<Url>,
    pub net: Arc<Provider>,
    pub waking: Arc<Waking>,
}

impl NetProvider for OfPage {
    fn fetch(&self, document: usize, request: Request, handler: Box<dyn NetHandler>) {
        if document_may_load(self.page.as_ref(), &request.url) {
            return self.net.fetch(document, request, handler);
        }
        // (Answered later, as the network is: the document is at work on
        // what asked.)
        let waking = self.waking.clone();
        tokio::spawn(async move {
            let url = request.url.to_string();
            handler.error(url.clone(), refused(&url));
            waking.wake(document);
        });
    }
}

/// Where the page at `page` goes.
pub struct Navigation {
    pub page: Option<Url>,
    pub events: Mutex<Events>,
}

impl NavigationProvider for Navigation {
    fn navigate_to(&self, options: NavigationOptions) {
        let event = match document_may_load(self.page.as_ref(), &options.url) {
            true => Event::Go(Box::new(options.into_request())),
            false => Event::Refused(refused(options.url.as_str())),
        };
        let _ = self.events.lock().unwrap().send(event);
    }
}

fn refused(url: &str) -> String {
    format!("the page may not open {url}")
}
