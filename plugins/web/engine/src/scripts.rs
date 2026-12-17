//! Running a page's scripts: `blitz-vibey-script`'s document, which is
//! given what it does not do by itself, the network.
//!
//! A script and what it imports may come from anywhere, as in a browser.
//! What a page asks for with `fetch()` it reads, so that is held to the
//! page's own origin: the program sees no response's headers, where
//! another origin would say it may be read.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use blitz_net::Provider;
use blitz_traits::net::Request;
use blitz_vibey_script::{
    DefaultScriptFetcher, FetchError, ScriptDocument, ScriptFetcher, document_may_load,
};
use encoding_rs::{Encoding, UTF_8};
use tokio::runtime::Handle;
use url::Url;

use crate::text;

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

/// How long the page waits for the scripts it names, which it is shown
/// without until then: one that has not come by then is missing.
const FOR_SCRIPTS: Duration = Duration::from_secs(10);

/// How long it waits for what a script asks for as it runs. Nothing else
/// of the page goes on meanwhile.
const FOR_A_READING: Duration = Duration::from_secs(5);

/// Runs the page's scripts. What they leave to be run later is run as the
/// document is polled.
pub fn run(document: &mut ScriptDocument) {
    document.eval(MARKING);
    document.execute_scripts();
}

/// What fetches a page's scripts, and what those ask for.
#[derive(Clone)]
pub struct Fetcher {
    /// Where the page is.
    pub page: Option<Url>,
    /// What it is written in, and its scripts where they do not say.
    pub encoding: &'static Encoding,
    /// The scripts the page names, by their URLs, or why one did not come.
    pub sources: Arc<Mutex<HashMap<Url, Result<String, String>>>>,
    pub net: Arc<Provider>,
    pub runtime: Handle,
}

/// What is at `url`, with where it came from in the end, if it is there
/// before `patience` is over.
async fn fetched(
    net: &Provider,
    url: &Url,
    patience: Duration,
) -> Result<(String, Vec<u8>), String> {
    let fetching = net.fetch_async(Request::get(url.clone()));
    match tokio::time::timeout(patience, fetching).await {
        Ok(Ok((came_from, bytes))) => Ok((came_from, bytes.to_vec())),
        Ok(Err(error)) => Err(error.to_string()),
        Err(_) => Err(format!("nothing came in {} s", patience.as_secs())),
    }
}

impl Fetcher {
    /// Fetches the scripts at `urls`, for the page to run.
    pub fn fetch_all(&self, urls: Vec<Url>) -> impl Future<Output = ()> + Send + use<> {
        let fetcher = self.clone();
        let urls = urls.into_iter().filter(move |url| fetcher.may_load(url));
        let fetching: Vec<_> = (urls.zip(std::iter::repeat(self.clone())))
            .map(|(url, fetcher)| {
                tokio::spawn(async move {
                    let script = fetched(&fetcher.net, &url, FOR_SCRIPTS).await;
                    let source = script.map(|(_, bytes)| text::decoded(&bytes, fetcher.encoding));
                    fetcher.sources.lock().unwrap().insert(url, source);
                })
            })
            .collect();
        async move {
            for script in fetching {
                let _ = script.await;
            }
        }
    }

    fn may_load(&self, url: &Url) -> bool {
        document_may_load(self.page.as_ref(), url)
    }

    /// Waits for what is at `url`, and for nothing else meanwhile: that a
    /// fetcher answers at once is the script document's.
    fn wait(&self, url: &Url) -> Result<(String, Vec<u8>), FetchError> {
        (self.runtime)
            .block_on(fetched(&self.net, url, FOR_A_READING))
            .map_err(FetchError::InvalidData)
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
        let (came_from, bytes) = self.wait(&url)?;
        match Url::parse(&came_from) {
            Ok(came_from) if own(&came_from) => Ok(text::decoded(&bytes, UTF_8)),
            _ => Err(FetchError::Forbidden(url)),
        }
    }
}

impl ScriptFetcher for Fetcher {
    fn fetch(&self, url: &Url) -> Result<String, FetchError> {
        if let Some(asked) = url.as_str().strip_prefix(READ) {
            return self.read(asked);
        }
        if !self.may_load(url) {
            return Err(FetchError::Forbidden(url.clone()));
        }
        if let Some(source) = self.sources.lock().unwrap().get(url) {
            return source.clone().map_err(FetchError::InvalidData);
        }
        match url.scheme() {
            "http" | "https" => {
                let (_, bytes) = self.wait(url)?;
                Ok(text::decoded(&bytes, self.encoding))
            }
            _ => DefaultScriptFetcher.fetch(url),
        }
    }
}
