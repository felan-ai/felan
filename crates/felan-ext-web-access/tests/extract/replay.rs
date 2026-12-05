use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use felan_extension::Runner;
use felan_extension::named_events::{MARKITDOWN_PDF_EVENT, PdfConversion, PdfRequest};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, oneshot};
use tokio::task::{JoinHandle, JoinSet};

use super::*;

struct Loopback {
    origin: String,
    paths: Arc<Mutex<Vec<String>>>,
    seen: Arc<Notify>,
    task: JoinHandle<()>,
}

impl Loopback {
    async fn start(routes: Value, other: String) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let paths = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::new(Notify::new());
        let task = tokio::spawn({
            let paths = paths.clone();
            let seen = seen.clone();
            let routes = Arc::new(routes);
            async move {
                let mut connections = JoinSet::new();
                loop {
                    tokio::select! {
                        accepted = listener.accept() => {
                            let (socket, _) = accepted.unwrap();
                            let routes = routes.clone();
                            let paths = paths.clone();
                            let seen = seen.clone();
                            let other = other.clone();
                            connections.spawn(async move {
                                let _ = serve(socket, &routes, &paths, &seen, &other).await;
                            });
                        }
                        _ = connections.join_next(), if !connections.is_empty() => {}
                    }
                }
            }
        });
        Self {
            origin,
            paths,
            seen,
            task,
        }
    }

    fn sorted_paths(&self) -> Vec<String> {
        let mut paths = self.paths.lock().unwrap().clone();
        paths.sort_unstable();
        paths
    }

    async fn wait_until_seen(&self, count: usize) {
        while self.paths.lock().unwrap().len() < count {
            self.seen.notified().await;
        }
    }
}

