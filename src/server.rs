use crate::disk::Disk;
use crate::{
    Engine, Error, Format, MAX_SOURCE, decode, render_as,
    style::{Style, diagnostic},
    worker::Pool,
};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use moka::future::Cache;
use serde::Deserialize;
use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::Instant,
};
use std::{num::NonZeroUsize, sync::Arc, time::Duration};
use tokio::sync::{Semaphore, oneshot};
#[derive(Default)]
struct FormatStats {
    completed: AtomicU64,
    request_ns: AtomicU64,
    executions: AtomicU64,
    queue_ns: AtomicU64,
    worker_ns: AtomicU64,
}

impl FormatStats {
    fn snapshot(&self) -> serde_json::Value {
        serde_json::json!({
            "completed": self.completed.load(Relaxed),
            "request_ns": self.request_ns.load(Relaxed),
            "executions": self.executions.load(Relaxed),
            "queue_ns": self.queue_ns.load(Relaxed),
            "worker_ns": self.worker_ns.load(Relaxed),
        })
    }
}

#[derive(Default)]
struct Stats {
    by_format: [FormatStats; 3],
    requests: AtomicU64,
    hits: AtomicU64,
    disk_hits: AtomicU64,
    errors: AtomicU64,
    cancelled: AtomicU64,
    stale_previews: AtomicU64,
    elapsed_us: AtomicU64,
    renders: AtomicU64,
    render_us: AtomicU64,
}
impl Stats {
    fn format(&self, format: Format) -> &FormatStats {
        &self.by_format[match format {
            Format::Svg => 0,
            Format::Png => 1,
            Format::Pdf => 2,
        }]
    }
}
const PREVIEW: &str = "x-rkroki-preview";
const REVISION: &str = "x-rkroki-revision";
const HISTORY: Duration = Duration::from_secs(300);
const MAX_PREVIEWS: usize = 1024;
type Pending = Mutex<HashMap<HeaderValue, Document>>;
struct Document {
    revision: Option<u64>,
    active: Option<(u64, oneshot::Sender<()>)>,
    touched: Instant,
}
impl Document {
    fn expired(&self, now: Instant) -> bool {
        self.active.is_none() && now.duration_since(self.touched) >= HISTORY
    }
}

struct Preview<'a> {
    pending: &'a Pending,
    group: HeaderValue,
    id: u64,
    finished: bool,
}

impl<'a> Preview<'a> {
    // None means an old or repeated revision. Check before consulting the
    // image cache: even a hit must not supersede a newer pending render.
    fn begin(
        pending: &'a Pending,
        group: &HeaderValue,
        id: u64,
        revision: Option<u64>,
    ) -> Result<Option<(Self, oneshot::Receiver<()>)>, Error> {
        let mut map = pending.lock().unwrap();
        let now = Instant::now();
        if let Some(doc) = map.get(group) {
            if !doc.expired(now) && doc.revision.is_some() && revision <= doc.revision {
                return Ok(None);
            }
        } else if map.len() >= MAX_PREVIEWS {
            map.retain(|_, doc| !doc.expired(now));
            if map.len() >= MAX_PREVIEWS {
                return Err(Error::Busy);
            }
        }
        let (tx, rx) = oneshot::channel();
        let previous = map.insert(
            group.clone(),
            Document {
                revision,
                active: Some((id, tx)),
                touched: now,
            },
        );
        drop(map);
        if let Some((_, cancel)) = previous.and_then(|doc| doc.active) {
            let _ = cancel.send(());
        }
        Ok(Some((
            Self {
                pending,
                group: group.clone(),
                id,
                finished: false,
            },
            rx,
        )))
    }

    // A replacement may race with a ready image (including a cache hit).
    // Commit under the registration lock instead of trusting select! alone.
    fn finish(&mut self) -> bool {
        self.finished = true;
        let mut map = self.pending.lock().unwrap();
        let Some(doc) = map.get_mut(&self.group) else {
            return false;
        };
        if !matches!(doc.active, Some((id, _)) if id == self.id) {
            return false;
        }
        if doc.revision.is_some() {
            doc.active = None;
            doc.touched = Instant::now();
        } else {
            map.remove(&self.group);
        }
        true
    }
}
impl Drop for Preview<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.finish();
        }
    }
}

