//! Persistent child processes isolate expensive or failing renders from the HTTP runtime.
use crate::{Engine, Error, Format, MAX_SOURCE, render_with_options};
use std::{
    io::{self, Read, Write},
    path::PathBuf,
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
};

const MAX_REPLY: usize = 96 * 1024 * 1024;

// Each child has its own lazy command regexes and font state. A bare arrow
// does not exercise participant declarations, titles or lifeline commands.
const PROBE: &str = r#"title 预热
actor "Client" as C
participant "接口" as S
database "Store" as D
C -> S: open
activate S
S -> D: read
D --> S: data
S --> C: 完成
deactivate S"#;

#[test]
fn warmup_probe_renders_roles_and_responses() {
    let svg = String::from_utf8(crate::render(PROBE, Format::Svg).unwrap()).unwrap();
    for label in [
        "预热", "Client", "接口", "Store", "open", "read", "data", "完成",
    ] {
        assert!(svg.contains(label), "missing {label}");
    }
    let png = crate::render(PROBE, Format::Png).unwrap();
    assert!(png.starts_with(b"\x89PNG"));
}

#[derive(Clone)]
pub struct Pool {
    state: Arc<Mutex<Processes>>,
    total: u64,
    root: Option<PathBuf>,
    executable: PathBuf,
    timeout: Duration,
    memory: u64,
}
#[derive(Default)]
struct Processes {
    idle: Vec<(Instant, Child, u64)>,
    active: std::collections::HashMap<u32, u64>,
    reclaimed: u64,
}
impl Processes {
    fn rss(&self) -> u64 {
        self.active.values().sum::<u64>() + self.idle.iter().map(|v| v.2).sum::<u64>()
    }
}
// Cancellation drops both the child and its RSS registration.
struct Lease<'a>(&'a Pool, u32);
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().active.remove(&self.1);
    }
}
impl Lease<'_> {
    fn sample(&self) -> Result<u64, Error> {
        let bytes = resident(self.1);
        if bytes > self.0.memory {
            return Err(Error::Limit("worker memory limit exceeded"));
        }
        let mut state = self.0.state.lock().unwrap();
        state.active.insert(self.1, bytes);
        while state.rss() > self.0.total {
            if state.idle.is_empty() {
                return Err(Error::Limit("worker pool memory budget exceeded"));
            }
            state.idle.remove(0);
            state.reclaimed += 1;
        }
        Ok(bytes)
    }
}
fn io_error(_: io::Error) -> Error {
    Error::Internal("render process disconnected")
}
impl Pool {
    pub fn new(executable: PathBuf, timeout: Duration, memory_mib: u32) -> Self {
        Self {
            state: Default::default(),
            root: None,
            total: u64::MAX,
            executable,
            timeout,
            memory: u64::from(memory_mib) << 20,
        }
    }
    pub fn configure(mut self, total_mib: u32, idle: Duration, root: Option<PathBuf>) -> Self {
        self.root = root;
        self.total = u64::from(total_mib) << 20;
        let weak = Arc::downgrade(&self.state);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(idle.clamp(Duration::from_secs(1), Duration::from_secs(15)))
                    .await;
                let Some(state) = weak.upgrade() else { break };
                let mut state = state.lock().unwrap();
                let n = state.idle.len();
                state.idle.retain(|(at, _, _)| at.elapsed() < idle);
                state.reclaimed += (n - state.idle.len()) as u64;
            }
        });
        self
    }
    pub(crate) fn local_files(&self) -> bool {
        self.root.is_some()
    }
    pub(crate) fn stats(&self) -> serde_json::Value {
        let s = self.state.lock().unwrap();
        serde_json::json!({"active":s.active.len(),"idle":s.idle.len(),"reclaimed":s.reclaimed,"rss_bytes":s.rss(),"budget_bytes":self.total,"server_rss_bytes":resident(std::process::id())})
    }
    /// Run before accepting requests. PNG also runs the SVG pipeline. Give each
    /// probe a fresh child: normal LIFO checkout could warm the same child twice.
    pub async fn warmup(&self, jobs: std::num::NonZeroUsize) -> Result<(), Error> {
        // Limit the initial burst even when --jobs is arbitrarily large.
        let slots = jobs
            .get()
            .min(8)
            .min((self.total / (64 << 20)).max(1) as usize);
        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..slots {
            let pool = self.clone();
            tasks.spawn(async move {
                pool.execute_inner(Engine::Plantuml, Format::Png, PROBE, true)
                    .await
            });
        }
        let mut ready = 0;
        while let Some(result) = tasks.join_next().await {
            match result.map_err(|_| Error::Internal("warmup task failed"))? {
                Ok(_) => ready += 1,
                // PNG may require more RSS than SVG, or fonts may not be installed.
                Err(Error::Limit(_) | Error::Internal(_) | Error::Timeout) => {}
                Err(err) => return Err(err),
            }
        }
        // Some probes may have reclaimed others under the shared budget.
        // Preserve SVG-only startup on machines without fonts.
        if ready == 0 || self.state.lock().unwrap().idle.is_empty() {
            self.execute(Engine::Plantuml, Format::Svg, PROBE).await?;
        }
        Ok(())
    }

    pub async fn execute(
        &self,
        engine: Engine,
        format: Format,
        source: &str,
    ) -> Result<Vec<u8>, Error> {
        self.execute_inner(engine, format, source, false).await
    }

    async fn execute_inner(
        &self,
        engine: Engine,
        format: Format,
        source: &str,
        fresh: bool,
    ) -> Result<Vec<u8>, Error> {
        // One framed write for the usual short preview instead of waking the
        // worker once for the length and a second time for the JSON.
        let mut payload = Vec::with_capacity(source.len() + 64);
        payload.extend_from_slice(&[0; 4]);
        serde_json::to_writer(&mut payload, &(engine, format, source)).expect("primitive tuple");
        let len = (payload.len() - 4) as u32;
        payload[..4].copy_from_slice(&len.to_be_bytes());
        let idle = if fresh {
            None
        } else {
            self.state.lock().unwrap().idle.pop()
        };
        let mut child =
            match idle {
                Some((_, child, _)) => child,
                None => Command::new(&self.executable)
                    .arg("worker")
                    .args(self.root.iter().flat_map(|root| {
                        [std::ffi::OsStr::new("--include-root"), root.as_os_str()]
                    }))
                    .kill_on_drop(true)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .map_err(io_error)?,
            };
        let pid = child.id().ok_or(Error::Internal("worker not running"))?;
        let lease = Lease(self, pid);
        lease.sample()?;
        let mut tick = tokio::time::interval(Duration::from_millis(10));
        tick.reset();
        let result = {
            let exchange = exchange(&mut child, &payload);
            tokio::pin!(exchange);
            let deadline = tokio::time::sleep(self.timeout);
            tokio::pin!(deadline);
            loop {
                tokio::select! {
                    biased;
                    _=&mut deadline=>break Err(Error::Timeout),
                    _=tick.tick()=>if let Err(e)=lease.sample(){break Err(e)},
                    reply=&mut exchange=>break reply,
                }
            }
        };
        // Dropping a cancelled future also drops its owned kill_on_drop child.
        match result {
            Ok((code, data)) => {
                if fresh && code != 0 {
                    // Only successfully initialized workers belong in the warm pool.
                    return Err(Error::Internal("PNG warmup failed"));
                }
                let rss = lease.sample()?;
                {
                    let mut state = self.state.lock().unwrap();
                    state.active.remove(&pid);
                    state.idle.push((Instant::now(), child, rss));
                }
                match code {
                    0 => Ok(data),
                    1 => Err(Error::Invalid(String::from_utf8_lossy(&data).into_owned())),
                    2 => Err(Error::Limit("diagram exceeds render limits")),
                    _ => Err(Error::Internal("render failed")),
                }
            }
            Err(err) => {
                let _ = child.kill().await;
                Err(err)
            }
        }
    }
}
async fn exchange(child: &mut Child, payload: &[u8]) -> Result<(u8, Vec<u8>), Error> {
    let input = child.stdin.as_mut().unwrap();
    input.write_all(payload).await.map_err(io_error)?;
    let output = child.stdout.as_mut().unwrap();
    let mut header = [0; 5];
    output.read_exact(&mut header).await.map_err(io_error)?;
    let [code, a, b, c, d] = header;
    let len = u32::from_be_bytes([a, b, c, d]) as usize;
    if len > MAX_REPLY {
        return Err(Error::Limit("worker response too large"));
    }
    let mut data = vec![0; len];
    output.read_exact(&mut data).await.map_err(io_error)?;
    Ok((code, data))
}

