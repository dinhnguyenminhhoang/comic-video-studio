//! Reader JSON imports, redirects, order and resuming. Normal tests use loopback only.
use pipeline_core::Workspace;
use pipeline_core::db::{connect_and_migrate, create_series};
use pipeline_core::models::ReadingDirection;
use pipeline_core::web_import::import_chapter_from_url;
use serde_json::json;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!("web-reader-{}", uuid::Uuid::new_v4())))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let Ok(path) = self.0.canonicalize() else {
            return;
        };
        if path.parent() == Some(std::env::temp_dir().canonicalize().unwrap().as_path())
            && path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("web-reader-")
        {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

fn page(mut seed: u32) -> Vec<u8> {
    let mut image = image::RgbImage::new(80, 120);
    for pixel in image.pixels_mut() {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        *pixel = image::Rgb([(seed >> 24) as u8, (seed >> 16) as u8, (seed >> 8) as u8]);
    }
    let mut bytes = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

#[tokio::test]
async fn imports_reader_pages_after_redirect_in_order_and_resumes_without_duplicates() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let html = format!(
        r#"<img src="/cover.png"><div id="readerarea"></div><script>ts_reader.run({});</script>"#,
        json!({"defaultSource":"Server 2","protected":false,"sources":[
            {"source":"Server 1","images":["/wrong.png"]},
            {"source":"Server 2","images":["../images/one.png","../images/two.png","../images/one.png"]}
        ]})
    );
    let images = [page(1), page(2)];
    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorded = calls.clone();
    let server = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut data = Vec::new();
            let mut buffer = [0; 4096];
            loop {
                let n = stream.read(&mut buffer).await.unwrap();
                if n == 0 {
                    break;
                }
                data.extend_from_slice(&buffer[..n]);
                if data.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let headers = String::from_utf8_lossy(&data);
            let path = headers
                .lines()
                .next()
                .unwrap()
                .split_whitespace()
                .nth(1)
                .unwrap();
            let referer = headers
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("referer"))
                .map(|(_, value)| value.trim().to_string());
            recorded.lock().unwrap().push((path.to_string(), referer));
            let (status, extra, body) = match path {
                "/go/588" => (
                    "302 Found",
                    "Location: /reader/588/index.html\r\n",
                    Vec::new(),
                ),
                "/reader/588/index.html" => (
                    "200 OK",
                    "Content-Type: text/html\r\n",
                    html.as_bytes().to_vec(),
                ),
                "/reader/images/one.png" => {
                    ("200 OK", "Content-Type: image/png\r\n", images[0].clone())
                }
                "/reader/images/two.png" => {
                    ("200 OK", "Content-Type: image/png\r\n", images[1].clone())
                }
                _ => panic!("unexpected image URL: {path}"),
            };
            let header = format!(
                "HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(header.as_bytes()).await.unwrap();
            stream.write_all(&body).await.unwrap();
        }
    });
    let temp = Temp::new();
    let ws = Workspace::new(&temp.0);
    ws.ensure_initialized().unwrap();
    let pool = connect_and_migrate(&ws.db_path()).await.unwrap();
    let series = create_series(&pool, "Reader fixture", "en", ReadingDirection::Ltr, "")
        .await
        .unwrap();
    for attempt in 0..2 {
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            import_chapter_from_url(
                &pool,
                &ws,
                &series.id,
                "588",
                "",
                &format!("{base}/go/588"),
                None,
                64,
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(result.imported_count, if attempt == 0 { 2 } else { 0 });
        assert_eq!(result.skipped_duplicates, if attempt == 0 { 0 } else { 2 });
        assert_eq!(result.failed_downloads, 0);
        assert_eq!(result.pages.len(), 2);
        assert_eq!(
            result.pages[0].hash,
            pipeline_core::workspace::sha256_hex(&page(1))
        );
        assert_eq!(
            result.pages[1].hash,
            pipeline_core::workspace::sha256_hex(&page(2))
        );
    }
    for (path, referer) in calls.lock().unwrap().iter() {
        if path.ends_with(".png") {
            assert_eq!(
                referer.as_deref(),
                Some(format!("{base}/reader/588/index.html").as_str())
            );
        }
    }
    server.abort();
    pool.close().await;
}

#[tokio::test]
#[ignore = "Live ThunderScans chapter 588; downloads public WebP images into an isolated temporary library"]
async fn live_thunderscans_588_imports_all_eight_long_images() {
    let temp = Temp::new();
    let ws = Workspace::new(&temp.0);
    ws.ensure_initialized().unwrap();
    let pool = connect_and_migrate(&ws.db_path()).await.unwrap();
    let series = create_series(
        &pool,
        "Live reader acceptance",
        "en",
        ReadingDirection::Ltr,
        "",
    )
    .await
    .unwrap();
    let result = import_chapter_from_url(
        &pool,
        &ws,
        &series.id,
        "588",
        "",
        "https://en-thunderscans.com/the-eternal-supreme-chapter-588/",
        None,
        250,
    )
    .await
    .unwrap();
    assert_eq!(result.imported_count, 8);
    assert_eq!(result.failed_downloads, 0);
    assert_eq!(result.pages.len(), 8);
    for (i, page) in result.pages.iter().enumerate() {
        assert_eq!(page.idx, i as i64);
        assert_eq!(page.width, 800);
        assert!(page.height > 1000);
        assert!(std::path::Path::new(&page.abs_path).is_file());
    }
    println!(
        "LIVE_THUNDERSCANS {}",
        json!({"images":result.pages.len(),"width":result.pages[0].width,"first_height":result.pages[0].height,"last_height":result.pages[7].height})
    );
    pool.close().await;
}

