//! `rextile-term`: one Rex terminal block in a window of its own. All windows are one process's.

mod font;
mod grab;
mod keys;
mod link;
mod picture;
mod share;
mod view;

use std::{cell::Cell, rc::Rc};

use anyhow::{Context, Result};
use clap::Parser;
use gpui::{App, AppContext, AsyncApp, WindowDecorations, WindowOptions, px};
use gpui_platform::application;
use rex_client::{Server, control::Block};
use rextile_wm::model::block_class;
use serde::{Deserialize, Serialize};
use tokio::runtime::{Handle, Runtime};

use share::Turn;
use view::View;

/// Until the window has its size.
const FIRST_SIZE: link::Cells = (80, 24);

/// Rextile gives the programs it runs these as variables.
#[derive(Parser, Serialize, Deserialize)]
struct Args {
    /// Where Rex listens; several are tried in order.
    #[arg(long = "endpoint", env = "REX_SERVER", required = true)]
    endpoints: Vec<String>,
    /// The window's app ID; by default the one rextile places it by.
    #[arg(long, env = "REXTILE_CLASS")]
    class: Option<String>,
    /// By default the system's monospace font.
    #[arg(long)]
    font: Option<String>,
    #[arg(long, default_value_t = 14.)]
    font_size: f32,
    #[arg(env = "REX_SESSION")]
    session: String,
    #[arg(env = "REX_BLOCK")]
    block: String,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let listener = match share::enter(&share::socket()?, &args, share::PATIENCE)? {
        Turn::Done => return Ok(()),
        Turn::First(listener) => Some(listener),
        Turn::Alone => None,
    };

    let runtime = runtime()?;
    let mut others = {
        let _entered = runtime.enter();
        listener.map(share::listen::<Args>).transpose()?
    };
    let tokio = runtime.handle().clone();
    application().run(move |cx: &mut App| {
        // gpui quits once the last window closes, even while another opens.
        let quitting = Rc::new(Cell::new(false));
        let quits = quitting.clone();
        cx.on_window_closed(move |cx, _| quits.set(cx.windows().is_empty()))
            .detach();

        cx.spawn(async move |cx| {
            if let Err(err) = open(args, &tokio, cx).await {
                eprintln!("rextile-term: {err:#}");
                cx.update(|cx| cx.quit());
                return;
            }
            let Some(others) = &mut others else {
                return;
            };
            while let Some(asked) = others.recv().await {
                let opened = open(asked.window, &tokio, cx).await;
                if quitting.get() {
                    return;
                }
                // Fails if it no longer waits.
                let _ = asked.answer.send(opened.map_err(|err| format!("{err:#}")));
            }
        })
        .detach();
    });
    Ok(())
}

fn runtime() -> Result<Runtime> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?;
    Ok(runtime)
}

async fn open(args: Args, tokio: &Handle, cx: &AsyncApp) -> Result<()> {
    let options = WindowOptions {
        app_id: Some(args.class.unwrap_or_else(|| block_class(&args.block))),
        window_decorations: Some(WindowDecorations::Server),
        ..WindowOptions::default()
    };
    let block = Block {
        session: args.session,
        id: args.block,
    };
    let font_size = px(args.font_size);
    let family = font::family(args.font);
    let ends = {
        let _entered = tokio.enter();
        let server = Server::any(args.endpoints.iter().map(String::as_str));
        link::follow(server, block, FIRST_SIZE)
    };

    let opened = cx.open_window(options, move |window, cx| {
        cx.new(|cx| {
            let mut view = View::new(ends, family, font_size, window, cx).expect("a key encoder");
            view.listen(window, cx);
            view
        })
    });
    opened.await.context("opening a window")?;
    Ok(())
}