pub fn run() -> io::Result<()> {
    run_with_root(None)
}
pub fn run_with_root(root: Option<PathBuf>) -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut data = Vec::new();
    loop {
        let mut header = [0; 4];
        if let Err(e) = input.read_exact(&mut header) {
            if e.kind() == io::ErrorKind::UnexpectedEof {
                return Ok(());
            }
            return Err(e);
        }
        let len = u32::from_be_bytes(header) as usize;
        if len > MAX_SOURCE * 6 + 128 {
            return Err(io::Error::other("request too large"));
        }
        data.resize(len, 0);
        input.read_exact(&mut data)?;
        let (engine, format, source): (Engine, Format, String) = serde_json::from_slice(&data)?;
        if data.capacity() > MAX_SOURCE {
            data = Vec::new();
        }
        let (code, bytes) = match render_with_options(engine, &source, format, root.clone(), false)
        {
            Ok(bytes) if bytes.len() <= MAX_REPLY => (0, bytes),
            Err(Error::Invalid(msg)) => (1, msg.into_bytes()),
            Ok(_) | Err(Error::Limit(_)) => (2, vec![]),
            Err(_) => (3, vec![]),
        };
        let [a, b, c, d] = (bytes.len() as u32).to_be_bytes();
        output.write_all(&[code, a, b, c, d])?;
        output.write_all(&bytes)?;
        output.flush()?;
    }
}
#[cfg(target_os = "macos")]
fn resident(pid: u32) -> u64 {
    let mut info = std::mem::MaybeUninit::<libc::proc_taskinfo>::uninit();
    let n = std::mem::size_of_val(&info) as i32;
    // SAFETY: proc_pidinfo writes at most n bytes; only read a complete proc_taskinfo.
    unsafe {
        if libc::proc_pidinfo(
            pid as i32,
            libc::PROC_PIDTASKINFO,
            0,
            info.as_mut_ptr().cast(),
            n,
        ) == n
        {
            info.assume_init().pti_resident_size
        } else {
            0
        }
    }
}
#[cfg(target_os = "linux")]
fn resident(pid: u32) -> u64 {
    std::fs::read_to_string(format!("/proc/{pid}/status"))
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))?
                .split_whitespace()
                .nth(1)?
                .parse::<u64>()
                .ok()
        })
        .unwrap_or(0)
        * 1024
}
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn resident(_: u32) -> u64 {
    0
}