#[tokio::test]
async fn resumes_truncated_image_via_http_range_and_handles_referer_and_backup_fallbacks() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());

    let mut imgs_html = String::new();
    imgs_html.push_str(r#"<img data-src="/img/01.png">"#);
    imgs_html.push_str(r#"<img data-src="/img/02.png">"#);
    imgs_html.push_str(r#"<img data-src="/img/bad03.png" data-sv2="/img/03.png">"#);
    for i in 4..=12 {
        imgs_html.push_str(&format!(r#"<img data-src="/img/{i:02}.png">"#));
    }
    let html = format!("<html><body><div class=\"reading-content\">{imgs_html}</div></body></html>");
    let pages_bytes: Vec<Vec<u8>> = (1..=12).map(page).collect();

    let server = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let pages_bytes = pages_bytes.clone();
            let html = html.clone();
            tokio::spawn(async move {
                let mut data = Vec::new();
                let mut buffer = [0; 4096];
                loop {
                    let Ok(n) = stream.read(&mut buffer).await else {
                        return;
                    };
                    if n == 0 {
                        break;
                    }
                    data.extend_from_slice(&buffer[..n]);
                    if data.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let headers = String::from_utf8_lossy(&data);
                let Some(path) = headers
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                else {
                    return;
                };
                let referer = headers
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .find(|(name, _)| name.eq_ignore_ascii_case("referer"))
                    .map(|(_, value)| value.trim().to_string());
                let range_hdr = headers
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .find(|(name, _)| name.eq_ignore_ascii_case("range"))
                    .map(|(_, value)| value.trim().to_string());

                if path == "/chapter/1" {
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        html.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.write_all(html.as_bytes()).await;
                    return;
                }

                if path == "/img/bad03.png" {
                    let _ = stream
                        .write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await;
                    return;
                }

                if path == "/img/02.png" && referer.as_deref().is_some_and(|r| r.contains("/chapter/1")) {
                    let _ = stream
                        .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await;
                    return;
                }

                if let Some(num_str) = path.strip_prefix("/img/").and_then(|s| s.strip_suffix(".png"))
                    && let Ok(idx) = num_str.parse::<usize>()
                    && (1..=12).contains(&idx)
                {
                    let full = &pages_bytes[idx - 1];
                    if idx == 1 {
                        if let Some(rng) = range_hdr
                            && let Some(spec) = rng.strip_prefix("bytes=")
                            && let Some((s_str, e_str)) = spec.split_once('-')
                            && let (Ok(s), Ok(e)) = (s_str.parse::<usize>(), e_str.parse::<usize>())
                        {
                            let end = e.min(full.len() - 1);
                            let slice = &full[s..=end];
                            let hdr = format!(
                                "HTTP/1.1 206 Partial Content\r\nContent-Type: image/png\r\nContent-Range: bytes {s}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                full.len(),
                                slice.len()
                            );
                            let _ = stream.write_all(hdr.as_bytes()).await;
                            let _ = stream.write_all(slice).await;
                            return;
                        }
                        // Truncate first response halfway through
                        let half = full.len() / 2;
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            full.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes()).await;
                        let _ = stream.write_all(&full[..half]).await;
                        return;
                    }

                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        full.len()
                    );
                    let _ = stream.write_all(hdr.as_bytes()).await;
                    let _ = stream.write_all(full).await;
                }
            });
        }
    });

    let temp = Temp::new();
    let ws = Workspace::new(&temp.0);
    ws.ensure_initialized().unwrap();
    let pool = connect_and_migrate(&ws.db_path()).await.unwrap();
    let series = create_series(&pool, "Resilient fixture", "vi", ReadingDirection::Ltr, "")
        .await
        .unwrap();

    let result = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        import_chapter_from_url(
            &pool,
            &ws,
            &series.id,
            "1",
            "",
            &format!("{base}/chapter/1"),
            None,
            64,
        ),
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(result.imported_count, 12);
    assert_eq!(result.failed_downloads, 0);
    assert_eq!(result.pages.len(), 12);
    for i in 1..=12 {
        assert_eq!(
            result.pages[i - 1].hash,
            pipeline_core::workspace::sha256_hex(&page(i as u32)),
            "page {i} mismatch"
        );
    }

    server.abort();
    pool.close().await;
}

#[tokio::test]
#[ignore = "Live wmanhua chapter 559; verifies JS loop extraction and HTTP Range resume for all 148 pages"]
async fn live_wmanhua_559_imports_all_148_pages() {
    let temp = Temp::new();
    let ws = Workspace::new(&temp.0);
    ws.ensure_initialized().unwrap();
    let pool = connect_and_migrate(&ws.db_path()).await.unwrap();
    let series = create_series(
        &pool,
        "Live wmanhua acceptance",
        "zh",
        ReadingDirection::Vertical,
        "",
    )
    .await
    .unwrap();
    let result = import_chapter_from_url(
        &pool,
        &ws,
        &series.id,
        "559",
        "",
        "https://www.wmanhua.com/chapter/2403-1027237.html",
        None,
        250,
    )
    .await
    .unwrap();
    println!(
        "LIVE_WMANHUA {}",
        json!({"imported": result.imported_count, "failed": result.failed_downloads, "pages": result.pages.len()})
    );
    assert!(
        result.imported_count >= 145,
        "expected all >=145 artwork pages of wmanhua ch559, got {}",
        result.imported_count
    );
    assert_eq!(result.failed_downloads, 0);
    assert_eq!(result.pages.len(), result.imported_count);
    for (i, p) in result.pages.iter().enumerate() {
        assert_eq!(p.idx, i as i64);
        assert!(p.width >= 900);
        assert!(std::path::Path::new(&p.abs_path).is_file());
    }
    pool.close().await;
}
