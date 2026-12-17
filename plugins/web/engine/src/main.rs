//! Draws a web page for Horizon's web extension: a Blitz document, whose
//! picture is written to standard output as draw commands and whose
//! events are read from standard input (`horizon_drawing`). It opens no
//! window and draws no pixel. The page's scripts are run (`scripts`).
//!
//! The extension's words (`Told`) are JSON: `{"go": <url>}` to it, and
//! from it where the page is, whole each time it changes: `{"url",
//! "title", "loading", "error"}`.

use std::io::{BufReader, Write};
use std::sync::{Arc, Mutex, mpsc};
use std::task::{Context, Wake, Waker};
use std::time::{Duration, Instant};

use anyrender::{AntiAliasing, PaintScene as _, recording::Scene};
use blitz_dom::{Document, DocumentConfig};
use blitz_net::Provider;
use blitz_traits::net::{NetWaker, Request};
use blitz_traits::shell::{ClipboardError, ColorScheme, ShellProvider, Viewport};
use blitz_traits::time::Timestamp;
use blitz_vibey_script::ScriptDocument;
use horizon_drawing::{FromProgram, Sending, ToProgram};
use peniko::kurbo::{Affine, Rect};
use serde_json::{Value, json};
use url::Url;

mod events;
mod net;
mod scripts;
mod text;

/// How long after a picture the next one of a page that moves by itself
/// is drawn.
const FRAME: Duration = Duration::from_millis(16);

/// What the page's thread waits on.
enum Event {
    Host(ToProgram),
    /// Something the page asked the network for has come, or a timer of
    /// its scripts is due.
    Woken,
    /// The page asked to be somewhere else.
    Go(Box<Request>),
    /// The page asked to be where it may not go, and why not.
    Refused(String),
    /// The page the `.0`th going asked for, with where it is.
    Loaded(u64, Result<(String, Vec<u8>), String>),
    /// The scripts the `.0`th page shown names have been fetched.
    Scripts(u64),
}

type Events = mpsc::Sender<Event>;

/// What the document asks of its shell, kept until it is written.
#[derive(Default)]
struct Asked(Mutex<Vec<FromProgram>>);

impl Asked {
    fn ask(&self, message: FromProgram) {
        self.0.lock().unwrap().push(message);
    }
}

struct Shell(Arc<Asked>);

impl ShellProvider for Shell {
    fn set_cursor(&self, icon: Option<cursor_icon::CursorIcon>) {
        let name = icon.map(|icon| icon.name().to_string());
        self.0.ask(FromProgram::Cursor(name));
    }
    fn request_clipboard_text(&self) -> Result<(), ClipboardError> {
        self.0.ask(FromProgram::WantsPaste);
        Ok(())
    }
    fn set_clipboard_text(&self, text: String) -> Result<(), ClipboardError> {
        self.0.ask(FromProgram::Copy(text));
        Ok(())
    }
}

/// Has the page looked at again.
struct Waking(Mutex<Events>);

impl NetWaker for Waking {
    fn wake(&self, _: usize) {
        let _ = self.0.lock().unwrap().send(Event::Woken);
    }
}

impl Wake for Waking {
    fn wake(self: Arc<Self>) {
        NetWaker::wake(&*self, 0);
    }
}

struct Page {
    runtime: tokio::runtime::Runtime,
    net: Arc<Provider>,
    events: Events,
    waking: Arc<Waking>,
    waker: Waker,
    asked: Arc<Asked>,
    /// The fonts, one set for every page: a font read again for the next
    /// page would be another to the host, and sent again.
    fonts: parley::FontContext,
    document: ScriptDocument,
    /// Whether the document's scripts have been run. Until then it is not
    /// polled, which would run them.
    running: bool,
    /// Width and height in the display's pixels, and the scale.
    shown: (u32, u32, f32),
    origin: Instant,
    /// How many times it has been asked to go somewhere, and whether the
    /// last of them is still under way.
    goings: u64,
    going: bool,
    /// How many pages have been shown: the one shown stays so while
    /// another is on its way, and where that does not come.
    pages: u64,
    url: String,
    error: Option<String>,
    /// What was last said of where it is, and of where text is edited.
    said: Value,
    edited_at: Option<[f32; 4]>,
    sending: Sending,
    /// Whether something may have changed since the last picture was drawn.
    changed: bool,
    /// Whether the host has yet to paint the last picture: the next waits.
    awaited: bool,
}

