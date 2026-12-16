//! Running a page's scripts: `blitz-vibey-script`'s document, which is
//! given what it does not do by itself, the network.
//!
//! A script and what it imports may come from anywhere, as in a browser.
//! What a page asks for with `fetch()` it reads, so that is held to the
//! page's own origin: the program sees no response's headers, where
//! another origin would say it may be read.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use blitz_dom::DocumentConfig;
use blitz_net::Provider;
use blitz_traits::net::Request;
use blitz_vibey_script::{DefaultScriptFetcher, FetchError, ScriptDocument, ScriptFetcher};
use tokio::runtime::Handle;
use url::Url;

/// What marks a URL as one `fetch()` asks for. The fetcher is asked for
/// those and for scripts alike.
const READ: &str = "horizon-read:";

/// Has `fetch()` mark its URLs, before a script of the page's runs: the
/// one way to the network that leaves them unmarked is kept from the page.
const MARKING: &str = r#"{
    const ask = globalThis.__blitz_fetch_sync;
    if (typeof ask !== "function") throw new Error("no __blitz_fetch_sync to mark");
    globalThis.__blitz_fetch_sync = (url) => {
        const [status, , text] = ask(`horizon-read:${url}`);
        return [status, new URL(url, location.href).href, text];
    };
}"#;

/// The sources of the scripts a page names, by their URLs.
#[derive(Clone, Default)]
pub struct Sources(Arc<Mutex<HashMap<Url, String>>>);

impl Sources {
    /// Fetches the scripts at `urls`. One that does not come is asked for
    /// again as it is to run, and said to be missing then.
    pub async fn fetch(self, net: Arc<Provider>, urls: Vec<Url>) {
        let fetching = urls.into_iter().map(|url| {
            let (net, sources) = (net.clone(), self.clone());
            tokio::spawn(async move {
                if let Ok((_, bytes)) = net.fetch_async(Request::get(url.clone())).await {
                    let source = String::from_utf8_lossy(&bytes).into_owned();
                    sources.0.lock().unwrap().insert(url, source);
                }
            })
        });
        for script in fetching.collect::<Vec<_>>() {
            let _ = script.await;
        }
    }
}

/// The document of the page at `url`. Its scripts are run by [`run`].
pub fn document(
    url: &str,
    markup: &str,
    config: DocumentConfig,
    sources: Sources,
    net: Arc<Provider>,
    runtime: Handle,
) -> ScriptDocument {
    ScriptDocument::from_markup(markup, config).with_fetcher(Fetcher {
        page: Url::parse(url).ok(),
        sources,
        net,
        runtime,
    })
}

/// Runs the page's scripts. What they leave to be run later is run as the
/// document is polled.
pub fn run(document: &mut ScriptDocument) {
    document.eval(MARKING);
    document.execute_scripts();
}

struct Fetcher {
    /// Where the page is.
    page: Option<Url>,
    sources: Sources,
    net: Arc<Provider>,
    runtime: Handle,
}

impl Fetcher {
    /// Waits for what is at `url`, and for nothing else meanwhile: that a
    /// fetcher answers at once is the script document's.
    fn wait(&self, url: &Url) -> Result<(String, String), FetchError> {
        let request = Request::get(url.clone());
        match self.runtime.block_on(self.net.fetch_async(request)) {
            Ok((url, bytes)) => Ok((url, String::from_utf8_lossy(&bytes).into_owned())),
            Err(error) => Err(FetchError::InvalidData(error.to_string())),
        }
    }

    /// What the page's `fetch()` of `asked` reads.
    fn read(&self, asked: &str) -> Result<String, FetchError> {
        let page = (self.page.as_ref()).ok_or_else(|| {
            FetchError::InvalidData("a page that is nowhere fetches nothing".to_string())
        })?;
        let url = (page.join(asked)).map_err(|error| FetchError::InvalidData(error.to_string()))?;
        if url.scheme() == "data" {
            return DefaultScriptFetcher.fetch(&url);
        }
        // (An origin that is not of the network is no other's, nor its own.)
        let own = |url: &Url| url.origin() == page.origin();
        if !own(&url) {
            return Err(FetchError::Forbidden(url));
        }
        let (came_from, text) = self.wait(&url)?;
        match Url::parse(&came_from) {
            Ok(came_from) if own(&came_from) => Ok(text),
            _ => Err(FetchError::Forbidden(url)),
        }
    }
}

impl ScriptFetcher for Fetcher {
    fn fetch(&self, url: &Url) -> Result<String, FetchError> {
        if let Some(asked) = url.as_str().strip_prefix(READ) {
            return self.read(asked);
        }
        if let Some(source) = self.sources.0.lock().unwrap().get(url) {
            return Ok(source.clone());
        }
        match url.scheme() {
            "http" | "https" => self.wait(url).map(|(_, text)| text),
            _ => DefaultScriptFetcher.fetch(url),
        }
    }
}
