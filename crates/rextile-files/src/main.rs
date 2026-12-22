//! Rex's file browser as a native window: a program for rextile's `[programs]`, which tells it
//! the pane it shows.

mod contents;
mod folder;
mod labels;
mod look;
mod server;
mod view;
mod viewer;

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use gpui::{App, AppContext, TaskExt, WindowOptions};
use gpui_platform::application;
use rex_client::control::Block;

use server::Files;
use view::Browser;

/// How long closing the helper may hold up the exit.
const LEAVE_PATIENCE: Duration = Duration::from_secs(1);

fn main() -> Result<()> {
    let class = var("REXTILE_CLASS")?;
    let pane = Block {
        session: var("REX_SESSION")?,
        id: var("REX_BLOCK")?,
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?;
    let files = Arc::new(runtime.block_on(Files::connect(&var("REX_SERVER")?, pane))?);
    let folder = runtime.block_on(files.start());

    let (handle, shown) = (runtime.handle().clone(), files.clone());
    application()
        .with_assets(look::Icons)
        .run(move |cx: &mut App| {
            cx.on_window_closed(move |cx, _| {
                // One left behind is used by the next browser of this pane.
                let _ = runtime
                    .block_on(async { tokio::time::timeout(LEAVE_PATIENCE, files.leave()).await });
                cx.quit();
            })
            .detach();

            let options = WindowOptions {
                app_id: Some(class),
                ..WindowOptions::default()
            };
            cx.open_window(options, |window, cx| {
                cx.new(|cx| Browser::new(shown, handle, folder, window, cx))
            })
            .detach_and_log_err(cx);
        });
    Ok(())
}

/// What rextile tells the programs it runs.
fn var(name: &str) -> Result<String> {
    std::env::var(name).with_context(|| format!("${name} isn't set: rextile runs this, for a pane"))
}
