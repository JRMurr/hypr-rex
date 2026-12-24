//! `rextile-term`: one Rex terminal block in a window of its own.

mod font;
mod link;
mod view;

use anyhow::{Context, Result};
use clap::Parser;
use gpui::{App, AppContext, WindowDecorations, WindowOptions, px};
use gpui_platform::application;
use rex_client::{Server, control::Block};
use rextile_wm::model::block_class;

use view::View;

/// Until the window has its size.
const FIRST_SIZE: link::Cells = (80, 24);

/// Rextile gives the programs it runs these as variables.
#[derive(Parser)]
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
    let server = Server::any(args.endpoints.iter().map(String::as_str));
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
    let family = args.font.map_or_else(font::default, Into::into);

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?;
    let ends = {
        let _entered = runtime.enter();
        link::follow(server, block, FIRST_SIZE)
    };

    application().run(move |cx: &mut App| {
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.spawn(async move |cx| {
            let opened = cx.open_window(options, move |window, cx| {
                cx.new(|cx| {
                    let mut view =
                        View::new(ends, family, font_size, window, cx).expect("a key encoder");
                    view.listen(window, cx);
                    view
                })
            });
            if let Err(err) = opened.await.context("opening a window") {
                eprintln!("rextile-term: {err:#}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
    Ok(())
}
