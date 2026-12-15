use std::process::ExitCode;

use serde::Serialize;
use wxp_store::Paths;

use crate::os::{self, OsInfo};

#[derive(Debug, Serialize)]
struct Report {
    version: &'static str,
    target: String,
    os: OsInfo,
    data: DataReport,
    explorer: ExplorerReport,
    uia: UiaReport,
    problems: Vec<String>,
    ok: bool,
}

#[derive(Debug, Serialize)]
struct DataReport {
    path: String,
    writable: bool,
    probe_ms: u64,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct ExplorerReport {
    windows: usize,
    tabs: usize,
    elapsed_ms: u64,
    list: Vec<WindowReport>,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct WindowReport {
    handle: String,
    title: String,
    tabs: usize,
    visible: bool,
}

#[derive(Debug, Serialize)]
struct UiaReport {
    available: bool,
    elapsed_ms: u64,
    error: Option<String>,
}

pub fn run(paths: &Paths, json: bool) -> anyhow::Result<ExitCode> {
    let mut problems = Vec::new();

    let data = match paths.probe_writable() {
        Ok(elapsed) => DataReport {
            path: paths.root().display().to_string(),
            writable: true,
            probe_ms: elapsed.as_millis() as u64,
            error: None,
        },
        Err(error) => {
            problems.push(format!("data directory: {error}"));
            DataReport {
                path: paths.root().display().to_string(),
                writable: false,
                probe_ms: 0,
                error: Some(error.to_string()),
            }
        }
    };

    let (explorer, uia) = match wxp_explorer::probe() {
        Ok(probe) => {
            if !probe.uia.available {
                problems.push("UI Automation is unavailable".to_owned());
            }
            let list = probe
                .windows
                .iter()
                .map(|window| WindowReport {
                    handle: window.handle.to_string(),
                    title: window.title.clone(),
                    tabs: window.tabs,
                    visible: window.visible,
                })
                .collect();
            (
                ExplorerReport {
                    windows: probe.window_count(),
                    tabs: probe.tab_count(),
                    elapsed_ms: probe.shell_elapsed.as_millis() as u64,
                    list,
                    error: None,
                },
                UiaReport {
                    available: probe.uia.available,
                    elapsed_ms: probe.uia.elapsed.as_millis() as u64,
                    error: probe.uia.error,
                },
            )
        }
        Err(error) => {
            problems.push(format!("Explorer probe: {error}"));
            (
                ExplorerReport {
                    windows: 0,
                    tabs: 0,
                    elapsed_ms: 0,
                    list: Vec::new(),
                    error: Some(error.to_string()),
                },
                UiaReport {
                    available: false,
                    elapsed_ms: 0,
                    error: Some("not probed".to_owned()),
                },
            )
        }
    };

    let report = Report {
        version: env!("CARGO_PKG_VERSION"),
        target: format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS),
        os: os::info(),
        data,
        explorer,
        uia,
        ok: problems.is_empty(),
        problems,
    };

    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print_human(&report);
    }

    tracing::info!(
        windows = report.explorer.windows,
        tabs = report.explorer.tabs,
        uia = report.uia.available,
        ok = report.ok,
        "doctor finished"
    );

    Ok(if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

fn print_human(report: &Report) {
    println!("wxp {} ({})", report.version, report.target);
    println!();
    println!(
        "  {:<9} {} {} (build {}.{})",
        "OS", report.os.product, report.os.version, report.os.build, report.os.ubr
    );
    println!(
        "  {:<9} {} [{}]",
        "Data",
        report.data.path,
        if report.data.writable {
            format!("writable, {} ms", report.data.probe_ms)
        } else {
            "NOT WRITABLE".to_owned()
        }
    );
    println!(
        "  {:<9} {} windows, {} tabs ({} ms)",
        "Explorer", report.explorer.windows, report.explorer.tabs, report.explorer.elapsed_ms
    );
    println!(
        "  {:<9} {} ({} ms)",
        "UIA",
        if report.uia.available {
            "available"
        } else {
            "UNAVAILABLE"
        },
        report.uia.elapsed_ms
    );

    if !report.explorer.list.is_empty() {
        println!();
        for window in &report.explorer.list {
            let visibility = if window.visible { "" } else { " (hidden)" };
            println!(
                "  {}  {:>2} tab(s){:<9} {}",
                window.handle, window.tabs, visibility, window.title
            );
        }
    }

    if !report.problems.is_empty() {
        println!();
        for problem in &report.problems {
            println!("  ! {problem}");
        }
    }

    println!();
    println!("{}", if report.ok { "OK" } else { "PROBLEMS FOUND" });
}