fn parse_revision(raw: &HeaderValue) -> Option<u64> {
    let bytes = raw.as_bytes();
    if bytes.len() > 20 || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    raw.to_str().ok()?.parse().ok()
}

fn revision(headers: &HeaderMap) -> Result<Option<u64>, Error> {
    let previews = headers.get_all(PREVIEW).iter().count();
    let revisions = headers.get_all(REVISION).iter().count();
    let grouped = headers
        .get(PREVIEW)
        .is_some_and(|v| !v.is_empty() && v.len() <= 128);
    if previews > 1 || revisions > 1 || (revisions == 1 && (previews != 1 || !grouped)) {
        return Err(Error::Invalid(
            "expected one preview group and one unsigned revision".into(),
        ));
    }
    if revisions == 0 {
        return Ok(None);
    }
    parse_revision(headers.get(REVISION).unwrap())
        .map(Some)
        .ok_or_else(|| Error::Invalid("invalid preview revision".into()))
}

#[derive(Clone)]
struct Image {
    data: Bytes,
    etag: HeaderValue,
}

#[derive(Clone)]
struct Service {
    pool: Option<Pool>,
    stats: Arc<Stats>,
    pending: Arc<Pending>,
    disk: Option<Disk>,
    images: Cache<(Engine, Format, blake3::Hash), Image>,
    workers: Arc<Semaphore>,
    slots: Arc<Semaphore>,
}

pub fn router(jobs: NonZeroUsize, cache_bytes: u64) -> Router {
    build(jobs, cache_bytes, None, None)
}
pub fn isolated(jobs: NonZeroUsize, cache_bytes: u64, pool: Pool) -> Router {
    build(jobs, cache_bytes, Some(pool), None)
}
pub fn build(
    jobs: NonZeroUsize,
    cache_bytes: u64,
    pool: Option<Pool>,
    disk: Option<Disk>,
) -> Router {
    let jobs = jobs.get().min(Semaphore::MAX_PERMITS / 4);
    let local = pool.as_ref().is_some_and(Pool::local_files);
    let service = Service {
        stats: Default::default(),
        pending: Default::default(),
        disk: if local { None } else { disk },
        pool,
        images: Cache::builder()
            .max_capacity(cache_bytes)
            .weigher(|_, image: &Image| image.data.len() as u32 + 256)
            .time_to_live(Duration::from_secs(3600))
            .build(),
        workers: Arc::new(Semaphore::new(jobs)),
        slots: Arc::new(Semaphore::new(jobs * 4)),
    };
    Router::new()
        .route("/health", get(|| async { "ok\n" }))
        .route("/health/render", get(render_health))
        .route("/metrics", get(metrics))
        .route("/", post(json_request))
        .route("/{engine}", post(negotiated_request))
        .route("/{engine}/{format}", post(format_request))
        .route("/{engine}/source/{encoded}", get(source_request))
        .route("/{engine}/{format}/{encoded}", get(url_request))
        .layer(DefaultBodyLimit::max(MAX_SOURCE * 2))
        .with_state(service)
}

async fn metrics(State(s): State<Service>) -> Json<serde_json::Value> {
    let st = &s.stats;
    let n = st.requests.load(Relaxed);
    let hits = st.hits.load(Relaxed);
    let disk = st.disk_hits.load(Relaxed);
    Json(serde_json::json!({
        "version":env!("CARGO_PKG_VERSION"),"requests":n,"memory_hits":hits,
        "disk_hits":disk,"hit_ratio":(hits+disk) as f64/n.max(1) as f64,
        "errors":st.errors.load(Relaxed),"cancelled":st.cancelled.load(Relaxed),
        "stale_previews":st.stale_previews.load(Relaxed),
        "request_us":st.elapsed_us.load(Relaxed),"renders":st.renders.load(Relaxed),
        "render_us":st.render_us.load(Relaxed),"cache_bytes":s.images.weighted_size(),
        "workers":s.pool.as_ref().map(Pool::stats),
        "by_format": {
            "svg":st.format(Format::Svg).snapshot(),
            "png":st.format(Format::Png).snapshot(),
            "pdf":st.format(Format::Pdf).snapshot(),
        }
    }))
}
async fn render_health(State(s): State<Service>) -> Result<&'static str, Error> {
    let _permit = s.workers.try_acquire().map_err(|_| Error::Busy)?;
    let source = "A -> B: rkroki-probe";
    // The probe is a real render, so it is counted with every other render.
    let started = Instant::now();
    s.stats.renders.fetch_add(1, Relaxed);
    let data = if let Some(pool) = &s.pool {
        pool.execute(Engine::Plantuml, Format::Svg, source).await?
    } else {
        render_as(Engine::Plantuml, source, Format::Svg)?
    };
    s.stats
        .render_us
        .fetch_add(started.elapsed().as_micros() as u64, Relaxed);
    if !data.starts_with(b"<svg") || !data.windows(12).any(|w| w == b"rkroki-probe") {
        return Err(Error::Internal("probe failed"));
    }
    Ok("ok\n")
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let status = match self {
            Error::Invalid(_) => StatusCode::BAD_REQUEST,
            Error::Limit(_) => StatusCode::PAYLOAD_TOO_LARGE,
            Error::Timeout => StatusCode::GATEWAY_TIMEOUT,
            Error::Busy => StatusCode::SERVICE_UNAVAILABLE,
            Error::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (status, self.to_string()).into_response()
    }
}