impl Drop for Loopback {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve(
    socket: TcpStream,
    routes: &Value,
    paths: &Mutex<Vec<String>>,
    seen: &Notify,
    other: &str,
) -> io::Result<()> {
    let mut socket = BufReader::new(socket);
    let mut line = String::new();
    socket.read_line(&mut line).await?;
    let Some(path) = line.split_whitespace().nth(1).map(str::to_owned) else {
        return Ok(());
    };
    loop {
        line.clear();
        if socket.read_line(&mut line).await? == 0 || line == "\r\n" {
            break;
        }
    }
    let route = &routes[&path];
    paths.lock().unwrap().push(path);
    seen.notify_one();
    if route["stall"] == true {
        return std::future::pending().await;
    }
    if route["disconnect"] == true {
        return Ok(());
    }

    let body = if let Some(hex) = route["hex"].as_str() {
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    } else {
        let body = route["body"]
            .as_str()
            .unwrap_or_default()
            .repeat(route["repeat"].as_u64().unwrap_or(1) as usize);
        format!(
            "{}{body}{}",
            route["prefix"].as_str().unwrap_or_default(),
            route["suffix"].as_str().unwrap_or_default(),
        )
        .into_bytes()
    };
    let mut head = format!(
        "HTTP/1.1 {} Test\r\nConnection: close\r\n",
        route["status"]
            .as_u64()
            .unwrap_or(if route.is_null() { 404 } else { 200 })
    );
    if let Some(kind) = route["type"].as_str() {
        head.push_str(&format!("Content-Type: {kind}\r\n"));
    }
    if let Some(location) = route["location"].as_str() {
        head.push_str(&format!(
            "Location: {}\r\n",
            location.replace("$OTHER", other)
        ));
    }
    let chunked = route["chunked"] == true;
    if chunked {
        head.push_str("Transfer-Encoding: chunked\r\n\r\n");
    } else {
        head.push_str(&format!(
            "Content-Length: {}\r\n\r\n",
            route["length"].as_u64().unwrap_or(body.len() as u64)
        ));
    }
    let stream = socket.get_mut();
    stream.write_all(head.as_bytes()).await?;
    if chunked {
        for bytes in body.chunks(64 * 1024) {
            stream
                .write_all(format!("{:x}\r\n", bytes.len()).as_bytes())
                .await?;
            stream.write_all(bytes).await?;
            stream.write_all(b"\r\n").await?;
        }
        stream.write_all(b"0\r\n\r\n").await
    } else {
        stream.write_all(&body).await
    }
}

fn config() -> Value {
    json!({"ssrf": {"allowRanges": ["127.0.0.1/32"]}})
}

fn project_page(page: &Page, origin: &str) -> Value {
    let mut page_value = serde_json::to_value(page).unwrap();
    page_value["url"] = json!(page.url.replacen(origin, "$ORIGIN", 1));
    let units: Vec<_> = page.content.encode_utf16().collect();
    if units.len() >= 5000 {
        page_value["content"] = json!({
            "utf16": units.len(), "bytes": page.content.len(),
            "start": String::from_utf16_lossy(&units[..60]),
            "end": String::from_utf16_lossy(&units[units.len()-60..]),
            "sha256": Sha256::digest(page.content.as_bytes())
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>(),
        });
    }
    page_value
}

#[tokio::test]
async fn replay_original_pages() {
    let cases = felan_json::parse(include_str!("cases.json")).unwrap();
    let mut differences = Vec::new();
    for row in include_str!("recorded.jsonl").lines() {
        let row = felan_json::parse(row).unwrap();
        let Some(name) = row["name"].as_str() else {
            continue;
        };
        let case = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == name)
            .unwrap();
        let mut routes = case["routes"].clone();
        let probe = &case["probes"][row["probeIndex"].as_u64().unwrap() as usize];
        if !probe.is_null() {
            routes["/llms.txt"] = probe.clone();
        }
        let other = Loopback::start(routes.clone(), String::new()).await;
        let server = Loopback::start(routes, other.origin.clone()).await;
        let mut config = config();
        if !case["maximumMB"].is_null() {
            config["pdf"] = json!({"maxSizeMB": case["maximumMB"]});
        }
        let urls = case["urls"]
            .as_array()
            .unwrap()
            .iter()
            .map(|path| format!("{}{}", server.origin, path.as_str().unwrap()))
            .collect();
        let mut runner = Runner::default();
        let events = runner.add_group("extract-test").unwrap();
        let signal = CancellationToken::new();
        let pdf_bytes = Arc::new(Mutex::new(Vec::new()));
        let pdf_result = row["pdf"].as_str().unwrap().to_owned();
        let _listener = events
            .on_event(MARKITDOWN_PDF_EVENT, {
                let pdf_bytes = pdf_bytes.clone();
                move |request: &mut PdfRequest| {
                    assert!(request.claim());
                    assert!(!request.claim());
                    assert!(
                        request
                            .signal
                            .as_ref()
                            .is_some_and(|signal| !signal.is_cancelled())
                    );
                    pdf_bytes
                        .lock()
                        .unwrap()
                        .push(String::from_utf8_lossy(&request.bytes).into_owned());
                    let result = match pdf_result.as_str() {
                        "success" => Ok(PdfConversion {
                            markdown: "[Page 1]\nFirst page evidence".into(),
                            version: "1.0.0".into(),
                            cache_hit: false,
                        }),
                        "missing" => return Ok(()),
                        failure => Err(format!("{failure}: PRIVATE_TOKEN")),
                    };
                    request.respond(Box::pin(async move { result }));
                    Ok(())
                }
            })
            .unwrap();
        let extraction = Extraction {
            config: &config,
            events: &events,
            signal: &signal,
            ignore_llms_txt: case["ignore"] == true,
            timeout_ms: if probe["stall"] == true {
                1_000
            } else {
                HTTP_TIMEOUT_MS
            },
            probes: tokio::sync::Mutex::default(),
        };
        let pages = extraction.pages(urls).await.unwrap();
        let mut pdf_bytes = pdf_bytes.lock().unwrap().clone();
        pdf_bytes.sort_unstable();
        let expected = &row["expected"];
        let pages: Vec<_> = pages
            .iter()
            .map(|page| project_page(page, &server.origin))
            .collect();
        let label = format!("{name} {} {}", row["probeIndex"], row["pdf"]);
        if json!(pages) != expected["pages"] {
            differences.push(format!(
                "{label}\nTypeScript: {}\nRust: {}",
                expected["pages"],
                json!(pages),
            ));
        }
        assert_eq!(json!(server.sorted_paths()), expected["paths"], "{label}");
        assert_eq!(json!(other.sorted_paths()), expected["foreign"], "{label}");
        assert_eq!(json!(pdf_bytes), expected["pdfBytes"], "{label}");
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn replay_original_content_matching() {
    for row in include_str!("recorded.jsonl").lines() {
        let row = felan_json::parse(row).unwrap();
        let Some(content) = row["content"].as_str() else {
            continue;
        };
        let queries: Vec<String> = serde_json::from_value(row["queries"].clone()).unwrap();
        let result = crate::content_find::passages(content, &queries);
        assert_eq!(json!(result), row["expected"], "{queries:?}");
    }
}

#[tokio::test]
async fn cancellation_does_not_start_a_fourth_page() {
    let server = Loopback::start(
        json!({"/one":{"stall":true}, "/two":{"stall":true}, "/three":{"stall":true}}),
        String::new(),
    )
    .await;
    let urls = ["/one", "/two", "/three", "/queued"]
        .into_iter()
        .map(|path| format!("{}{path}", server.origin))
        .collect();
    let mut runner = Runner::default();
    let events = runner.add_group("extract-test").unwrap();
    let signal = CancellationToken::new();
    let config = config();
    let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(pages(urls, &config, &events, false, &signal), async {
            server.wait_until_seen(3).await;
            signal.cancel();
        })
    })
    .await
    .unwrap();
    assert_eq!(result.unwrap_err(), CANCELLED);
    assert_eq!(server.sorted_paths(), ["/one", "/three", "/two"]);
}

