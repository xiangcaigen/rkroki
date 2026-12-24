use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
};
use rkroki::{
    Engine, Format, render, render_as,
    server::{isolated, router},
    worker::Pool,
};
use std::{path::PathBuf, time::Duration};
use tower::ServiceExt;

const CLOUD: &str = include_str!("../examples/cloud.puml");
const SEQUENCE: &str = include_str!("../examples/sequence.puml");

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
fn process(timeout: u64, memory: u32) -> axum::Router {
    isolated(
        1.try_into().unwrap(),
        1024 * 1024,
        Pool::new(
            PathBuf::from(env!("CARGO_BIN_EXE_rkroki")),
            Duration::from_millis(timeout),
            memory,
        ),
    )
}
#[test]
fn cloud_has_real_icons() {
    if skip_without_cloud_archive("cloud_has_real_icons") {
        return;
    }
    let svg = String::from_utf8(render(CLOUD, Format::Svg).unwrap()).unwrap();
    assert_eq!(svg.matches("<image ").count(), 2);
    assert!(svg.contains("Worker") && svg.contains("Web") && !svg.contains("&lt;img"));
    let png = resvg::tiny_skia::Pixmap::decode_png(&render(CLOUD, Format::Png).unwrap()).unwrap();
    assert!(
        png.width() < 512
            && png.pixels().iter().any(|p| p.red() > 200 && p.blue() < 160)
            && png.pixels().iter().any(|p| p.blue() > 160 && p.red() < 140)
    );
}
#[test]
fn c4_and_builtin_icons() {
    let src = "!include <C4/C4_Container>\nPerson(user, \"Customer\")\nSystem(shop, \"Store\")\nRel(user, shop, \"Uses\")";
    let svg = String::from_utf8(render(src, Format::Svg).unwrap()).unwrap();
    for name in ["Customer", "Store", "Uses"] {
        assert!(svg.contains(name));
    }
}
#[test]
fn cjk_and_font_override() {
    let svg = String::from_utf8(
        render(
            "skinparam DefaultFontName Helvetica\nA -> B: 订单",
            Format::Svg,
        )
        .unwrap(),
    )
    .unwrap();
    assert!(svg.contains("Helvetica, PingFang SC") && svg.contains("订单"));
}
#[test]
fn fifteen_engine_format_pairs() {
    for (engine, source, label) in [
        (Engine::Plantuml, SEQUENCE, "订单"),
        (Engine::Plantuml, CLOUD, "Web"),
        (
            Engine::Graphviz,
            include_str!("../examples/pipeline.dot"),
            "Layout",
        ),
        (
            Engine::Mermaid,
            include_str!("../examples/flow.mmd"),
            "Client",
        ),
        (Engine::D2, include_str!("../examples/infra.d2"), "lookup"),
    ] {
        if source == CLOUD && skip_without_cloud_archive("fifteen_engine_format_pairs/cloud") {
            continue;
        }
        for format in [Format::Svg, Format::Png, Format::Pdf] {
            let data = render_as(engine, source, format).unwrap();
            match format {
                Format::Svg => assert!(std::str::from_utf8(&data).unwrap().contains(label)),
                Format::Png => {
                    let img = resvg::tiny_skia::Pixmap::decode_png(&data).unwrap();
                    assert!(
                        img.width() > 60
                            && img.height() > 40
                            && img
                                .pixels()
                                .iter()
                                .any(|p| p.alpha() > 128 && p.red() < 160)
                    );
                }
                Format::Pdf => {
                    assert!(data.starts_with(b"%PDF-") && data.windows(5).any(|w| w == b"%%EOF"))
                }
            }
        }
    }
}
#[tokio::test]
async fn style_precedence_and_cache() {
    let app = router(1.try_into().unwrap(), 1 << 20);
    let input = r##"{"diagram_type":"plantuml","diagram_source":"A -> B: styled","output_format":"svg","diagram_options":{"theme":"cerulean","skinparam":{"BackgroundColor":"#DDEEFF"}}}"##;
    let req = Request::post("/")
        .header(header::CONTENT_TYPE, "application/json")
        .header("Kroki-Diagram-Options-Theme", "bogus")
        .body(Body::from(input))
        .unwrap();
    let response = app.clone().oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let svg = String::from_utf8(
        to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(svg.contains("#DDEEFF"));
    let plain = app
        .oneshot(post("/plantuml/svg", "A -> B: styled"))
        .await
        .unwrap();
    assert_eq!(plain.headers()["x-cache"], "MISS");
}
#[tokio::test]
async fn safe_error_card_and_recovery() {
    let app = process(5000, 512);
    let response = app
        .clone()
        .oneshot(post(
            "/plantuml/svg",
            "@startuml\nA -> B\nbad syntax @@@ <tag> & more\n@enduml",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), 400);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "image/svg+xml");
    let svg = String::from_utf8(
        to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(
        svg.contains("第 3 行") && svg.contains("&lt;tag&gt; &amp;"),
        "{svg}"
    );
    assert_eq!(
        app.oneshot(post("/plantuml/svg", "A -> B"))
            .await
            .unwrap()
            .status(),
        200
    );
}
#[tokio::test]
async fn timeout_kills_worker() {
    if skip_without_cloud_archive("timeout_kills_worker") {
        return;
    }
    let app = process(1, 512);
    assert_eq!(
        app.clone()
            .oneshot(post("/plantuml/svg", CLOUD))
            .await
            .unwrap()
            .status(),
        504
    );
    assert_eq!(
        app.oneshot(Request::get("/health").body(Body::empty()).unwrap())
            .await
            .unwrap()
            .status(),
        200
    );
}
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tokio::test]
async fn memory_threshold_stops_worker() {
    if skip_without_cloud_archive("memory_threshold_stops_worker") {
        return;
    }
    let response = process(5000, 1)
        .oneshot(post("/plantuml/png", CLOUD))
        .await
        .unwrap();
    assert_eq!(response.status(), 413);
}
#[tokio::test]
async fn http_does_not_include_local_files() {
    assert_eq!(
        process(5000, 512)
            .oneshot(post("/plantuml/svg", "!include examples/sequence.puml"))
            .await
            .unwrap()
            .status(),
        400
    );
}
#[tokio::test]
async fn isolated_routes() {
    let app = process(5000, 512);
    for (url, source, mime) in [
        ("/mermaid/svg", "graph TD\nA --> B", "image/svg+xml"),
        ("/graphviz/pdf", "digraph { A -> B }", "application/pdf"),
        ("/d2/png", "A -> B", "image/png"),
        ("/c4plantuml/svg", CLOUD, "image/svg+xml"),
    ] {
        if source == CLOUD && skip_without_cloud_archive("isolated_routes/c4plantuml") {
            continue;
        }
        let response = app.clone().oneshot(post(url, source)).await.unwrap();
        assert_eq!(response.status(), 200, "{url}");
        assert_eq!(response.headers()[header::CONTENT_TYPE], mime);
    }
}

#[test]
fn all_bundled_themes_render_sequence() {
    let mut errors = Vec::new();
    for (name, _) in plantuml_core::tim::themes::THEMES {
        let source = format!("!theme {name}\nAlice -> Bob: ping");
        match render(&source, Format::Svg) {
            Ok(bytes) if String::from_utf8_lossy(&bytes).contains("ping") => (),
            other => errors.push((name, other.err())),
        }
    }
    assert!(errors.is_empty(), "{errors:?}");
}
#[test]
fn local_includes_are_scoped_to_root() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let data = rkroki::render_with_options(
        Engine::Plantuml,
        "!include sequence.puml",
        Format::Svg,
        Some(root.clone()),
        false,
    )
    .unwrap();
    assert!(String::from_utf8_lossy(&data).contains("订单"));
    assert!(
        rkroki::render_with_options(
            Engine::Plantuml,
            "!include ../examples/sequence.puml",
            Format::Svg,
            Some(root.join("../tests").canonicalize().unwrap()),
            false
        )
        .is_err()
    );
}
