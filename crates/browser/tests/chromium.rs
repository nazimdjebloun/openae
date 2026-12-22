//! The browser with a real Chromium: the one openAE installed, or the one
//! `OPENAE_TEST_BROWSER` names. Without either there is nothing to test.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use browser::{
    Button, DialogKind, Engine, Held, Level, Page, Picture, Signal, Signals, Viewport, address,
};

const PAGE: &str = r#"<!doctype html><title>Shop</title>
<h1>Orders</h1>
<form onsubmit="event.preventDefault(); out.textContent = 'Hello ' + who.value + ' ' + size.value">
<label>Name <input id=who value=old></label>
<label>Size <select id=size><option>Small<option>Large</select></label>
<button>Send</button></form>
<p id=out></p>
<a href="/two" target=_blank>Other tab</a> <a href="/two">Next</a>
<button onclick="out.textContent = confirm('Sure?') ? 'yes' : 'no'">Ask</button>
<button onclick="console.error('it broke', 42); fetch('/missing')">Break</button>"#;

struct Setup {
    engine: Arc<Engine>,
    page: Arc<Page>,
    signals: Signals,
    site: String,
    _folder: assert_fs::TempDir,
}

fn program() -> Option<PathBuf> {
    std::env::var_os("OPENAE_TEST_BROWSER").map(PathBuf::from)
}