fn main() {
    let (events, heard) = mpsc::channel();
    let host = events.clone();
    std::thread::spawn(move || {
        let mut input = BufReader::new(std::io::stdin().lock());
        while let Ok(Some(message)) = horizon_drawing::read(&mut input) {
            if host.send(Event::Host(message)).is_err() {
                return;
            }
        }
        // (Not left to the page's thread, which a script may never give
        // back.)
        std::process::exit(0);
    });
    let mut page = Page::new(events);
    loop {
        // (A page that moves by itself is drawn again without an event, but
        // not before its last picture is painted.)
        let first = match !page.awaited && page.document.inner().is_animating() {
            true => match heard.recv_timeout(FRAME) {
                Ok(event) => Some(event),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            },
            false => match heard.recv() {
                Ok(event) => Some(event),
                Err(_) => return,
            },
        };
        // What has come meanwhile goes into the same picture.
        for event in first.into_iter().chain(heard.try_iter()) {
            page.take(event);
        }
        if page.write().is_err() {
            return;
        }
    }
}

impl Page {
    fn new(events: Events) -> Self {
        let runtime = (tokio::runtime::Builder::new_multi_thread())
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("a runtime");
        let waking = Arc::new(Waking(Mutex::new(events.clone())));
        let net = {
            let _entered = runtime.enter();
            Arc::new(Provider::new(Some(waking.clone())))
        };
        let mut fonts = parley::FontContext::new();
        fonts.source_cache.make_shared();
        // (A document made with fonts of its own adds this itself.)
        let bullets = peniko::Blob::new(Arc::new(blitz_dom::BULLET_FONT) as _);
        fonts.collection.register_fonts(bullets, None);
        Self {
            runtime,
            net,
            events,
            waker: waking.clone().into(),
            waking,
            asked: Arc::default(),
            document: ScriptDocument::from_markup("", DocumentConfig::default()),
            running: true,
            fonts,
            shown: (0, 0, 1.),
            origin: Instant::now(),
            goings: 0,
            going: false,
            pages: 0,
            url: String::new(),
            error: None,
            said: Value::Null,
            edited_at: None,
            sending: Sending::default(),
            changed: true,
            awaited: false,
        }
    }

    fn now(&self) -> Timestamp {
        Timestamp::from_duration(self.origin.elapsed())
    }

    fn viewport(&self) -> Viewport {
        let (width, height, scale) = self.shown;
        Viewport::new(width, height, scale, ColorScheme::Light)
    }

    fn take(&mut self, event: Event) {
        if let Event::Host(ToProgram::Painted) = event {
            return self.awaited = false;
        }
        self.changed = true;
        match event {
            Event::Host(ToProgram::Shown {
                width,
                height,
                scale,
            }) => {
                self.shown = (width, height, scale);
                let viewport = self.viewport();
                self.document.inner_mut().set_viewport(viewport);
            }
            Event::Host(ToProgram::Told(words)) => {
                let words: Value = serde_json::from_str(&words).unwrap_or_default();
                match words["go"].as_str().map(Url::parse) {
                    Some(Ok(url)) => self.go(Request::get(url)),
                    Some(Err(error)) => self.error = Some(error.to_string()),
                    None => {}
                }
            }
            Event::Host(message) => {
                let now = self.now();
                let scroll = self.document.inner().viewport_scroll();
                if let Some(event) = events::of(message, (scroll.x, scroll.y), now) {
                    // (What an event fetches is fetched on the runtime.)
                    let _entered = self.runtime.enter();
                    self.document.handle_ui_event(event);
                }
            }
            Event::Woken => {}
            Event::Go(request) => self.go(*request),
            Event::Refused(why) => self.error = Some(why),
            Event::Loaded(going, loaded) if going == self.goings => self.loaded(loaded),
            Event::Scripts(page) if page == self.pages => self.run(),
            Event::Loaded(..) | Event::Scripts(_) => {}
        }
    }

    fn go(&mut self, request: Request) {
        self.goings += 1;
        self.going = true;
        self.error = None;
        let (net, events, going) = (self.net.clone(), self.events.clone(), self.goings);
        self.runtime.spawn(async move {
            let loaded = match net.fetch_async(request).await {
                Ok((url, bytes)) => Ok((url, bytes.to_vec())),
                Err(error) => Err(format!("{error:?}")),
            };
            let _ = events.send(Event::Loaded(going, loaded));
        });
    }

