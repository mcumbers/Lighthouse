//! Render a theme with a config's state to a PNG, without a device. Handy for theme work.
//!
//! cargo run --release -p lighthoused --example render_theme -- \
//!     [--config config/default.json] [--theme themes/default/index.html] \
//!     [--page N | --offset N] [--hold mix] [--out frame.png]
//!
//! `--hold` presses a control (and keeps it held) before rendering, e.g. `--hold mix` when Mix
//! is bound to Alternate (hold). Actions with real effects are never pressed.

use lighthouse_actions::config::Config;
use lighthouse_actions::local::LocalModule;
use lighthouse_actions::{ActionModule, Host};
use lighthouse_core::input::{Button, Dial, InputEvent};
use lighthouse_core::render::Renderer;
use lighthouse_core::theme::Theme;
use lighthouse_render_blitz::BlitzRenderer;
use lighthouse_system::SystemModule;
use lighthouse_system::macros::MacroModule;
use std::path::PathBuf;
use std::time::Duration;

fn button(id: &str) -> anyhow::Result<Button> {
    let dial = |n: &str| Dial::new(n.parse().unwrap_or(0)).ok_or_else(|| anyhow::anyhow!("bad control {id}"));
    Ok(match id {
        "mix" => Button::Mix,
        "page_left" => Button::PageLeft,
        "page_right" => Button::PageRight,
        _ if id.starts_with("mute") => Button::Mute(dial(&id[4..])?),
        _ if id.starts_with("dial") => Button::DialPress(dial(&id[4..])?),
        _ => anyhow::bail!("unknown control {id}"),
    })
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let (mut config, mut theme, mut out) =
        (root.join("config/default.json"), root.join("themes/default/index.html"), PathBuf::from("frame.png"));
    let (mut page, mut hold, mut offset) = (1usize, None, None::<usize>);
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--config" => config = it.next().unwrap().into(),
            "--theme" => theme = it.next().unwrap().into(),
            "--out" => out = it.next().unwrap().into(),
            "--page" => page = it.next().unwrap().parse()?,
            "--offset" => offset = Some(it.next().unwrap().parse()?),
            "--hold" => hold = Some(it.next().unwrap()),
            other => anyhow::bail!("unknown argument {other}"),
        }
    }

    let config = Config::load(&config)?;
    let modules: Vec<Box<dyn ActionModule>> =
        vec![Box::new(LocalModule::new()), Box::new(SystemModule::new()), Box::new(MacroModule::new(config.macros.clone()))];
    let (mut host, mut rx) = Host::start(&config, modules)?;
    for p in host.problems() {
        eprintln!("config problem: {p}");
    }
    for _ in 1..page {
        host.input(InputEvent::ButtonDown(Button::PageRight));
        host.input(InputEvent::ButtonUp(Button::PageRight));
    }
    if let Some(o) = offset {
        host.scroll_to(o);
    }
    if let Some(h) = hold {
        host.input(InputEvent::ButtonDown(button(&h)?));
    }
    // Let modules report their initial state (and the system module poll once).
    let deadline = tokio::time::Instant::now() + Duration::from_millis(600);
    while let Ok(Some(ev)) = tokio::time::timeout_at(deadline, rx.recv()).await {
        host.apply(ev);
    }

    let bound = Theme::load(&theme)?.bind(&host.theme_state());
    if !bound.missing.is_empty() {
        eprintln!("theme uses state the host doesn't provide: {:?}", bound.missing);
    }
    let frame = BlitzRenderer::new().render(&bound.html, 800, 480)?;
    let img = image::RgbImage::from_raw(800, 480, frame.rgb).expect("frame size");
    img.save(&out)?;
    println!("wrote {}", out.display());
    host.shutdown().await;
    Ok(())
}
