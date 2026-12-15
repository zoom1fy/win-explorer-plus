#![forbid(unsafe_code)]
//! Shared logging setup for the `wxp` binaries.
//!
//! Every binary logs to a daily rolling file in `<data dir>/logs` (`info` by
//! default) and to stderr (`warn` by default, so normal CLI output stays clean).
//! `RUST_LOG` overrides both filters.

use anyhow::Context;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::Layer;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use wxp_store::Paths;

/// Initializes tracing and returns the guard that keeps the file writer alive.
///
/// * `file_prefix` — rolling file prefix, e.g. `"wxp.log"`;
/// * `file_filter` — default filter for the file layer when `RUST_LOG` is unset.
pub fn init(paths: &Paths, file_prefix: &str, file_filter: &str) -> anyhow::Result<WorkerGuard> {
    let file = rolling::daily(paths.logs_dir(), file_prefix);
    let (writer, guard) = tracing_appender::non_blocking(file);

    let file_filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(file_filter));
    let stderr_filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"));

    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(writer)
                .with_ansi(false)
                .with_filter(file_filter),
        )
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .with_target(false)
                .with_filter(stderr_filter),
        )
        .try_init()
        .context("initialize tracing")?;

    Ok(guard)
}