    fn loaded(&mut self, loaded: Result<(String, Vec<u8>), String>) {
        self.going = false;
        let (url, bytes) = match loaded {
            Ok(loaded) => loaded,
            Err(error) => return self.error = Some(error),
        };
        let page = Url::parse(&url).ok();
        let config = DocumentConfig {
            base_url: Some(url.clone()),
            net_provider: Some(Arc::new(net::OfPage {
                page: page.clone(),
                net: self.net.clone(),
                waking: self.waking.clone(),
            })),
            shell_provider: Some(Arc::new(Shell(self.asked.clone()))),
            navigation_provider: Some(Arc::new(net::Navigation {
                page: page.clone(),
                events: Mutex::new(self.events.clone()),
            })),
            viewport: Some(self.viewport()),
            font_ctx: Some(self.fonts.clone()),
            time_origin: self.now(),
            ..Default::default()
        };
        let _entered = self.runtime.enter();
        let encoding = text::encoding_of(&bytes);
        let fetcher = scripts::Fetcher {
            page,
            encoding,
            sources: Default::default(),
            net: self.net.clone(),
            runtime: self.runtime.handle().clone(),
        };
        let markup = text::decoded(&bytes, encoding);
        self.document = ScriptDocument::from_markup(&markup, config).with_fetcher(fetcher.clone());
        self.running = false;
        self.pages += 1;
        self.url = url;
        self.sending.forget_images();
        // (Nothing of it is under the pointer until that moves.)
        self.asked.ask(FromProgram::Cursor(None));
        // It is shown as it is until its scripts are there.
        let fetching = fetcher.fetch_all(self.document.external_script_urls());
        let (events, page) = (self.events.clone(), self.pages);
        self.runtime.spawn(async move {
            fetching.await;
            let _ = events.send(Event::Scripts(page));
        });
    }

    fn run(&mut self) {
        let _entered = self.runtime.enter();
        scripts::run(&mut self.document);
        self.running = true;
    }

    /// Lays the page out and writes what has changed of it: its picture too,
    /// unless the host has yet to paint the last one.
    fn write(&mut self) -> std::io::Result<()> {
        let (width, height, scale) = self.shown;
        let mut messages = Vec::new();
        if width > 0 && height > 0 {
            let now = self.now();
            let _entered = self.runtime.enter();
            // (Asked before it is laid out, which may end what moves.)
            self.changed |= self.document.inner().is_animating();
            if self.running {
                self.document.poll(Some(Context::from_waker(&self.waker)));
            }
            self.document.resolve_and_settle(now, Some(&self.waker));
        }
        if width > 0 && height > 0 && self.changed && !self.awaited {
            self.changed = false;
            let mut scene = Scene::new();
            scene.fill(
                peniko::Fill::NonZero,
                Affine::IDENTITY,
                peniko::Color::WHITE,
                None,
                &Rect::new(0., 0., f64::from(width), f64::from(height)),
                AntiAliasing::Enabled,
            );
            // (The viewport's scale is in the layout: none on top of it.)
            let mut document = self.document.inner_mut();
            blitz_paint::paint_scene(&mut scene, &mut document, 1., width, height, 0, 0);
            drop(document);
            messages = self.sending.picture(scene);
            self.awaited = matches!(messages.last(), Some(FromProgram::Picture { .. }));
        }
        for error in self.document.take_js_errors() {
            eprintln!("{}: {error}", self.url);
        }
        let edited_at = events::edited_at(&self.document.inner(), scale);
        if edited_at != self.edited_at {
            self.edited_at = edited_at;
            messages.push(FromProgram::EditedAt(edited_at));
        }
        messages.append(&mut self.asked.0.lock().unwrap());
        let title = (self.document.inner().find_title_node()).map(|title| title.text_content());
        let loading = self.going || !self.running;
        let said = json!({
            "url": self.url, "title": title, "loading": loading, "error": self.error,
        });
        if said != self.said {
            messages.push(FromProgram::Told(said.to_string()));
            self.said = said;
        }
        let mut out = std::io::stdout().lock();
        for message in &messages {
            out.write_all(&horizon_drawing::encoded(message))?;
        }
        out.flush()
    }
}
