//! Hardware check: which physical button does each beacn-lib light target illuminate?
//!
//! Result on a Mix Create (2026-11-27): Dial1-4 light the mute buttons under the knobs (the
//! knobs themselves have no LEDs); Mix, Left and Right light the buttons they name.
//!
//! Lights one target at a time in orange for a few seconds, with its name shown on screen,
//! then turns everything off and releases the device cleanly.
//!
//! cargo run --release -p lighthoused --example light_test

use lighthouse_beacn::MixCreate;
use lighthouse_core::device::Controller;
use lighthouse_core::input::{Dial, Light, Rgb};
use lighthouse_core::render::Renderer;
use lighthouse_render_blitz::BlitzRenderer;
use std::time::Duration;

const HOLD: Duration = Duration::from_secs(4);

fn screen(step: &str, target: &str, note: &str) -> String {
    format!(
        r#"<html><body style="margin:0;width:800px;height:480px;background:#111;color:#fff;
        font-family:'Segoe UI',Arial,sans-serif;display:flex;flex-direction:column;
        align-items:center;justify-content:center;gap:18px">
        <div style="font-size:22px;color:#999">{step}</div>
        <div style="font-size:44px;font-weight:700;color:#ff8c1a">{target}</div>
        <div style="font-size:20px;color:#ccc">{note}</div>
        </body></html>"#
    )
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let (dev, _events) = MixCreate::open().await?;
    let (w, h) = dev.display_size();
    let mut renderer = BlitzRenderer::new();

    let dial = |n| Dial::new(n).unwrap();
    let targets = [
        (Light::Mute(dial(1)), "ButtonLighting::Dial1 (mute 1)"),
        (Light::Mute(dial(2)), "ButtonLighting::Dial2 (mute 2)"),
        (Light::Mute(dial(3)), "ButtonLighting::Dial3 (mute 3)"),
        (Light::Mute(dial(4)), "ButtonLighting::Dial4 (mute 4)"),
        (Light::Mix, "ButtonLighting::Mix"),
        (Light::PageLeft, "ButtonLighting::Left"),
        (Light::PageRight, "ButtonLighting::Right"),
    ];

    for (light, _) in &targets {
        dev.set_light(*light, Rgb::OFF).await?;
    }

    for (i, (light, name)) in targets.iter().enumerate() {
        let html = screen(
            &format!("Light {} of {}", i + 1, targets.len()),
            name,
            "Which button is glowing orange?",
        );
        let frame = renderer.render(&html, w, h)?;
        dev.draw_jpeg(frame.full_rect(), frame.encode_jpeg(frame.full_rect(), 85)?).await?;
        dev.set_light(*light, Rgb(255, 140, 0)).await?;
        println!("{:>2}s  lit {name}", i as u64 * HOLD.as_secs());
        tokio::time::sleep(HOLD).await;
        dev.set_light(*light, Rgb::OFF).await?;
    }

    let frame = renderer.render(&screen("Done", "All lights off", "Releasing the device"), w, h)?;
    dev.draw_jpeg(frame.full_rect(), frame.encode_jpeg(frame.full_rect(), 85)?).await?;
    tokio::time::sleep(Duration::from_secs(1)).await;
    dev.shutdown().await?;
    println!("done");
    Ok(())
}
