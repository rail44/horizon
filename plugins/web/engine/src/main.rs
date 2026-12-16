//! Draws a web page for Horizon's web extension: a Blitz document, whose
//! picture is written to standard output as draw commands and whose
//! events are read from standard input (`horizon_drawing`). It opens no
//! window and draws no pixel. Scripts are not run.
//!
//! The extension's words (`Told`) are JSON: `{"go": <url>}` to it, and
//! from it where the page is, whole each time it changes: `{"url",
//! "title", "loading", "error"}`.

use std::io::{BufReader, Write};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use anyrender::{AntiAliasing, PaintScene as _, recording::Scene};
use blitz_dom::{Document, DocumentConfig};
use blitz_html::HtmlDocument;
use blitz_net::Provider;
use blitz_traits::navigation::{NavigationOptions, NavigationProvider};
use blitz_traits::net::{NetWaker, Request};
use blitz_traits::shell::{ClipboardError, ColorScheme, ShellProvider, Viewport};
use blitz_traits::time::Timestamp;
use horizon_drawing::{FromProgram, Sending, ToProgram};
use peniko::kurbo::{Affine, Rect};
use serde_json::{Value, json};
use url::Url;

mod events;

/// How long after a picture the next one of a page that moves by itself
/// is drawn.
const FRAME: Duration = Duration::from_millis(16);

/// What the page's thread waits on.
enum Event {
    Host(ToProgram),
    /// Something the page asked the network for has come.
    Arrived,
    /// The page asked to be somewhere else.
    Go(Box<Request>),
    /// The page the `.0`th going asked for, with where it is.
    Loaded(u64, Result<(String, Vec<u8>), String>),
    /// The host has closed the input.
    Closed,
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

struct Navigation(Mutex<Events>);

impl NavigationProvider for Navigation {
    fn navigate_to(&self, options: NavigationOptions) {
        let going = Event::Go(Box::new(options.into_request()));
        let _ = self.0.lock().unwrap().send(going);
    }
}

struct Arrivals(Mutex<Events>);

impl NetWaker for Arrivals {
    fn wake(&self, _: usize) {
        let _ = self.0.lock().unwrap().send(Event::Arrived);
    }
}

struct Page {
    runtime: tokio::runtime::Runtime,
    net: Arc<Provider>,
    events: Events,
    asked: Arc<Asked>,
    /// The fonts, one set for every page: a font read again for the next
    /// page would be another to the host, and sent again.
    fonts: parley::FontContext,
    document: HtmlDocument,
    /// Width and height in the display's pixels, and the scale.
    shown: (u32, u32, f32),
    origin: Instant,
    /// How many times it has been asked to go somewhere.
    goings: u64,
    url: String,
    loading: bool,
    error: Option<String>,
    /// What was last said of where it is, and of where text is edited.
    said: Value,
    edited_at: Option<[f32; 4]>,
    sending: Sending,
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
        let _ = host.send(Event::Closed);
    });
    let mut page = Page::new(events);
    loop {
        // (A page that moves by itself is drawn again without an event.)
        let first = match page.document.inner().is_animating() {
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
            match event {
                Event::Closed => return,
                event => page.take(event),
            }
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
        let net = {
            let _entered = runtime.enter();
            let waker = Arrivals(Mutex::new(events.clone()));
            Arc::new(Provider::new(Some(Arc::new(waker))))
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
            asked: Arc::default(),
            document: HtmlDocument::from_markup("", DocumentConfig::default()),
            fonts,
            shown: (0, 0, 1.),
            origin: Instant::now(),
            goings: 0,
            url: String::new(),
            loading: false,
            error: None,
            said: Value::Null,
            edited_at: None,
            sending: Sending::default(),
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
            Event::Arrived | Event::Closed => {}
            Event::Go(request) => self.go(*request),
            Event::Loaded(going, loaded) if going == self.goings => self.loaded(loaded),
            Event::Loaded(..) => {}
        }
    }

    fn go(&mut self, request: Request) {
        self.goings += 1;
        self.loading = true;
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
        self.loading = false;
        let (url, bytes) = match loaded {
            Ok(loaded) => loaded,
            Err(error) => return self.error = Some(error),
        };
        let config = DocumentConfig {
            base_url: Some(url.clone()),
            net_provider: Some(self.net.clone()),
            shell_provider: Some(Arc::new(Shell(self.asked.clone()))),
            navigation_provider: Some(Arc::new(Navigation(Mutex::new(self.events.clone())))),
            viewport: Some(self.viewport()),
            font_ctx: Some(self.fonts.clone()),
            time_origin: self.now(),
            ..Default::default()
        };
        let _entered = self.runtime.enter();
        self.document = HtmlDocument::from_markup(&String::from_utf8_lossy(&bytes), config);
        self.url = url;
        // (Nothing of it is under the pointer until that moves.)
        self.asked.ask(FromProgram::Cursor(None));
    }

    /// Lays the page out and writes what has changed of it.
    fn write(&mut self) -> std::io::Result<()> {
        let (width, height, scale) = self.shown;
        let mut messages = Vec::new();
        if width > 0 && height > 0 {
            let now = self.now();
            let _entered = self.runtime.enter();
            self.document.poll(None);
            self.document.resolve_and_settle(now, None);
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
        }
        let edited_at = events::edited_at(&self.document.inner(), scale);
        if edited_at != self.edited_at {
            self.edited_at = edited_at;
            messages.push(FromProgram::EditedAt(edited_at));
        }
        messages.append(&mut self.asked.0.lock().unwrap());
        let title = (self.document.inner().find_title_node()).map(|title| title.text_content());
        let said = json!({
            "url": self.url, "title": title, "loading": self.loading, "error": self.error,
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
