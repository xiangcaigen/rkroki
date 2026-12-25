#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    /// <https://learn.microsoft.com/windows/console/getconsoleprocesslist>
    fn GetConsoleProcessList(process_list: *mut u32, count: u32) -> u32;
}

/// Explorer double-click gives the process its own console, which has exactly one attached process.
#[cfg(windows)]
fn owns_console() -> bool {
    let mut pids = [0u32; 2];
    // SAFETY: the buffer holds `pids.len()` entries, exactly as the count argument states.
    let attached = unsafe { GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32) };
    attached == 1
}

use clap::{Parser, Subcommand};
use rkroki::{Engine, Format, MAX_SOURCE, encode, server};
use std::{
    error::Error,
    fs,
    io::{self, Read, Write},
    net::SocketAddr,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    thread,
};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    #[command(hide = true)]
    Worker {
        #[arg(long)]
        include_root: Option<PathBuf>,
    },
    /// Render a file or stdin. Format defaults to the output extension or SVG.
    Render {
        #[arg(default_value = "-")]
        input: PathBuf,
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[arg(short, long, value_enum)]
        format: Option<Format>,
        #[arg(short = 't', long, value_enum, default_value = "plantuml")]
        engine: Engine,
        /// A bundled PlantUML theme.
        #[arg(long)]
        theme: Option<String>,
        /// Repeat for each PlantUML style setting, e.g. --skinparam BackgroundColor=#ffffff.
        #[arg(long)]
        skinparam: Vec<String>,
        /// Allow local .puml, .iuml and .zip dependencies below this folder (CLI only).
        #[arg(long)]
        include_root: Option<PathBuf>,
        /// Use the PlantUML deterministic SVG reference font metrics.
        #[arg(long)]
        reference_layout: bool,
        /// Export full-size PNG tiles and manifest.json into a new directory.
        #[arg(long, conflicts_with = "output")]
        tiles: Option<PathBuf>,
        #[arg(long, default_value_t = 2048, requires = "tiles")]
        tile_size: u32,
    },
    /// Print the zlib + URL-safe Base64 segment for a Kroki GET request.
    Encode {
        #[arg(default_value = "-")]
        input: PathBuf,
    },
    /// Run the HTTP service.
    Serve {
        #[arg(long, default_value = "127.0.0.1:8000")]
        listen: SocketAddr,
        /// Maximum simultaneous renders (default: available CPUs, capped at 8).
        #[arg(short, long)]
        jobs: Option<NonZeroUsize>,
        /// Approximate image cache capacity in MiB. Zero disables storage.
        #[arg(long, default_value_t = 64)]
        cache_mib: u32,
        /// Maximum wall time per active render in milliseconds.
        #[arg(long, default_value_t = 10000)]
        timeout_ms: u64,
        /// Per-worker resident memory threshold on macOS and Linux.
        #[arg(long, default_value_t = 512)]
        memory_mib: u32,
        /// Combined sampled RSS budget for all render workers.
        #[arg(long, default_value_t = 1024)]
        total_mib: u32,
        #[arg(long, default_value_t = 300)]
        idle_secs: u64,
        /// Prewarm up to 8 independent renderers, including PNG fonts when available.
        #[arg(long)]
        warmup: bool,
        /// Trust local clients to include files under this root. Loopback only.
        #[arg(long, conflicts_with = "disk_cache")]
        include_root: Option<PathBuf>,
        #[arg(long)]
        disk_cache: Option<PathBuf>,
        #[arg(long, default_value_t = 128)]
        disk_mib: u32,
        #[arg(long, default_value_t = 86400)]
        disk_ttl_secs: u64,
    },
}

fn read(path: &Path) -> io::Result<String> {
    let input: Box<dyn Read> = if path == Path::new("-") {
        Box::new(io::stdin())
    } else {
        Box::new(fs::File::open(path)?)
    };
    let mut text = String::new();
    input
        .take(MAX_SOURCE as u64 + 1)
        .read_to_string(&mut text)?;
    Ok(text)
}

