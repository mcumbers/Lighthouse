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
    daw.send(&[0x90, 0x02, 0x7F]);
    daw.send(&[0x90, 0x0A, 0x7F]);
    daw.send(&[0x90, 0x11, 0x7F]);
    settle(&mut host, &mut rx).await;
    let s = host.theme_state();
    assert_eq!(s["card1.label"], Value::from("Kick"));
    assert_eq!(s["card3.label"], Value::from("Vox"));
    assert_eq!(s["card3.value"], Value::from(75), "fader at 3/4");
    assert_eq!(s["card3.data.meter"], Value::from(0), "no meter yet");
    assert_eq!((&s["card3.data.rec"], &s["card3.data.solo"]), (&Value::from(true), &Value::from(true)));
    assert_eq!(s["card2.data.muted"], Value::from(true));
    assert_eq!(s["card2.muted"], Value::from(true), "the card shows muted too");
    assert_eq!(s["card4.data.present"], Value::from(false), "no track on strip 4");
    assert!(host.lights().contains(&(Light::Mute(Dial::new(2).unwrap()), Rgb(230, 30, 40))), "strip 2's mute is lit red");

    // A meter (level 9 of 12, 75%) eases up on screen within a few frames. (Falling back
    // when the DAW stops sending is the surface's tests' job.)
    daw.send(&[0xD0, 0x29]);
    let deadline = tokio::time::Instant::now() + Duration::from_millis(250);
    while let Ok(Ok(Some(ev))) = tokio::time::timeout_at(deadline, async { Ok::<_, ()>(rx.recv().await) }).await {
        host.apply(ev);
    }
    let rising = host.theme_state()["card3.data.meter"].clone();
    assert!(matches!(rising, Value::Number(n) if n > 40.0 && n <= 75.0), "meter on its way up: {rising:?}");
    settle(&mut host, &mut rx).await;

    daw.send(&lcd(56, " 0.0dB -6.0dB"));
    settle(&mut host, &mut rx).await;

    // Knob 1 turns strip 1's fader, touching it first.
    host.input(InputEvent::DialTurned { dial: Dial::new(1).unwrap(), delta: 2 });
    settle(&mut host, &mut rx).await;
    let sent = daw.received();
    assert_eq!(sent[0], protocol::button(protocol::note::FADER_TOUCH, true).to_vec());
    assert_eq!(sent[1][0], 0xE0, "then the fader moves: {sent:?}");
    // Logic shows the value over the names meanwhile ("Volume" and a blank), and over the
    // neighbour's value line...
    daw.send(&lcd(0, "Volume        "));
    daw.send(&lcd(56, " 1.2dB       "));
    // ...lets go of the fader shortly after...
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(daw.received(), vec![protocol::button(protocol::note::FADER_TOUCH, false).to_vec()]);
    // ...and keeps the value up a while longer before putting the names back.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    settle(&mut host, &mut rx).await;
    let s = host.theme_state();
    assert_eq!((&s["card1.label"], &s["card2.label"]), (&Value::from("Kick"), &Value::from("Snare")), "names held");
    assert_eq!((&s["card1.text"], &s["card2.text"]), (&Value::from("1.2dB"), &Value::from("-6.0dB")), "only the turned strip's value moves");
    daw.send(&lcd(0, "Kick   Snare  "));
    tokio::time::sleep(Duration::from_millis(2500)).await;
    settle(&mut host, &mut rx).await;
    assert_eq!(host.theme_state()["card2.label"], Value::from("Snare"));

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

    // Page right first shows strips 5-8, without asking the DAW...
    daw.send(&lcd(28, "Pad    Keys   FX     Out    "));
    let page = |host: &mut Host, b: Button| {
        host.input(InputEvent::ButtonDown(b));
        host.input(InputEvent::ButtonUp(b));
    };
    page(&mut host, Button::PageRight);
    settle(&mut host, &mut rx).await;
    assert!(daw.received().is_empty());
    let s = host.theme_state();
    assert_eq!((&s["card1.label"], &s["card4.label"]), (&Value::from("Pad"), &Value::from("Out")));
    // ...and knob 1 now turns strip 5.
    host.input(InputEvent::DialTurned { dial: Dial::new(1).unwrap(), delta: 1 });
    settle(&mut host, &mut rx).await;
    assert_eq!(daw.received()[1][0], 0xE4, "strip 5's fader");
    // Then it moves the DAW's tracks by four, staying on strips 5-8.
    page(&mut host, Button::PageRight);
    settle(&mut host, &mut rx).await;
    let shifts: Vec<_> = daw.received().into_iter().filter(|m| m[2] == 0x7F && m[1] != protocol::note::FADER_TOUCH + 4).collect();
    assert_eq!(shifts, vec![protocol::button(protocol::note::CHANNEL_RIGHT, true).to_vec(); 4]);
    // Page left mirrors it: back to strips 1-4 first, then the DAW.
    page(&mut host, Button::PageLeft);
    settle(&mut host, &mut rx).await;
    assert_eq!(host.theme_state()["card1.label"], Value::from("Kick"));
    page(&mut host, Button::PageLeft);
    settle(&mut host, &mut rx).await;
    let back: Vec<_> = daw.received().into_iter().filter(|m| m[2] == 0x7F && m[1] != protocol::note::FADER_TOUCH + 4).collect();
    assert_eq!(back, vec![protocol::button(protocol::note::CHANNEL_LEFT, true).to_vec(); 4]);
    host.shutdown().await;
}