#[tokio::test]
async fn cancellation_interrupts_the_llms_probe() {
    let server = Loopback::start(
        json!({
            "/guide": {"type":"text/html", "body":"<html><body>Fallback</body></html>"},
            "/llms.txt": {"stall":true},
        }),
        String::new(),
    )
    .await;
    let mut runner = Runner::default();
    let events = runner.add_group("extract-test").unwrap();
    let signal = CancellationToken::new();
    let config = config();
    let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(
            pages(
                vec![format!("{}/guide", server.origin)],
                &config,
                &events,
                false,
                &signal
            ),
            async {
                server.wait_until_seen(2).await;
                signal.cancel();
            }
        )
    })
    .await
    .unwrap();
    assert_eq!(result.unwrap_err(), CANCELLED);
    assert_eq!(server.sorted_paths(), ["/guide", "/llms.txt"]);
}

#[tokio::test]
async fn cancellation_closes_a_stalled_extraction_body() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/stalled.txt", listener.local_addr().unwrap());
    let (body_sent, pending_body) = oneshot::channel();
    let server = async {
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = BufReader::new(socket);
        let mut line = String::new();
        loop {
            line.clear();
            assert_ne!(socket.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" {
                break;
            }
        }
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 100\r\n\r\npartial")
            .await
            .unwrap();
        body_sent.send(()).unwrap();
        match socket.read(&mut [0]).await {
            Ok(0) => {}
            Err(error) if error.kind() == io::ErrorKind::ConnectionReset => {}
            other => panic!("expected the cancelled request to close its socket, got {other:?}"),
        }
    };
    let mut runner = Runner::default();
    let events = runner.add_group("extract-test").unwrap();
    let signal = CancellationToken::new();
    let config = config();
    let extraction = async {
        let mut batch = std::pin::pin!(pages(vec![url], &config, &events, false, &signal));
        tokio::select! {
            result = &mut batch => panic!("batch completed with an incomplete response: {result:?}"),
            sent = pending_body => sent.unwrap(),
        }
        assert!(futures::poll!(&mut batch).is_pending());
        signal.cancel();
        assert_eq!(batch.await.unwrap_err(), CANCELLED);
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(server, extraction);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn pre_cancelled_extraction_does_not_request_pdf_conversion() {
    let server = Loopback::start(
        json!({"/report.pdf":{"type":"application/pdf","body":"%PDF-1.7\ntext"}}),
        String::new(),
    )
    .await;
    let mut runner = Runner::default();
    let events = runner.add_group("extract-test").unwrap();
    let _listener = events
        .on_event(MARKITDOWN_PDF_EVENT, |_: &mut PdfRequest| {
            panic!("unexpected PDF conversion")
        })
        .unwrap();
    let signal = CancellationToken::new();
    signal.cancel();
    let result = pages(
        vec![format!("{}/report.pdf", server.origin)],
        &config(),
        &events,
        false,
        &signal,
    )
    .await;
    assert_eq!(result.unwrap_err(), CANCELLED);
    assert!(server.sorted_paths().is_empty());
}

#[tokio::test]
async fn waits_for_converter_cleanup_after_cancellation() {
    let server = Loopback::start(
        json!({"/report":{"type":"application/pdf","body":"%PDF-1.7\ntext"}}),
        String::new(),
    )
    .await;
    let mut runner = Runner::default();
    let events = runner.add_group("extract-test").unwrap();
    let started = Arc::new(Notify::new());
    let waiting = Arc::new(Notify::new());
    let cleaned = Arc::new(Notify::new());
    let _listener = events
        .on_event(MARKITDOWN_PDF_EVENT, {
            let (started, waiting, cleaned) = (started.clone(), waiting.clone(), cleaned.clone());
            move |request: &mut PdfRequest| {
                assert!(request.claim());
                let signal = request.signal.clone().unwrap();
                let (started, waiting, cleaned) =
                    (started.clone(), waiting.clone(), cleaned.clone());
                request.respond(Box::pin(async move {
                    started.notify_one();
                    signal.cancelled().await;
                    waiting.notify_one();
                    cleaned.notified().await;
                    Err("converter aborted".into())
                }));
                Ok(())
            }
        })
        .unwrap();
    let signal = CancellationToken::new();
    let config = config();
    let mut batch = std::pin::pin!(pages(
        vec![format!("{}/report", server.origin)],
        &config,
        &events,
        false,
        &signal
    ));
    tokio::time::timeout(Duration::from_millis(HTTP_TIMEOUT_MS * 2), async {
        tokio::select! {
            result = &mut batch => panic!("batch completed before conversion started: {result:?}"),
            () = started.notified() => {}
        }
        tokio::time::pause();
        tokio::time::advance(Duration::from_millis(HTTP_TIMEOUT_MS + 1)).await;
        assert!(futures::poll!(&mut batch).is_pending());
        assert!(!signal.is_cancelled());
        let cleanup = async {
            signal.cancel();
            waiting.notified().await;
        };
        tokio::select! {
            result = &mut batch => panic!("batch completed before converter cleanup: {result:?}"),
            () = cleanup => {}
        }
        assert!(futures::poll!(&mut batch).is_pending());
        cleaned.notify_one();
        assert_eq!(batch.await.unwrap_err(), CANCELLED);
    })
    .await
    .unwrap();
}
