use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
};
use rkroki::{MAX_SOURCE, encode, server::router};
use tower::ServiceExt;

fn app() -> Router {
    router(2.try_into().unwrap(), 1 << 20)
}
fn post(source: impl Into<Body>) -> Request<Body> {
    Request::post("/plantuml/svg").body(source.into()).unwrap()
}

#[tokio::test]
async fn raw_json_and_url_share_an_image() {
    let app = app();
    let source = "A -> B: hi";
    let response = app.clone().oneshot(post(source)).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "image/svg+xml");
    assert_eq!(response.headers()["x-cache"], "MISS");
    let etag = response.headers()[header::ETAG].clone();
    let original = to_bytes(response.into_body(), MAX_SOURCE).await.unwrap();
    let req = Request::post("/")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            r#"{"diagram_type":"plantuml","diagram_source":"A -> B: hi","output_format":"svg"}"#,
        ))
        .unwrap();
    let json = app.clone().oneshot(req).await.unwrap();
    assert_eq!(json.headers()["x-cache"], "HIT");
    assert_eq!(
        to_bytes(json.into_body(), MAX_SOURCE).await.unwrap(),
        original
    );
    let url = format!("/plantuml/svg/{}", encode(source).unwrap());
    let get = Request::get(&url)
        .header(header::IF_NONE_MATCH, etag)
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(get).await.unwrap();
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
    assert!(to_bytes(response.into_body(), 0).await.unwrap().is_empty());
    let png = Request::get(url.replace("/svg/", "/png/"))
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(png).await.unwrap();
    assert_eq!(response.headers()["x-cache"], "MISS");
    assert_eq!(response.headers()[header::CONTENT_TYPE], "image/png");
    assert!(
        to_bytes(response.into_body(), MAX_SOURCE)
            .await
            .unwrap()
            .starts_with(b"\x89PNG\r\n\x1a\n")
    );
}

#[tokio::test]
async fn concurrent_requests_only_render_once() {
    let app = app();
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..24 {
        tasks.spawn(
            app.clone()
                .oneshot(post(include_str!("../examples/class.puml"))),
        );
    }
    let mut misses = 0;
    while let Some(result) = tasks.join_next().await {
        let response = result.unwrap().unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        misses += usize::from(response.headers()["x-cache"] == "MISS");
    }
    assert_eq!(misses, 1);
}

#[tokio::test]
async fn errors_and_limits() {
    let app = app();
    for req in [
        post("  "),
        Request::get("/plantuml/svg/invalid")
            .body(Body::empty())
            .unwrap(),
        Request::post("/plantuml/gif")
            .body(Body::from("A -> B"))
            .unwrap(),
    ] {
        assert_eq!(
            app.clone().oneshot(req).await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        app.oneshot(post("a".repeat(MAX_SOURCE + 1)))
            .await
            .unwrap()
            .status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
}

#[tokio::test]
async fn scoped_json_accept_and_decoding() {
    let app = app();
    let req = Request::post("/plantuml/svg")
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .body(Body::from(r#"{"diagram_source":"A -> B: ok"}"#))
        .unwrap();
    let svg = app.clone().oneshot(req).await.unwrap();
    assert_eq!(svg.status(), StatusCode::OK);
    assert_eq!(svg.headers()[header::CONTENT_TYPE], "image/svg+xml");
    let req = Request::post("/plantuml")
        .header(header::ACCEPT, "image/png")
        .body(Body::from("A -> B: ok"))
        .unwrap();
    let png = app.clone().oneshot(req).await.unwrap();
    assert_eq!(png.headers()[header::CONTENT_TYPE], "image/png");
    let source = "exact\n源码\n";
    let req = Request::get(format!("/plantuml/source/{}", encode(source).unwrap()))
        .body(Body::empty())
        .unwrap();
    let result = app.oneshot(req).await.unwrap();
    assert_eq!(
        to_bytes(result.into_body(), MAX_SOURCE).await.unwrap(),
        source
    );
}