fn parse_format(name: &str) -> Result<Format, Error> {
    match name {
        "svg" => Ok(Format::Svg),
        "png" => Ok(Format::Png),
        "pdf" => Ok(Format::Pdf),
        _ => Err(Error::Invalid("expected svg, png or pdf".into())),
    }
}

fn parse_engine(name: &str) -> Result<Engine, Error> {
    match name {
        "plantuml" | "c4plantuml" => Ok(Engine::Plantuml),
        "mermaid" => Ok(Engine::Mermaid),
        "graphviz" => Ok(Engine::Graphviz),
        "d2" => Ok(Engine::D2),
        _ => Err(Error::Invalid("unsupported diagram type".into())),
    }
}
#[derive(Deserialize)]
struct Diagram {
    diagram_type: Option<String>,
    diagram_source: String,
    output_format: Option<String>,
    #[serde(default)]
    diagram_options: Style,
}
impl Diagram {
    fn source(mut self, engine: Engine, headers: &HeaderMap) -> Result<String, Error> {
        if self.diagram_options.theme.is_none() {
            self.diagram_options.theme = headers
                .get("kroki-diagram-options-theme")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        }
        if engine != Engine::Plantuml
            && (self.diagram_options.theme.is_some() || !self.diagram_options.skinparam.is_empty())
        {
            return Err(Error::Invalid("style options require PlantUML".into()));
        }
        self.diagram_options.apply(self.diagram_source)
    }
}
async fn json_request(
    State(service): State<Service>,
    headers: HeaderMap,
    Json(input): Json<Diagram>,
) -> Result<Response, Error> {
    let engine = parse_engine(input.diagram_type.as_deref().unwrap_or_default())?;
    let format = parse_format(input.output_format.as_deref().unwrap_or_default())?;
    service
        .respond(engine, input.source(engine, &headers)?, format, &headers)
        .await
}
fn request_source(engine: Engine, headers: &HeaderMap, body: String) -> Result<String, Error> {
    let json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"));
    let input = if json {
        Json::<Diagram>::from_bytes(body.as_bytes())
            .map_err(|_| Error::Invalid("expected JSON with diagram_source".into()))?
            .0
    } else {
        Diagram {
            diagram_source: body,
            diagram_type: None,
            output_format: None,
            diagram_options: Default::default(),
        }
    };
    input.source(engine, headers)
}
async fn negotiated_request(
    State(service): State<Service>,
    Path(name): Path<String>,
    headers: HeaderMap,
    body: String,
) -> Result<Response, Error> {
    let engine = parse_engine(&name)?;
    let accept = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("*/*");
    let format = match accept.trim() {
        "image/svg+xml" | "image/*" | "*/*" => Format::Svg,
        "image/png" => Format::Png,
        "application/pdf" => Format::Pdf,
        _ => return Ok(StatusCode::NOT_ACCEPTABLE.into_response()),
    };
    let mut response = service
        .respond(
            engine,
            request_source(engine, &headers, body)?,
            format,
            &headers,
        )
        .await?;
    response
        .headers_mut()
        .insert(header::VARY, HeaderValue::from_static("Accept"));
    Ok(response)
}
async fn format_request(
    State(service): State<Service>,
    Path((name, fmt)): Path<(String, String)>,
    headers: HeaderMap,
    body: String,
) -> Result<Response, Error> {
    let engine = parse_engine(&name)?;
    service
        .respond(
            engine,
            request_source(engine, &headers, body)?,
            parse_format(&fmt)?,
            &headers,
        )
        .await
}
async fn source_request(Path((name, encoded)): Path<(String, String)>) -> Result<String, Error> {
    parse_engine(&name)?;
    decode(&encoded)
}
async fn url_request(
    State(service): State<Service>,
    Path((name, fmt, encoded)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Result<Response, Error> {
    service
        .respond(
            parse_engine(&name)?,
            decode(&encoded)?,
            parse_format(&fmt)?,
            &headers,
        )
        .await
}
impl Image {
    fn new(data: Vec<u8>) -> Self {
        let etag = HeaderValue::from_str(&format!("\"{}\"", blake3::hash(&data).to_hex())).unwrap();
        Self {
            data: data.into(),
            etag,
        }
    }
}
impl Service {
    async fn respond(
        &self,
        engine: Engine,
        source: String,
        format: Format,
        headers: &HeaderMap,
    ) -> Result<Response, Error> {
        let start = Instant::now();
        let id = self.stats.requests.fetch_add(1, Relaxed);
        let mut stages = None;
        let validation = revision(headers);
        let echo = validation.as_ref().ok().copied().flatten();
        let group = headers
            .get(PREVIEW)
            .filter(|v| !v.is_empty() && v.len() <= 128);
        let result = match validation {
            Err(err) => Err(err),
            Ok(revision) => {
                let operation = self.image(
                    engine,
                    source,
                    format,
                    headers.get(header::IF_NONE_MATCH),
                    id,
                    &mut stages,
                );
                if let Some(group) = group {
                    match Preview::begin(&self.pending, group, id, revision) {
                        Err(err) => Err(err),
                        Ok(None) => {
                            self.stats.stale_previews.fetch_add(1, Relaxed);
                            Ok(StatusCode::CONFLICT.into_response())
                        }
                        Ok(Some((mut registration, rx))) => {
                            let result = tokio::select! {
                                biased;
                                _ = rx => None,
                                r = operation => Some(r),
                            };
                            if let Some(result) = result.filter(|_| registration.finish()) {
                                result
                            } else {
                                self.stats.cancelled.fetch_add(1, Relaxed);
                                Ok(StatusCode::CONFLICT.into_response())
                            }
                        }
                    }
                } else {
                    operation.await
                }
            }
        };
        if !result
            .as_ref()
            .is_ok_and(|r| matches!(r.status().as_u16(), 200 | 304 | 409))
        {
            self.stats.errors.fetch_add(1, Relaxed);
        }
        let elapsed = start.elapsed();
        self.stats
            .elapsed_us
            .fetch_add(elapsed.as_micros() as u64, Relaxed);
        let phase = self.stats.format(format);
        phase
            .request_ns
            .fetch_add(elapsed.as_nanos() as u64, Relaxed);
        phase.completed.fetch_add(1, Relaxed);
        let timing = headers.get("x-rkroki-timing").is_some_and(|v| v == "1");
        if echo.is_none() && !timing {
            return result;
        }
        let mut response = result.unwrap_or_else(IntoResponse::into_response);
        let out = response.headers_mut();
        if let Some(rev) = echo {
            out.insert(REVISION, HeaderValue::from(rev));
        }
        if timing {
            out.insert(
                "x-rkroki-request-ns",
                HeaderValue::from(elapsed.as_nanos() as u64),
            );
            if let Some((queue, worker)) = stages {
                out.insert("x-rkroki-queue-ns", HeaderValue::from(queue));
                out.insert("x-rkroki-worker-ns", HeaderValue::from(worker));
            }
        }
        Ok(response)
    }
    async fn image(
        &self,
        engine: Engine,
        source: String,
        format: Format,
        condition: Option<&HeaderValue>,
        id: u64,
        stages: &mut Option<(u64, u64)>,
    ) -> Result<Response, Error> {
        crate::check_size(source.len())?;
        // Local dependencies can change independently of the source. Never share these images.
        let bypass =
            engine == Engine::Plantuml && self.pool.as_ref().is_some_and(Pool::local_files);
        let digest = if bypass {
            blake3::hash(&id.to_be_bytes())
        } else {
            blake3::hash(source.as_bytes())
        };
        let key = (engine, format, digest);
        let mut from_disk = false;
        // Borrow the key on hits. Moka allocates an owned key only on a miss
        // and still coalesces concurrent callers into a single initializer.
        let entry = self
            .images
            .entry_by_ref(&key)
            .or_try_insert_with(async {
                let _slot = self.slots.try_acquire().map_err(|_| Error::Busy)?;
                let disk = self.disk.as_ref().map(|disk| {
                    let key = blake3::hash(
                        format!(
                            "{}:{engine:?}:{format:?}:{digest}",
                            env!("CARGO_PKG_VERSION")
                        )
                        .as_bytes(),
                    );
                    (disk.clone(), format!("{key}.img"))
                });
                if let Some((store, name)) = &disk
                    && let Some(data) = store.clone().get(name.clone()).await
                {
                    from_disk = true;
                    return Ok(Image::new(data));
                }
                let queued = Instant::now();
                let permit = self
                    .workers
                    .clone()
                    .acquire_owned()
                    .await
                    .map_err(|_| Error::Busy)?;
                let started = Instant::now();
                self.stats.renders.fetch_add(1, Relaxed);
                let data = if let Some(pool) = &self.pool {
                    let _permit = permit;
                    pool.execute(engine, format, &source).await
                } else {
                    let copy = source.clone();
                    tokio::task::spawn_blocking(move || {
                        let _permit = permit;
                        render_as(engine, &copy, format)
                    })
                    .await
                    .map_err(|_| Error::Internal("render worker failed"))?
                };
                let elapsed = started.elapsed();
                self.stats
                    .render_us
                    .fetch_add(elapsed.as_micros() as u64, Relaxed);
                // Charge the initializer only. Followers that share its result
                // contribute to request time but not to worker or queue time.
                let phase = self.stats.format(format);
                phase
                    .queue_ns
                    .fetch_add((started - queued).as_nanos() as u64, Relaxed);
                phase
                    .worker_ns
                    .fetch_add(elapsed.as_nanos() as u64, Relaxed);
                phase.executions.fetch_add(1, Relaxed);
                *stages = Some((
                    (started - queued).as_nanos() as u64,
                    elapsed.as_nanos() as u64,
                ));
                let image = Image::new(data?);
                if let Some((store, name)) = disk {
                    store.put(name, image.data.clone()).await;
                }
                Ok::<_, Error>(image)
            })
            .await;
        let entry = match entry {
            Ok(e) => e,
            Err(err) => {
                if let Error::Invalid(msg) = err.as_ref()
                    && format == Format::Svg
                    && !source.trim().is_empty()
                {
                    return Ok((
                        StatusCode::BAD_REQUEST,
                        [
                            (header::CONTENT_TYPE, "image/svg+xml"),
                            (header::CACHE_CONTROL, "no-store"),
                            (
                                header::CONTENT_SECURITY_POLICY,
                                "default-src 'none'; sandbox",
                            ),
                        ],
                        diagnostic(msg, &source),
                    )
                        .into_response());
                }
                return Err((*err).clone());
            }
        };
        let cache_status = if bypass {
            self.images.invalidate(&key).await;
            "BYPASS"
        } else if from_disk {
            self.stats.disk_hits.fetch_add(1, Relaxed);
            "DISK"
        } else if entry.is_fresh() {
            "MISS"
        } else {
            self.stats.hits.fetch_add(1, Relaxed);
            "HIT"
        };
        let image = entry.into_value();
        let unchanged = condition.and_then(|h| h.to_str().ok()).is_some_and(|s| {
            s.split(',')
                .map(str::trim)
                .any(|value| value == "*" || value.trim_start_matches("W/") == image.etag)
        });
        let mut response = if unchanged {
            StatusCode::NOT_MODIFIED.into_response()
        } else {
            image.data.into_response()
        };
        let headers = response.headers_mut();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static(format.mime()),
        );
        headers.insert(header::ETAG, image.etag);
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-cache"),
        );
        headers.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(
                "default-src 'none'; style-src 'unsafe-inline'; img-src data:; sandbox",
            ),
        );
        headers.insert("x-cache", HeaderValue::from_static(cache_status));
        Ok(response)
    }
}