/// Serves [`PAGE`], and a second page at `/two`.
fn serve() -> String {
    let server = TcpListener::bind("127.0.0.1:0").expect("a port");
    let site = format!("http://{}", server.local_addr().expect("an address"));
    std::thread::spawn(move || {
        for mut visitor in server.incoming().flatten() {
            let mut asked = [0; 4096];
            let count = visitor.read(&mut asked).unwrap_or(0);
            let asked = String::from_utf8_lossy(&asked[..count]).into_owned();
            let (status, body) = match asked.split_whitespace().nth(1) {
                Some("/") => ("200 OK", PAGE),
                Some("/two") => ("200 OK", "<!doctype html><title>Two</title><p>Second page"),
                _ => ("404 Not Found", "nothing"),
            };
            let _ = write!(
                visitor,
                "HTTP/1.1 {status}\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    site
}

async fn setup() -> Option<Setup> {
    let Some(program) = program() else {
        eprintln!("skipped: OPENAE_TEST_BROWSER is not set");
        return None;
    };
    let folder = assert_fs::TempDir::new().expect("temp dir");
    let engine = Engine::start(&program, &folder.path().join("state"), 1.).expect("an engine");
    let jar = engine.jar().await.expect("a jar");
    let (page, signals) = engine
        .open(&jar, Viewport::default())
        .await
        .expect("a page");
    let site = serve();
    page.go(&address::read(&site, folder.path()).expect("an address"))
        .await
        .expect("it opens");
    assert!(page.loaded().await);
    Some(Setup {
        engine,
        page,
        signals,
        site,
        _folder: folder,
    })
}

/// The number the outline gives the line with `words`.
fn number(outline: &str, words: &str) -> usize {
    outline
        .lines()
        .find(|line| line.contains(words))
        .and_then(|line| line.rsplit_once('[')?.1.trim_end_matches(']').parse().ok())
        .unwrap_or_else(|| panic!("no {words} in\n{outline}"))
}

async fn until<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let started = Instant::now();
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(started.elapsed() < Duration::from_secs(10), "no {what}");
        smol::Timer::after(Duration::from_millis(20)).await;
    }
}

#[test]
fn an_agent_reads_fills_and_clicks() {
    smol::block_on(async {
        let Some(on) = setup().await else { return };
        let outline = on.page.outline().await.expect("an outline");
        assert!(outline.contains("heading \"Orders\" 1"), "{outline}");
        assert!(outline.contains("= \"old\""), "{outline}");
        let fill = |words: &str| number(&outline, words);
        on.page.fill(fill("textbox"), "Ada").await.expect("filled");
        on.page
            .fill(fill("combobox"), "large")
            .await
            .expect("picked");
        assert!(on.page.fill(fill("combobox"), "Huge").await.is_err());
        on.page
            .click(fill("button \"Send\""), Button::Left, 1)
            .await
            .expect("clicked");
        assert!(on.page.shows("Hello Ada Large").await.expect("looked"));
        assert_eq!(on.page.run("1 + 1").await.as_deref(), Ok("2"));
        assert!(on.page.run("nonsense()").await.is_err());
        assert!(on.page.click(99, Button::Left, 1).await.is_err());
    });
}

#[test]
fn history_console_and_requests_are_kept() {
    smol::block_on(async {
        let Some(on) = setup().await else { return };
        let state = until("title", || {
            Some(on.page.state()).filter(|state| state.title == "Shop")
        })
        .await;
        assert!(!state.can_go_back, "the empty first page doesn't count");
        let outline = on.page.outline().await.expect("an outline");
        on.page
            .click(number(&outline, "button \"Break\""), Button::Left, 1)
            .await
            .expect("clicked");
        let line = until("console line", || {
            on.page
                .console()
                .into_iter()
                .find(|line| line.text.contains("it broke"))
        })
        .await;
        assert_eq!(
            (line.text.as_str(), line.level),
            ("it broke 42", Level::Error)
        );
        let missing = until("failed request", || {
            on.page
                .requests()
                .into_iter()
                .find(|request| request.url.ends_with("/missing") && request.status.is_some())
        })
        .await;
        assert_eq!(missing.status, Some(404));

        on.page
            .click(number(&outline, "link \"Next\""), Button::Left, 1)
            .await
            .expect("clicked");
        until("second page", || {
            let state = on.page.state();
            (state.title == "Two" && state.can_go_back).then_some(())
        })
        .await;
        assert!(on.page.state().url.ends_with("/two"));
        on.page.step(false).await.expect("back");
        until("first page", || {
            let state = on.page.state();
            (state.title == "Shop" && state.can_go_forward).then_some(())
        })
        .await;
    });
}

#[test]
fn dialogs_wait_and_links_open_new_tabs() {
    use futures::StreamExt as _;
    smol::block_on(async {
        let Some(mut on) = setup().await else { return };
        let outline = on.page.outline().await.expect("an outline");
        let page = on.page.clone();
        let ask = number(&outline, "button \"Ask\"");
        let clicking = smol::spawn(async move { page.click(ask, Button::Left, 1).await });
        let dialog = until("dialog", || on.page.dialog()).await;
        assert_eq!(dialog.message, "Sure?");
        assert_eq!(dialog.kind, DialogKind::Confirm);
        on.page.answer(true, None).await.expect("answered");
        clicking.await.expect("clicked");
        assert!(on.page.shows("yes").await.expect("looked"));
        assert_eq!(on.page.dialog(), None);

        on.page
            .click(number(&outline, "link \"Other tab\""), Button::Left, 1)
            .await
            .expect("clicked");
        let opened = loop {
            let signal = on.signals.next().await.expect("a signal");
            if let Signal::Opened(page, signals) = signal {
                break (page, signals);
            }
        };
        until("the new tab's page", || {
            (opened.0.state().title == "Two").then_some(())
        })
        .await;
    });
}

#[test]
fn pictures_come_while_watched_and_typing_shows() {
    smol::block_on(async {
        let Some(on) = setup().await else { return };
        assert!(on.page.picture().is_none());
        on.page.watch(true).await.expect("watched");
        let picture = until("a picture", || on.page.picture()).await;
        assert_eq!((picture.width, picture.height), (1280, 800));
        assert_eq!(picture.bgra.len(), 1280 * 800 * 4);

        on.page.run("who.focus()").await.expect("focused");
        on.page.key("end", None, Held::default());
        for letter in ["e", "r"] {
            on.page.key(letter, Some(letter), Held::default());
        }
        on.page.paste("!").await.expect("pasted");
        assert_eq!(on.page.run("who.value").await.as_deref(), Ok("\"older!\""));
        until("a picture of it", || on.page.picture()).await;

        let phone = Viewport {
            width: 390,
            height: 844,
            mobile: true,
            ..Viewport::default()
        };
        on.page.fit(phone).await.expect("fitted");
        until("a narrow picture", || {
            on.page.picture().filter(|picture| picture.width == 390)
        })
        .await;

        // Drawn at the size it is shown, and photographed at its own.
        let laptop = Viewport {
            width: 1440,
            height: 900,
            scale: 0.5,
            mobile: false,
        };
        on.page.fit(laptop).await.expect("fitted");
        until("a small picture", || {
            let small = |picture: &Picture| (picture.width, picture.height) == (720, 450);
            on.page.picture().filter(small)
        })
        .await;
        let photograph = on.page.photograph().await.expect("a photograph");
        let photograph = STANDARD.decode(photograph).expect("base64");
        assert_eq!(photograph[16..20], 1440_u32.to_be_bytes());
        assert_eq!(photograph[20..24], 900_u32.to_be_bytes());
    });
}

#[test]
fn a_server_that_is_off_is_explained() {
    smol::block_on(async {
        let Some(on) = setup().await else { return };
        let off = {
            let port = TcpListener::bind("127.0.0.1:0").expect("a port");
            port.local_addr().expect("an address").port()
        };
        let url = address::read(&off.to_string(), std::path::Path::new(".")).expect("an address");
        on.page.go(&url).await.expect("asked");
        let state = on.page.state();
        assert!(state.problem.expect("a problem").contains("server running"));
        assert!(state.url.contains(&off.to_string()), "{}", state.url);
        // And back to one that is on.
        on.page
            .go(&address::read(&on.site, std::path::Path::new(".")).expect("an address"))
            .await
            .expect("it opens");
        until("no problem", || {
            on.page.state().problem.is_none().then_some(())
        })
        .await;
        assert!(!on.engine.ended());
    });
}

#[test]
#[ignore = "downloads about 130 MB"]
fn the_download_is_checked_and_starts() {
    let folder = assert_fs::TempDir::new().expect("temp dir");
    let came = std::sync::atomic::AtomicU64::new(0);
    let program = browser::install::install(folder.path(), &Default::default(), |bytes| {
        came.store(bytes, std::sync::atomic::Ordering::Relaxed);
    })
    .expect("installed");
    let build = browser::install::build().expect("a build");
    assert_eq!(came.into_inner(), build.size);
    assert_eq!(
        browser::install::installed(folder.path()),
        Some(program.clone())
    );
    let engine = Engine::start(&program, &folder.path().join("state"), 1.).expect("an engine");
    assert!(!engine.ended());
    drop(engine);
    // It still runs for a moment, and Windows keeps its files until then.
    std::thread::sleep(Duration::from_secs(2));
}
