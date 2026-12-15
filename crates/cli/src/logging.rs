use anyhow::Context;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use wxp_store::Paths;

const DEFAULT_FILTER: &str = "wxp=info,wxp_core=info,wxp_store=info,wxp_explorer=info";

/// Initializes logging to stderr and to a daily rolling file.
///
/// The returned guard must stay alive for the whole process, otherwise the
/// non-blocking file writer stops flushing.
pub fn init(paths: &Paths) -> anyhow::Result<WorkerGuard> {
    let file = rolling::daily(paths.logs_dir(), "wxp.log");
    let (writer, guard) = tracing_appender::non_blocking(file);

    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_FILTER));

    tracing_subscriber::registry()
        .with(filter)
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .with_target(false),
        )
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(writer)
                .with_ansi(false),
        )
        .try_init()
        .context("initialize tracing")?;

    Ok(guard)
}