fn run() -> Result<(), Box<dyn Error>> {
    match Cli::parse().command {
        Command::Worker { include_root } => rkroki::worker::run_with_root(include_root)?,
        Command::Render {
            input,
            output,
            format,
            engine,
            theme,
            skinparam,
            include_root,
            reference_layout,
            tiles,
            tile_size,
        } => {
            let extension = output
                .as_deref()
                .and_then(Path::extension)
                .and_then(|e| e.to_str());
            let format = format.unwrap_or_else(|| {
                if extension.is_some_and(|e| e.eq_ignore_ascii_case("png")) {
                    Format::Png
                } else if extension.is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
                    Format::Pdf
                } else {
                    Format::Svg
                }
            });
            let mut style = rkroki::style::Style {
                theme,
                ..Default::default()
            };
            for setting in skinparam {
                let (key, value) = setting.split_once('=').ok_or("expected KEY=VALUE")?;
                style.skinparam.insert(key.to_string(), value.to_string());
            }
            if engine != Engine::Plantuml && (style.theme.is_some() || !style.skinparam.is_empty())
            {
                return Err("style options require PlantUML".into());
            }
            let root = include_root.map(|p| p.canonicalize()).transpose()?;
            if root.as_ref().is_some_and(|r| !r.is_dir()) {
                return Err("--include-root requires a directory".into());
            }
            if let Some(dir) = tiles {
                if format != Format::Png {
                    return Err("use -f png with --tiles".into());
                }
                let svg = rkroki::render_with_options(
                    engine,
                    &style.apply(read(&input)?)?,
                    Format::Svg,
                    root,
                    reference_layout,
                )?;
                return rkroki::png_tiles(std::str::from_utf8(&svg)?, &dir, tile_size);
            }
            let bytes = rkroki::render_with_options(
                engine,
                &style.apply(read(&input)?)?,
                format,
                root,
                reference_layout,
            )?;
            if let Some(out) = output.filter(|p| p != Path::new("-")) {
                if out.exists()
                    && input != Path::new("-")
                    && input.canonicalize()? == out.canonicalize()?
                {
                    return Err("refusing to overwrite input".into());
                }
                fs::write(out, bytes)?;
            } else {
                io::stdout().lock().write_all(&bytes)?;
            }
        }
        Command::Encode { input } => println!("{}", encode(&read(&input)?)?),
        Command::Serve {
            listen,
            jobs,
            cache_mib,
            timeout_ms,
            memory_mib,
            total_mib,
            idle_secs,
            warmup,
            include_root,
            disk_cache,
            disk_mib,
            disk_ttl_secs,
        } => {
            use std::time::Duration;
            let root = include_root.map(|p| p.canonicalize()).transpose()?;
            if root
                .as_ref()
                .is_some_and(|r| !r.is_dir() || !listen.ip().is_loopback())
            {
                return Err("--include-root requires a directory and loopback listener".into());
            }
            let disk = disk_cache
                .map(|dir| {
                    rkroki::disk::Disk::open(
                        dir,
                        u64::from(disk_mib) << 20,
                        Duration::from_secs(disk_ttl_secs),
                    )
                })
                .transpose()?;
            let jobs = jobs.unwrap_or_else(|| {
                thread::available_parallelism()
                    .unwrap_or(NonZeroUsize::MIN)
                    .min(NonZeroUsize::new(8).unwrap())
            });
            tokio::runtime::Runtime::new()?.block_on(async {
                let listener = tokio::net::TcpListener::bind(listen).await?;
                let pool = rkroki::worker::Pool::new(
                    std::env::current_exe()?,
                    Duration::from_millis(timeout_ms),
                    memory_mib,
                )
                .configure(total_mib, Duration::from_secs(idle_secs), root);
                if warmup {
                    pool.warmup(jobs).await.map_err(io::Error::other)?;
                }
                eprintln!(
                    "rkroki http://{}  jobs={jobs} cache={cache_mib}MiB",
                    listener.local_addr()?
                );
                axum::serve(
                    listener,
                    server::build(jobs, u64::from(cache_mib) << 20, Some(pool), disk),
                )
                .with_graceful_shutdown(async {
                    let _ = tokio::signal::ctrl_c().await;
                })
                .await
            })?;
        }
    }
    Ok(())
}

fn main() -> std::process::ExitCode {
    #[cfg(windows)]
    if std::env::args_os().len() == 1 && owns_console() {
        use clap::CommandFactory;
        let _ = Cli::command().print_help();
        println!();
        println!(
            "提示：rkroki 是命令行程序，请在终端（cmd / PowerShell）中运行，例如 rkroki serve 后访问 http://127.0.0.1:8000"
        );
        println!("按 Enter 键关闭…");
        let _ = io::stdin().read_line(&mut String::new());
        let _ = io::stdout().flush();
        return std::process::ExitCode::from(2);
    }
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("rkroki: {err}");
            std::process::ExitCode::FAILURE
        }
    }
}
