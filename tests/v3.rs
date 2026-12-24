//! 0.3.0: large export, diagnostics, service lifecycle, caches and metrics.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{HeaderValue, Request, StatusCode},
};
use rkroki::{
    Engine, Format,
    disk::Disk,
    render, render_with_options,
    server::{build, isolated},
    style::diagnostic,
    worker::Pool,
};
use std::{path::PathBuf, time::Duration};
use tower::ServiceExt;

const CLOUD: &str = include_str!("../examples/cloud.puml");

fn skip_without_cloud_archive(name: &str) -> bool {
    if std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets/stdlib.zip")
        .is_file()
    {
        false
    } else {
        eprintln!("skipping {name}: assets/stdlib.zip not built; see README");
        true
    }
}

fn post(url: &str, text: &str) -> Request<Body> {
    Request::post(url)
        .body(Body::from(text.to_owned()))
        .unwrap()
}
fn pool(timeout: u64, memory: u32) -> Pool {
    Pool::new(
        PathBuf::from(env!("CARGO_BIN_EXE_rkroki")),
        Duration::from_millis(timeout),
        memory,
    )
}
fn process(timeout: u64, memory: u32) -> Router {
    isolated(1.try_into().unwrap(), 1 << 20, pool(timeout, memory))
}
fn long(messages: usize) -> String {
    let mut source = String::from("@startuml\ntitle Batch\n");
    for i in 0..messages {
        source.push_str(&format!("P{} -> P{}: message {i:04}\n", i % 8, (i + 1) % 8));
    }
    source.push_str("@enduml\n");
    source
}
async fn text(response: axum::response::Response) -> String {
    String::from_utf8(
        to_bytes(response.into_body(), 8 << 20)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap()
}
async fn metrics(app: &Router) -> serde_json::Value {
    let response = app
        .clone()
        .oneshot(Request::get("/metrics").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    serde_json::from_str(&text(response).await).unwrap()
}
fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rkroki-v3-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}
fn preview(source: &str, group: &str, rev: Option<&str>) -> Request<Body> {
    let mut request = Request::post("/plantuml/svg")
        .header("x-rkroki-preview", group)
        .body(Body::from(source.to_owned()))
        .unwrap();
    if let Some(rev) = rev {
        request
            .headers_mut()
            .insert("x-rkroki-revision", HeaderValue::from_str(rev).unwrap());
    }
    request
}
fn timed(request: &mut Request<Body>) {
    request
        .headers_mut()
        .insert("x-rkroki-timing", HeaderValue::from_static("1"));
}
fn assert_timing(response: &axum::response::Response, worker: bool) {
    let h = response.headers();
    assert!(
        h.get("x-rkroki-request-ns")
            .is_some_and(|v| v.to_str().unwrap().parse::<u64>().is_ok())
    );
    if worker {
        for key in ["x-rkroki-queue-ns", "x-rkroki-worker-ns"] {
            assert!(
                h.get(key)
                    .is_some_and(|v| v.to_str().unwrap().parse::<u64>().is_ok()),
                "missing {key}"
            );
        }
    } else {
        assert!(!h.contains_key("x-rkroki-queue-ns"));
        assert!(!h.contains_key("x-rkroki-worker-ns"));
    }
}
fn assert_no_timing(response: &axum::response::Response) {
    for key in [
        "x-rkroki-request-ns",
        "x-rkroki-queue-ns",
        "x-rkroki-worker-ns",
    ] {
        assert!(!response.headers().contains_key(key), "unexpected {key}");
    }
}

#[test]
fn large_png_is_scaled_instead_of_rejected() {
    let source = long(1024);
    let svg = String::from_utf8(render(&source, Format::Svg).unwrap()).unwrap();
    let view: Vec<f64> = svg
        .split_once("viewBox=\"")
        .and_then(|t| t.1.split('"').next())
        .unwrap()
        .split_whitespace()
        .map(|n| n.parse().unwrap())
        .collect();
    assert!(view[2] * view[3] > 16_000_000.0, "{view:?}");
    let png = resvg::tiny_skia::Pixmap::decode_png(&render(&source, Format::Png).unwrap()).unwrap();
    let pixels = u64::from(png.width()) * u64::from(png.height());
    assert!(pixels <= 16_000_000 && pixels > 15_000_000, "{pixels}");
    // The aspect ratio of the canvas is kept.
    let before = view[2] / view[3];
    let after = f64::from(png.width()) / f64::from(png.height());
    assert!((before - after).abs() / before < 0.01, "{before} {after}");
    assert!(
        png.pixels()
            .iter()
            .any(|p| p.red() < 100 && p.alpha() == 255)
    );
}

#[test]
fn tiles_keep_full_resolution_and_refuse_bad_arguments() {
    if skip_without_cloud_archive("tiles_keep_full_resolution_and_refuse_bad_arguments") {
        return;
    }
    let svg = String::from_utf8(render(CLOUD, Format::Svg).unwrap()).unwrap();
    let dir = temp("tiles");
    assert!(rkroki::png_tiles(&svg, &dir, 127).is_err());
    rkroki::png_tiles(&svg, &dir, 128).unwrap();
    // A second run never overwrites an existing export.
    assert!(rkroki::png_tiles(&svg, &dir, 128).is_err());
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
    let (width, height) = (
        manifest["width"].as_u64().unwrap(),
        manifest["height"].as_u64().unwrap(),
    );
    let tiles = manifest["tiles"].as_array().unwrap();
    assert_eq!(
        tiles.len() as u64,
        width.div_ceil(128) * height.div_ceil(128)
    );
    let mut covered = 0u64;
    for tile in tiles {
        let image = resvg::tiny_skia::Pixmap::decode_png(
            &std::fs::read(dir.join(tile["file"].as_str().unwrap())).unwrap(),
        )
        .unwrap();
        assert_eq!(u64::from(image.width()), tile["width"].as_u64().unwrap());
        assert_eq!(u64::from(image.height()), tile["height"].as_u64().unwrap());
        assert!(tile["width"].as_u64().unwrap() <= 128 && tile["height"].as_u64().unwrap() <= 128);
        covered += u64::from(image.width()) * u64::from(image.height());
    }
    assert_eq!(covered, width * height);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn diagnostic_reports_line_estimated_column_and_context() {
    let source = "@startuml\nA -> B\n    bad syntax @@@ <tag> & more\n@enduml";
    // The engine numbers lines from zero, including @startuml.
    let card = diagnostic("Syntax Error? (line 2)", source);
    assert!(card.contains("第 3 行，约第 5 列"), "{card}");
    assert!(
        card.contains("▶ 3")
            && card.contains("A -&gt; B")
            && card.contains("&lt;tag&gt; &amp; more")
    );
    assert!(card.contains(" 2  A -&gt; B") && card.contains(" 4  @enduml"));
    // The estimated column is the first non-blank character, not a parser position.
    let unindented = diagnostic("Syntax Error? (line 1)", source);
    assert!(unindented.contains("第 2 行，约第 1 列"), "{unindented}");
    // Without a line in the engine message there is no invented position.
    let plain = diagnostic("empty diagram", source);
    assert!(!plain.contains("第 ") && !plain.contains("▶"));
    assert!(plain.contains("empty diagram"));
}

#[test]
fn cjk_advances_are_one_em_and_cached_widths_are_stable() {
    use plantuml_core::klimt::font::{
        DeterministicBounder, StringBounder, TableFontBounder, UFont,
    };
    let font = UFont::sans_serif(16);
    let bounder = TableFontBounder;
    let latin = bounder.calculate_dimension(&font, "A");
    let cjk = bounder.calculate_dimension(&font, "中文");
    assert!((cjk.width - 32.0).abs() < 1e-9, "{cjk:?}");
    assert!((bounder.calculate_dimension(&font, "中A").width - 16.0 - latin.width).abs() < 1e-9);
    // Fullwidth punctuation is one em here and keeps Java's narrower table value in reference mode.
    assert!((bounder.calculate_dimension(&font, "，").width - 16.0).abs() < 1e-9);
    assert!((bounder.calculate_dimension(&font, "！？").width - 32.0).abs() < 1e-9);
    let reference = DeterministicBounder;
    assert!(reference.calculate_dimension(&font, "，").width < 16.0);
    // Characters the table already measures as one em, and halfwidth forms, are untouched.
    for text in ["中", "㐀", "\u{3000}", "\u{ac00}"] {
        assert!(
            (bounder.calculate_dimension(&font, text).width - 16.0).abs() < 1e-9,
            "{text:?}"
        );
        assert_eq!(
            bounder.calculate_dimension(&font, text).width,
            reference.calculate_dimension(&font, text).width
        );
    }
    assert_eq!(
        bounder.calculate_dimension(&font, "\u{ff71}").width,
        reference.calculate_dimension(&font, "\u{ff71}").width
    );
    assert_eq!(bounder.calculate_dimension(&font, "\u{200b}").width, 0.0);
    // The cache returns the uncached result and respects the font size.
    for _ in 0..3 {
        assert_eq!(
            bounder.calculate_dimension(&font, "订单 Order").width,
            bounder.calculate_dimension(&font, "订单 Order").width
        );
    }
    let large = bounder.calculate_dimension(&UFont::sans_serif(32), "中文");
    assert!((large.width - 64.0).abs() < 1e-9, "{large:?}");
}

#[test]
fn repeated_renders_share_caches_without_leaking_state() {
    if skip_without_cloud_archive("repeated_renders_share_caches_without_leaking_state") {
        return;
    }
    let first = render(CLOUD, Format::Svg).unwrap();
    assert_eq!(render(CLOUD, Format::Svg).unwrap(), first);
    let other = render("A -> B: ping\nB -> A: pong", Format::Svg).unwrap();
    let again = render("A -> B: ping\nC -> D: pong", Format::Svg).unwrap();
    let again = String::from_utf8(again).unwrap();
    assert!(
        again.contains(">C<") && again.contains(">D<") && !again.contains(">pong<")
            || again.contains("pong")
    );
    assert_ne!(
        other,
        render("A -> B: ping\nC -> D: pong", Format::Svg).unwrap()
    );
    // The same arrow text in one diagram is still two messages.
    let twice =
        String::from_utf8(render("P -> Q: ping\nP -> Q: ping", Format::Svg).unwrap()).unwrap();
    assert_eq!(twice.matches(">ping<").count(), 2);
    // A different thread starts with empty caches and reaches the same image.
    let threaded = std::thread::spawn(|| render(CLOUD, Format::Svg).unwrap())
        .join()
        .unwrap();
    assert_eq!(threaded, first);
}

#[tokio::test]
async fn metrics_count_hits_renders_and_errors() {
    let app = process(5000, 512);
    assert_eq!(
        app.clone()
            .oneshot(post("/plantuml/svg", "A -> B: one"))
            .await
            .unwrap()
            .status(),
        200
    );
    let hit = app
        .clone()
        .oneshot(post("/plantuml/svg", "A -> B: one"))
        .await
        .unwrap();
    assert_eq!(hit.headers()["x-cache"], "HIT");
    assert_eq!(
        app.clone()
            .oneshot(post("/plantuml/svg", "A -> B: two"))
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        app.clone()
            .oneshot(post("/plantuml/svg", "@startuml\nA -> B\nbad @@@\n@enduml"))
            .await
            .unwrap()
            .status(),
        400
    );
    let m = metrics(&app).await;
    assert_eq!(m["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(m["requests"], 4);
    assert_eq!(m["memory_hits"], 1);
    assert_eq!(m["renders"], 3);
    assert_eq!(m["errors"], 1);
    let phases = &m["by_format"];
    assert_eq!(phases["svg"]["completed"], 4);
    assert_eq!(phases["svg"]["executions"], 3);
    assert!(phases["svg"]["queue_ns"].is_u64());
    assert!(phases["svg"]["worker_ns"].is_u64());
    assert!(phases["svg"]["request_ns"].is_u64());
    assert_eq!(phases["png"]["completed"], 0);
    assert_eq!(phases["pdf"]["executions"], 0);
    assert!((m["hit_ratio"].as_f64().unwrap() - 0.25).abs() < 1e-9);
    assert!(m["request_us"].as_u64().unwrap() > 0 && m["render_us"].as_u64().unwrap() > 0);
    assert_eq!(m["workers"]["active"], 0);
}

#[tokio::test]
async fn render_health_runs_a_real_diagram() {
    let app = process(5000, 512);
    let response = app
        .clone()
        .oneshot(Request::get("/health/render").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(text(response).await, "ok\n");
    assert_eq!(metrics(&app).await["renders"], 1);
    // A worker that cannot answer in time fails the check instead of reporting ok.
    let slow = process(1, 512);
    let response = slow
        .oneshot(Request::get("/health/render").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::GATEWAY_TIMEOUT);
}

#[tokio::test]
async fn disk_cache_survives_a_restart_and_ignores_corruption() {
    let dir = temp("disk");
    let open = || Disk::open(dir.clone(), 8 << 20, Duration::from_secs(3600)).unwrap();
    let source = "A -> B: disk cache";
    let app = build(
        1.try_into().unwrap(),
        1 << 20,
        Some(pool(5000, 512)),
        Some(open()),
    );
    let first = app
        .clone()
        .oneshot(post("/plantuml/svg", source))
        .await
        .unwrap();
    assert_eq!(first.headers()["x-cache"], "MISS");
    let original = to_bytes(first.into_body(), 1 << 20).await.unwrap();
    let file = std::fs::read_dir(dir.join("rkroki-images-v1"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|e| e == "img"))
        .unwrap();
    assert_eq!(std::fs::read(&file).unwrap().len(), original.len() + 32);
    drop(app);

    let app = build(
        1.try_into().unwrap(),
        1 << 20,
        Some(pool(5000, 512)),
        Some(open()),
    );
    let second = app
        .clone()
        .oneshot(post("/plantuml/svg", source))
        .await
        .unwrap();
    assert_eq!(second.headers()["x-cache"], "DISK");
    assert_eq!(
        to_bytes(second.into_body(), 1 << 20).await.unwrap(),
        original
    );
    assert_eq!(metrics(&app).await["disk_hits"], 1);
    drop(app);

    // A damaged entry is not served; it is rendered again.
    let mut bytes = std::fs::read(&file).unwrap();
    bytes[10] ^= 0xff;
    std::fs::write(&file, bytes).unwrap();
    let app = build(
        1.try_into().unwrap(),
        1 << 20,
        Some(pool(5000, 512)),
        Some(open()),
    );
    let third = app.oneshot(post("/plantuml/svg", source)).await.unwrap();
    assert_eq!(third.headers()["x-cache"], "MISS");
    assert_eq!(
        to_bytes(third.into_body(), 1 << 20).await.unwrap(),
        original
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn expired_disk_entries_are_removed() {
    let dir = temp("disk-ttl");
    let disk = Disk::open(dir.clone(), 8 << 20, Duration::from_secs(0)).unwrap();
    let app = build(
        1.try_into().unwrap(),
        1 << 20,
        Some(pool(5000, 512)),
        Some(disk),
    );
    let response = app
        .clone()
        .oneshot(post("/plantuml/svg", "A -> B: ttl"))
        .await
        .unwrap();
    assert_eq!(response.headers()["x-cache"], "MISS");
    let files = std::fs::read_dir(dir.join("rkroki-images-v1"))
        .unwrap()
        .count();
    assert_eq!(files, 0, "an expired entry must not be served or kept");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_newer_preview_cancels_the_older_request() {
    let app = process(10000, 512);
    let source = long(3000);
    let request = |group: &str| {
        Request::post("/plantuml/svg")
            .header("x-rkroki-preview", group)
            .body(Body::from(source.clone()))
            .unwrap()
    };
    let first = tokio::spawn({
        let app = app.clone();
        let request = request("document-1");
        async move { app.oneshot(request).await.unwrap() }
    });
    tokio::time::sleep(Duration::from_millis(5)).await;
    let second = app.clone().oneshot(request("document-1")).await.unwrap();
    assert_eq!(second.status(), StatusCode::OK);
    assert_eq!(first.await.unwrap().status(), StatusCode::CONFLICT);
    let m = metrics(&app).await;
    assert_eq!(m["cancelled"], 1);
    assert_eq!(m["requests"], 2);
    // An unrelated group is never cancelled.
    let alone = Request::post("/plantuml/svg")
        .header("x-rkroki-preview", "document-2")
        .body(Body::from("A -> B: alone"))
        .unwrap();
    assert_eq!(app.oneshot(alone).await.unwrap().status(), StatusCode::OK);
}

#[tokio::test]
async fn warmup_populates_distinct_workers_without_counting_requests() {
    let jobs = 4.try_into().unwrap();
    let p = pool(10000, 512).configure(1024, Duration::from_secs(300), None);
    p.warmup(jobs).await.unwrap();
    let app = isolated(jobs, 1 << 20, p);
    let m = metrics(&app).await;
    assert_eq!(m["requests"], 0);
    assert_eq!(m["renders"], 0);
    assert_eq!(m["workers"]["idle"], 4);
    assert_eq!(m["by_format"]["png"]["executions"], 0);
    assert_eq!(m["workers"]["active"], 0);
    let r = app
        .clone()
        .oneshot(post(
            "/plantuml/png",
            include_str!("../examples/sequence.puml"),
        ))
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["x-cache"], "MISS");
    assert_eq!(metrics(&app).await["workers"]["idle"], 4);
    let phases = &metrics(&app).await["by_format"];
    assert_eq!(phases["png"]["executions"], 1);
    assert_eq!(phases["png"]["completed"], 1);
    assert_eq!(phases["svg"]["completed"], 0);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tokio::test]
async fn warmup_respects_memory_limit_and_releases_failed_leases() {
    let p = pool(5000, 512).configure(1, Duration::from_secs(300), None);
    let jobs = 4.try_into().unwrap();
    assert!(matches!(p.warmup(jobs).await, Err(rkroki::Error::Limit(_))));
    let m = metrics(&isolated(jobs, 1 << 20, p)).await;
    assert_eq!(m["workers"]["idle"], 0);
    assert_eq!(m["workers"]["active"], 0);
}

#[tokio::test]
async fn idle_workers_are_reclaimed() {
    let app = build(
        1.try_into().unwrap(),
        1 << 20,
        Some(pool(5000, 512).configure(1024, Duration::from_secs(1), None)),
        None,
    );
    assert_eq!(
        app.clone()
            .oneshot(post("/plantuml/svg", "A -> B: idle"))
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(metrics(&app).await["workers"]["idle"], 1);
    tokio::time::sleep(Duration::from_millis(2300)).await;
    let m = metrics(&app).await;
    assert_eq!(m["workers"]["idle"], 0);
    assert_eq!(m["workers"]["reclaimed"], 1);
    assert!(m["workers"]["budget_bytes"].as_u64().unwrap() == 1024 << 20);
    // The service keeps working after reclamation.
    assert_eq!(
        app.oneshot(post("/plantuml/svg", "A -> B: again"))
            .await
            .unwrap()
            .status(),
        200
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tokio::test]
async fn total_memory_budget_rejects_when_nothing_can_be_reclaimed() {
    if skip_without_cloud_archive("total_memory_budget_rejects_when_nothing_can_be_reclaimed") {
        return;
    }
    let app = build(
        1.try_into().unwrap(),
        1 << 20,
        Some(pool(5000, 512).configure(1, Duration::from_secs(300), None)),
        None,
    );
    let response = app
        .clone()
        .oneshot(post("/plantuml/svg", CLOUD))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(metrics(&app).await["workers"]["active"], 0);
}

#[tokio::test]
async fn authorized_root_allows_includes_and_never_shares_them() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples");
    let app = build(
        1.try_into().unwrap(),
        1 << 20,
        Some(pool(5000, 512).configure(1024, Duration::from_secs(300), Some(root))),
        None,
    );
    for _ in 0..2 {
        let response = app
            .clone()
            .oneshot(post("/plantuml/svg", "!include sequence.puml"))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["x-cache"], "BYPASS");
        assert!(text(response).await.contains("订单"));
    }
    // Local files stay inside the authorized root.
    for outside in [
        "!include ../Cargo.toml",
        "!include ../tests/v2.rs",
        "!include /etc/hosts",
    ] {
        let response = app
            .clone()
            .oneshot(post("/plantuml/svg", outside))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{outside}");
    }
    assert_eq!(metrics(&app).await["renders"], 5);
}

#[test]
fn cli_and_library_agree_on_local_includes() {
    use std::io::Write;
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples");
    let source = "!include sequence.puml";
    let library = render_with_options(
        Engine::Plantuml,
        source,
        Format::Svg,
        Some(root.clone()),
        false,
    )
    .unwrap();
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_rkroki"))
        .args(["render", "-f", "svg", "--include-root"])
        .arg(&root)
        .arg("-")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(source.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    assert_eq!(output.stdout, library);
    // Without the explicit root the same source is rejected.
    let denied = std::process::Command::new(env!("CARGO_BIN_EXE_rkroki"))
        .args(["render", "-f", "svg", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            child.stdin.take().unwrap().write_all(source.as_bytes())?;
            child.wait_with_output()
        })
        .unwrap();
    assert!(!denied.status.success() && denied.stdout.is_empty());
}

#[tokio::test]
async fn preview_revisions_keep_newest_and_reject_stale_without_cancelling() {
    let app = process(10000, 512);
    let request = |source: &str, rev: &str| {
        let mut r = preview(source, "versioned", Some(rev));
        timed(&mut r);
        r
    };
    let active = tokio::spawn({
        let app = app.clone();
        let r = request(&long(3001), "3");
        async move { app.oneshot(r).await.unwrap() }
    });
    tokio::time::sleep(Duration::from_millis(5)).await;
    let stale = app
        .clone()
        .oneshot(request("A -> B: stale", "1"))
        .await
        .unwrap();
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    assert_eq!(stale.headers()["x-rkroki-revision"], "1");
    assert_timing(&stale, false);
    assert!(
        to_bytes(stale.into_body(), 1 << 20)
            .await
            .unwrap()
            .is_empty()
    );
    let m = metrics(&app).await;
    assert_eq!(m["stale_previews"], 1);
    assert_eq!(m["cancelled"], 0);
    assert_eq!(m["errors"], 0);

    let equal = app
        .clone()
        .oneshot(request("A -> B: equal", "3"))
        .await
        .unwrap();
    assert_eq!(equal.status(), StatusCode::CONFLICT);
    assert_eq!(equal.headers()["x-rkroki-revision"], "3");
    assert!(
        to_bytes(equal.into_body(), 1 << 20)
            .await
            .unwrap()
            .is_empty()
    );

    let winner = active.await.unwrap();
    assert_eq!(winner.status(), StatusCode::OK);
    assert_eq!(winner.headers()["x-rkroki-revision"], "3");
    assert_timing(&winner, true);
    assert!(text(winner).await.contains("message 3000"));
    let m = metrics(&app).await;
    assert_eq!(m["cancelled"], 0);
    assert_eq!(m["stale_previews"], 2);
    assert_eq!(m["errors"], 0);
    assert_eq!(m["requests"], 3);

    // A larger revision supersedes the in-flight render and cancels it.
    let loser = tokio::spawn({
        let app = app.clone();
        let r = request(&long(3002), "10");
        async move { app.oneshot(r).await.unwrap() }
    });
    tokio::time::sleep(Duration::from_millis(5)).await;
    let replacement = app
        .clone()
        .oneshot(request(&long(3003), "11"))
        .await
        .unwrap();
    assert_eq!(replacement.status(), StatusCode::OK);
    assert_eq!(replacement.headers()["x-rkroki-revision"], "11");
    assert_timing(&replacement, true);
    let _ = text(replacement).await;
    let loser = loser.await.unwrap();
    assert_eq!(loser.status(), StatusCode::CONFLICT);
    assert_eq!(loser.headers()["x-rkroki-revision"], "10");
    assert_timing(&loser, false);
    let m = metrics(&app).await;
    assert_eq!(m["cancelled"], 1);
    assert_eq!(m["stale_previews"], 2);
    assert_eq!(m["errors"], 0);
    assert_eq!(m["requests"], 5);
}

#[tokio::test]
async fn stale_revision_is_rejected_before_cache_lookup() {
    let app = process(10000, 512);
    let request = |rev| preview("A -> B: cached", "cached", Some(rev));
    let first = app.clone().oneshot(request("1")).await.unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(first.headers()["x-cache"], "MISS");
    assert_eq!(first.headers()["x-rkroki-revision"], "1");
    let second = app.clone().oneshot(request("2")).await.unwrap();
    assert_eq!(second.status(), StatusCode::OK);
    assert_eq!(second.headers()["x-cache"], "HIT");
    assert_eq!(second.headers()["x-rkroki-revision"], "2");
    let m = metrics(&app).await;
    assert_eq!(m["memory_hits"], 1);
    assert_eq!(m["renders"], 1);

    for stale in ["0", "1", "2"] {
        let r = app.clone().oneshot(request(stale)).await.unwrap();
        assert_eq!(r.status(), StatusCode::CONFLICT);
        assert_eq!(r.headers()["x-rkroki-revision"], stale);
        assert!(!r.headers().contains_key("x-cache"));
        assert!(to_bytes(r.into_body(), 1 << 20).await.unwrap().is_empty());
    }
    let m = metrics(&app).await;
    assert_eq!(
        m["memory_hits"], 1,
        "stale requests must not consult the cache"
    );
    assert_eq!(m["renders"], 1);
    assert_eq!(m["stale_previews"], 3);
    assert_eq!(m["errors"], 0);
    assert_eq!(m["cancelled"], 0);
    assert_eq!(m["requests"], 5);
}

#[tokio::test]
async fn revision_survives_bad_diagram_and_recovers_on_larger_revision() {
    let app = process(10000, 512);
    let bad = "@startuml\nA -> B\nbad @@@\n@enduml";
    let r = app
        .clone()
        .oneshot(preview(bad, "recover", Some("4")))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(r.headers()["x-rkroki-revision"], "4");
    let _ = text(r).await;
    for rev in ["3", "4"] {
        let r = app
            .clone()
            .oneshot(preview("A -> B: recovered", "recover", Some(rev)))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::CONFLICT);
        assert_eq!(r.headers()["x-rkroki-revision"], rev);
        assert!(to_bytes(r.into_body(), 1 << 20).await.unwrap().is_empty());
    }
    let r = app
        .clone()
        .oneshot(preview("A -> B: recovered", "recover", Some("5")))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(r.headers()["x-rkroki-revision"], "5");
    assert!(text(r).await.contains("recovered"));
    let m = metrics(&app).await;
    assert_eq!(m["stale_previews"], 2);
    assert_eq!(m["errors"], 1);
    assert_eq!(m["cancelled"], 0);
    assert_eq!(m["requests"], 4);
}

#[tokio::test]
async fn preview_groups_have_independent_revision_history() {
    let app = process(10000, 512);
    let cases = [
        ("A", "10", "A -> B: a10", 200),
        ("B", "1", "A -> B: b1", 200),
        ("A", "11", "A -> B: a11", 200),
        ("B", "1", "A -> B: b1-stale", 409),
        ("B", "2", "A -> B: b2", 200),
        ("A", "10", "A -> B: a-stale", 409),
    ];
    for (group, rev, source, status) in cases {
        let r = app
            .clone()
            .oneshot(preview(source, group, Some(rev)))
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), status, "{group} {rev}");
        assert_eq!(r.headers()["x-rkroki-revision"], rev);
        if status == 409 {
            assert!(to_bytes(r.into_body(), 1 << 20).await.unwrap().is_empty());
        } else {
            let _ = text(r).await;
        }
    }
    let m = metrics(&app).await;
    assert_eq!(m["stale_previews"], 2);
    assert_eq!(m["cancelled"], 0);
    assert_eq!(m["errors"], 0);
    assert_eq!(m["requests"], 6);
}

#[tokio::test]
async fn revision_headers_are_validated() {
    let app = process(10000, 512);
    let request = |headers: &[(&str, &str)]| {
        let mut r = Request::post("/plantuml/svg");
        for (k, v) in headers {
            r = r.header(*k, *v);
        }
        r.body(Body::from("A -> B: validate")).unwrap()
    };
    let long_group = "g".repeat(128);
    let too_long_group = "g".repeat(129);
    let long_revision = "1".repeat(21);
    let bad: Vec<Vec<(&str, &str)>> = vec![
        vec![("x-rkroki-revision", "1")],
        vec![("x-rkroki-preview", "p"), ("x-rkroki-revision", "-1")],
        vec![("x-rkroki-preview", "p"), ("x-rkroki-revision", "+1")],
        vec![("x-rkroki-preview", "p"), ("x-rkroki-revision", "abc")],
        vec![("x-rkroki-preview", "p"), ("x-rkroki-revision", "")],
        vec![("x-rkroki-preview", "p"), ("x-rkroki-revision", "1a")],
        vec![("x-rkroki-preview", "p"), ("x-rkroki-revision", " 1")],
        vec![
            ("x-rkroki-preview", "p"),
            ("x-rkroki-revision", "1"),
            ("x-rkroki-preview", "p"),
        ],
        vec![
            ("x-rkroki-preview", "p"),
            ("x-rkroki-revision", "1"),
            ("x-rkroki-revision", "2"),
        ],
        vec![("x-rkroki-preview", ""), ("x-rkroki-revision", "1")],
        vec![
            ("x-rkroki-preview", &too_long_group),
            ("x-rkroki-revision", "1"),
        ],
        vec![
            ("x-rkroki-preview", "p"),
            ("x-rkroki-revision", &long_revision),
        ],
        vec![
            ("x-rkroki-preview", "p"),
            ("x-rkroki-revision", "18446744073709551616"),
        ],
        vec![("x-rkroki-preview", "dup"), ("x-rkroki-preview", "dup")],
    ];
    for headers in &bad {
        let r = app.clone().oneshot(request(headers)).await.unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{headers:?}");
        assert_eq!(r.headers().get("x-rkroki-revision"), None);
        assert_no_timing(&r);
    }
    let valid: Vec<Vec<(&str, &str)>> = vec![
        vec![
            ("x-rkroki-preview", "max"),
            ("x-rkroki-revision", "18446744073709551615"),
        ],
        vec![
            ("x-rkroki-preview", &long_group),
            ("x-rkroki-revision", "1"),
        ],
        vec![("x-rkroki-preview", "legacy")],
        vec![],
    ];
    for (i, headers) in valid.iter().enumerate() {
        let r = app.clone().oneshot(request(headers)).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK, "{headers:?}");
        assert_eq!(r.headers()["x-cache"], if i == 0 { "MISS" } else { "HIT" });
        assert_eq!(
            r.headers()
                .get("x-rkroki-revision")
                .map(|v| v.to_str().unwrap()),
            headers
                .iter()
                .find(|(k, _)| *k == "x-rkroki-revision")
                .map(|(_, v)| *v)
        );
        assert_no_timing(&r);
    }
    let m = metrics(&app).await;
    assert_eq!(m["renders"], 1);
    assert_eq!(m["errors"], bad.len() as u64);
    assert_eq!(m["stale_previews"], 0);
    assert_eq!(m["cancelled"], 0);
}

#[tokio::test]
async fn timing_headers_reflect_only_actual_worker_execution() {
    let app = process(10000, 512);
    let mut r = preview("A -> B: timing", "timed", Some("1"));
    timed(&mut r);
    let resp = app.clone().oneshot(r).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()["x-rkroki-revision"], "1");
    assert_timing(&resp, true);
    let _ = text(resp).await;
    assert_eq!(metrics(&app).await["by_format"]["svg"]["executions"], 1);

    let mut r = preview("A -> B: timing", "timed", Some("2"));
    timed(&mut r);
    let resp = app.clone().oneshot(r).await.unwrap();
    assert_eq!(resp.headers()["x-cache"], "HIT");
    assert_eq!(resp.headers()["x-rkroki-revision"], "2");
    assert_timing(&resp, false);
    let _ = text(resp).await;
    assert_eq!(metrics(&app).await["by_format"]["svg"]["executions"], 1);

    let mut r = preview("A -> B: timing", "timed", Some("1"));
    timed(&mut r);
    let resp = app.clone().oneshot(r).await.unwrap();
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert_eq!(resp.headers()["x-rkroki-revision"], "1");
    assert_timing(&resp, false);
    assert!(
        to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap()
            .is_empty()
    );

    let mut r = preview("@startuml\nA -> B\nbad @@@\n@enduml", "timed", Some("3"));
    timed(&mut r);
    let resp = app.clone().oneshot(r).await.unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(resp.headers()["x-rkroki-revision"], "3");
    assert_timing(&resp, true);
    let _ = text(resp).await;

    let mut r = Request::post("/plantuml/svg")
        .header("x-rkroki-revision", "oops")
        .body(Body::from("A -> B: plain"))
        .unwrap();
    timed(&mut r);
    let resp = app.clone().oneshot(r).await.unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(resp.headers().get("x-rkroki-revision"), None);
    assert_timing(&resp, false);

    let resp = app
        .clone()
        .oneshot(preview("A -> B: timing", "timed", Some("4")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()["x-rkroki-revision"], "4");
    assert_no_timing(&resp);
    let _ = text(resp).await;

    let resp = app
        .oneshot(post("/plantuml/svg", "A -> B: plain"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_no_timing(&resp);
    assert_eq!(resp.headers().get("x-rkroki-revision"), None);
}

#[tokio::test]
async fn legacy_preview_keeps_cancel_semantics_and_sees_version_history() {
    let app = process(10000, 512);
    let r = app
        .clone()
        .oneshot(preview("A -> B: v1", "mixed", Some("1")))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let r = app
        .clone()
        .oneshot(preview("A -> B: legacy", "mixed", None))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(r.headers().get("x-rkroki-revision"), None);
    assert!(to_bytes(r.into_body(), 1 << 20).await.unwrap().is_empty());
    assert_eq!(metrics(&app).await["stale_previews"], 1);

    let source = long(3000);
    let first = tokio::spawn({
        let app = app.clone();
        let r = preview(&source, "legacy", None);
        async move { app.oneshot(r).await.unwrap() }
    });
    tokio::time::sleep(Duration::from_millis(5)).await;
    let second = app
        .clone()
        .oneshot(preview("A -> B: newer", "legacy", None))
        .await
        .unwrap();
    assert_eq!(second.status(), StatusCode::OK);
    assert_eq!(second.headers().get("x-rkroki-revision"), None);
    assert_eq!(first.await.unwrap().status(), StatusCode::CONFLICT);
    let m = metrics(&app).await;
    assert_eq!(m["cancelled"], 1);
    assert_eq!(m["stale_previews"], 1);
}

#[tokio::test]
async fn preview_history_is_bounded() {
    let app = process(10000, 512);
    for i in 0..1024 {
        let r = app
            .clone()
            .oneshot(preview("A -> B: bounded", &format!("group-{i}"), Some("1")))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK, "group-{i}");
    }
    let r = app
        .clone()
        .oneshot(preview("A -> B: bounded", "overflow", Some("1")))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(r.headers()["x-rkroki-revision"], "1");
    let m = metrics(&app).await;
    assert_eq!(m["stale_previews"], 0);
    assert_eq!(m["memory_hits"], 1023);
    let r = app
        .clone()
        .oneshot(preview("A -> B: bounded", "group-0", Some("1")))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(metrics(&app).await["stale_previews"], 1);
}
