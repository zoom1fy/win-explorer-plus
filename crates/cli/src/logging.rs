use anyhow::Context;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::Layer;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use wxp_store::Paths;

const DEFAULT_FILTER: &str = "wxp=info,wxp_core=info,wxp_store=info,wxp_explorer=info";
const DEFAULT_STDERR_FILTER: &str = "warn";

/// Initializes logging to a daily rolling file (info by default) and stderr
/// (warnings only by default, so normal CLI output stays clean).
///
/// `RUST_LOG` overrides both filters. The returned guard must stay alive for
/// the whole process, otherwise the non-blocking file writer stops flushing.
pub fn init(paths: &Paths) -> anyhow::Result<WorkerGuard> {
    let file = rolling::daily(paths.logs_dir(), "wxp.log");
    let (writer, guard) = tracing_appender::non_blocking(file);

    let file_filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_FILTER));
    let stderr_filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_STDERR_FILTER));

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
