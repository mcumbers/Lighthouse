//! Mackie Control mode end to end, with a simulated DAW: the fixed layout through a real host.

use lighthouse_actions::Host;
use lighthouse_actions::config::{Config, Mode};
use lighthouse_core::input::{Button, Dial, InputEvent, Light, Rgb};
use lighthouse_core::theme::Value;
use lighthouse_mackie::{Link, mackie_config, protocol};
use std::time::Duration;

fn lcd(offset: u8, text: &str) -> Vec<u8> {
    let mut m = vec![0xF0, 0, 0, 0x66, 0x14, 0x12, offset];
    m.extend_from_slice(text.as_bytes());
    m.push(0xF7);
    m
}

async fn settle(host: &mut Host, rx: &mut tokio::sync::mpsc::UnboundedReceiver<lighthouse_actions::ModuleEvent>) {
    while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(50), rx.recv()).await {
        host.apply(ev);
    }
}

#[tokio::test]
async fn the_daw_drives_the_screen_and_the_knobs_drive_the_daw() {
    let mut base = Config::parse(r#"{ "version": 3, "mode": "mackie" }"#).unwrap();
    base.mode = Mode::Mackie;
    let cfg = mackie_config(&base);
    let (link, daw) = Link::simulated();
    let (mut host, mut rx) = Host::start(&cfg, vec![link.module()]).unwrap();
    settle(&mut host, &mut rx).await;
    assert!(host.problems().is_empty(), "{:?}", host.problems());
    assert_eq!(host.theme_state()["cards.count"], Value::from(4));
    assert_eq!(host.theme_state()["card1.data.connected"], Value::from(false));

    // The handshake, then track names, a fader, a meter and lights.
    daw.send(&[0xF0, 0, 0, 0x66, 0x14, 0x00, 0xF7]);
    assert_eq!(daw.received(), vec![protocol::connection_query()]);
    daw.send(&lcd(0, "Kick   Snare  Vox    "));
    daw.send(&[0xE2, 0x00, 0x60]);
    daw.send(&[0xD0, 0x29]);
    daw.send(&[0x90, 0x02, 0x7F]);
    daw.send(&[0x90, 0x0A, 0x7F]);
    daw.send(&[0x90, 0x11, 0x7F]);
    settle(&mut host, &mut rx).await;
    let s = host.theme_state();
    assert_eq!(s["card1.label"], Value::from("Kick"));
    assert_eq!(s["card3.label"], Value::from("Vox"));
    assert_eq!(s["card3.value"], Value::from(75), "fader at 3/4");
    assert_eq!(s["card3.data.meter"], Value::from(75), "meter level 9 of 12");
    assert_eq!((&s["card3.data.rec"], &s["card3.data.solo"]), (&Value::from(true), &Value::from(true)));
    assert_eq!(s["card2.data.muted"], Value::from(true));
    assert_eq!(s["card2.muted"], Value::from(true), "the card shows muted too");
    assert_eq!(s["card4.data.present"], Value::from(false), "no track on strip 4");
    assert!(host.lights().contains(&(Light::Mute(Dial::new(2).unwrap()), Rgb(230, 30, 40))), "strip 2's mute is lit red");

    // Knob 1 turns strip 1's fader, touching it first.
    host.input(InputEvent::DialTurned { dial: Dial::new(1).unwrap(), delta: 2 });
    settle(&mut host, &mut rx).await;
    let sent = daw.received();
    assert_eq!(sent[0], protocol::button(protocol::note::FADER_TOUCH, true).to_vec());
    assert_eq!(sent[1][0], 0xE0, "then the fader moves: {sent:?}");
    // ...and lets go of it shortly after.
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(daw.received(), vec![protocol::button(protocol::note::FADER_TOUCH, false).to_vec()]);

    // Knob 2's press solos strip 2; button 3 mutes strip 3.
    host.input(InputEvent::ButtonDown(Button::DialPress(Dial::new(2).unwrap())));
    host.input(InputEvent::ButtonUp(Button::DialPress(Dial::new(2).unwrap())));
    host.input(InputEvent::ButtonDown(Button::Mute(Dial::new(3).unwrap())));
    host.input(InputEvent::ButtonUp(Button::Mute(Dial::new(3).unwrap())));
    settle(&mut host, &mut rx).await;
    assert_eq!(
        daw.received(),
        vec![
            protocol::button(protocol::note::SOLO + 1, true).to_vec(),
            protocol::button(protocol::note::SOLO + 1, false).to_vec(),
            protocol::button(protocol::note::MUTE + 2, true).to_vec(),
            protocol::button(protocol::note::MUTE + 2, false).to_vec(),
        ]
    );

    // Page right shifts the DAW's strips by four.
    host.input(InputEvent::ButtonDown(Button::PageRight));
    host.input(InputEvent::ButtonUp(Button::PageRight));
    settle(&mut host, &mut rx).await;
    let shifts: Vec<_> = daw.received().into_iter().filter(|m| m[2] == 0x7F).collect();
    assert_eq!(shifts, vec![protocol::button(protocol::note::CHANNEL_RIGHT, true).to_vec(); 4]);
    host.shutdown().await;
}
