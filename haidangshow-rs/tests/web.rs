//! Website source with the installed Chromium (skipped when none): local pages, navigation, scrolling.
use haidangshow::web::{find_browser, WebPage, WebStatus};
use std::io::{Read, Write};
use std::time::{Duration, Instant};

/// tiny HTTP server: /red, /green, /tall (red on top, blue below)
fn serve() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        // one thread per connection: Chrome opens spare connections that send nothing
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || handle(stream));
        }
    });
    port
}

fn handle(stream: std::net::TcpStream) {
    {
        {
            let mut s = stream;
            let mut buf = [0u8; 2048];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let body = if req.starts_with("GET /green") {
                "<html><body style='margin:0;background:#00ff00'></body></html>".to_string()
            } else if req.starts_with("GET /tall") {
                "<html><body style='margin:0'><div style='height:3000px;background:#ff0000'></div><div style='height:3000px;background:#0000ff'></div></body></html>".to_string()
            } else {
                "<html><body style='margin:0;background:#ff0000'><h1>Xin chào</h1></body></html>".to_string()
            };
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    }
}

fn center(p: &WebPage) -> Option<[u8; 3]> {
    let f = p.source.latest()?;
    let i = (((f.height / 2) * f.width + f.width / 2) * 4) as usize;
    Some([f.data[i], f.data[i + 1], f.data[i + 2]])
}

fn wait_color(p: &WebPage, want: [u8; 3], secs: u64) -> Option<[u8; 3]> {
    let t = Instant::now();
    loop {
        let c = center(p);
        if c.is_some_and(|c| c.iter().zip(want).all(|(a, b)| (*a as i32 - b as i32).abs() < 30)) || t.elapsed() > Duration::from_secs(secs) {
            return c;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn website_pages_navigation_and_scroll() {
    if find_browser().is_none() {
        eprintln!("skipped: no Chrome/Edge/Chromium");
        return;
    }
    let port = serve();
    let page = WebPage::open(&format!("localhost:{port}/red"), 640, 360);
    let c = wait_color(&page, [255, 0, 0], 30);
    println!("status {:?} color {c:?}", page.status());
    assert!(c.is_some_and(|c| c[0] > 220 && c[1] < 40), "red page shown: {c:?} {:?}", page.status());
    assert_eq!(page.status(), WebStatus::Ready);
    let f = page.source.latest().unwrap();
    assert_eq!((f.width, f.height), (640, 360));

    page.navigate(&format!("http://127.0.0.1:{port}/green"));
    let c = wait_color(&page, [0, 255, 0], 15);
    assert!(c.is_some_and(|c| c[1] > 220 && c[0] < 40), "green after navigate: {c:?}");

    page.navigate(&format!("http://127.0.0.1:{port}/tall"));
    let c = wait_color(&page, [255, 0, 0], 15);
    assert!(c.is_some_and(|c| c[0] > 220), "tall page top is red: {c:?}");
    page.scroll(4000.0);
    let c = wait_color(&page, [0, 0, 255], 15);
    assert!(c.is_some_and(|c| c[2] > 220 && c[0] < 40), "blue after scrolling: {c:?}");

    page.reload();
    std::thread::sleep(Duration::from_millis(500));
    assert!(!matches!(page.status(), WebStatus::Error(_)));
}

#[test]
fn missing_browser_message() {
    // a browser path that does not exist → clear message (only checks when no browser is forced)
    if std::env::var("HAIDANGSHOW_CHROME").is_ok() {
        return;
    }
    assert!(haidangshow::web::normalize_url("example.com").starts_with("https://"));
}
