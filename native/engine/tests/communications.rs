//! Synthetic peers and samples. No devices, server or captured audio needed.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ed25519_dalek::SigningKey;
use invid_engine::{
    audio::{FrameSize, Gate, Mode, Settings, VoiceEncoder},
    groups::{Result, Scope},
    media::{Receiver, Sender},
    room::Room,
    voice::Mixer,
};
use std::time::{Duration, Instant};

fn pair(scope: Scope) -> Result<(Room, Room)> {
    let mut roster = Vec::new();
    for id in [1u8, 2] {
        let signing = SigningKey::from_bytes(&[id; 32]);
        roster.push(
            serde_json::json!({"device":B64.encode([id;16]),"user":id,"sender":id,
            "signingKey":B64.encode(signing.verifying_key().as_bytes())}),
        );
    }
    let make = |id: u8| {
        Room::new(
            scope,
            "test",
            "lobby",
            B64.encode([3; 32]),
            serde_json::from_value(serde_json::json!(roster))?,
            &B64.encode([id; 16]),
            vec![id; 32],
        )
    };
    let (mut a, mut b) = (make(1)?, make(2)?);
    let (welcome, confirmation) = a.welcome(&[b.package()?.unwrap()])?;
    assert_eq!(confirmation, b.accept(&welcome)?);
    Ok((a, b))
}

#[test]
fn text_authenticates_sender_and_rejects_replay() -> Result<()> {
    let (mut a, mut b) = pair(Scope::Text)?;
    let (group, device) = a.keys()?;
    let encrypted = group.send(device, b"hello")?;
    assert_eq!(
        b.open(&encrypted)?,
        (B64.encode([1; 16]), b"hello".to_vec())
    );
    assert!(b.open(&encrypted).is_err());
    Ok(())
}

#[test]
fn video_reassembles_and_dies_with_its_roster() -> Result<()> {
    let (mut a, mut b) = pair(Scope::Voice)?;
    let (group, device) = a.keys()?;
    let mut sender = Sender::new(group, device, 1, 3)?;
    let (group, device) = b.keys()?;
    let mut receiver = Receiver::new(group, device, 1, 3)?;
    let mut packets = Vec::new();
    sender.seal(&[7; 3000], 9000, true, |bytes| {
        packets.push(bytes.to_vec());
        Ok(())
    })?;
    let now = Instant::now();
    for packet in packets[1..].iter().rev() {
        assert!(receiver.receive(packet, now)?.is_none());
    }
    assert_eq!(
        receiver.receive(&packets[0], now)?.unwrap().payload,
        vec![7; 3000]
    );
    drop((a, b));
    assert!(sender.seal(&[1], 0, false, |_| Ok(())).is_err());
    assert!(receiver.receive(&packets[0], now).is_err());
    Ok(())
}

#[test]
fn speech_release_and_revocation_are_independent() {
    let mut gate = Gate::default();
    gate.authorise(true, false);
    gate.process(&mut [0.1; 240]);
    assert!(gate.activity.speaking);
    gate.process(&mut [0.; 8000]);
    assert!(gate.activity.open && !gate.activity.speaking);
    gate.authorise(false, false);
    let mut samples = [1.; 240];
    gate.process(&mut samples);
    assert!(!gate.activity.open && samples == [0.; 240]);
    gate.configure(Settings {
        mode: Mode::PushToTalk,
        push_release_ms: 50,
        ..Settings::default()
    });
    gate.authorise(true, true);
    gate.process(&mut [0.; 240]);
    assert!(gate.activity.open && !gate.activity.speaking);
    gate.authorise(true, false);
    gate.process(&mut [0.2; 2401]);
    assert!(!gate.eligible() && !gate.activity.speaking);
}

#[test]
fn automatic_floor_only_suppresses_steady_noise_when_enabled() {
    for automatic in [false, true] {
        let mut gate = Gate::default();
        gate.configure(Settings {
            automatic,
            ..Settings::default()
        });
        gate.authorise(true, false);
        // The floor settles after a second, then the 500 ms hold and the fade run out.
        for _ in 0..500 {
            gate.process(&mut [0.01; 240]);
        }
        assert_ne!(gate.activity.open, automatic);
        gate.process(&mut [0.1; 240]);
        assert!(gate.activity.speaking);
    }
}

#[test]
fn authenticated_mono_and_stereo_play_through_the_same_voice_stream() -> Result<()> {
    for size in [FrameSize::Five, FrameSize::Ten] {
        for mono_voice in [false, true] {
            for kind in [1, 2] {
                if kind == 2 && matches!(size, FrameSize::Five) {
                    continue;
                }
                let (mut a, mut b) = pair(Scope::Voice)?;
                let (group, device) = a.keys()?;
                let mut sender = Sender::new(group, device, 1, kind)?;
                let (group, device) = b.keys()?;
                let mut mixer = Mixer::new(group, device, &[1], size)?;
                mixer.mono_voice(mono_voice);
                let start = Instant::now();
                let mut clock = 0;
                let mut datagrams = Vec::new();
                for stereo in [false, true, false] {
                    let mut encoder = VoiceEncoder::with_channels(size, 128_000, stereo)?;
                    let channels = 1 + usize::from(stereo);
                    for _ in 0..5 {
                        let pcm: Vec<f32> = (0..size.samples() * channels)
                            .map(|i| {
                                let sample = clock as usize + i / channels;
                                if stereo && i % channels == 0 {
                                    0.
                                } else {
                                    (sample as f32 * 0.08).sin() * 0.5
                                }
                            })
                            .collect();
                        let mut packet = [0; 512];
                        let len = encoder.encode(&pcm, &mut packet)?;
                        let frame_ms = size.samples() / 48;
                        assert_eq!(len, 128_000 * frame_ms / 8_000);
                        assert_eq!(
                            opus::packet::get_nb_channels(&packet[..len])?,
                            if stereo {
                                opus::Channels::Stereo
                            } else {
                                opus::Channels::Mono
                            },
                        );
                        let arrival = start + Duration::from_millis(u64::from(clock) / 48);
                        sender.seal(&packet[..len], clock, false, |bytes| {
                            datagrams.push((arrival, bytes.to_vec()));
                            Ok(())
                        })?;
                        clock += size.samples() as u32;
                    }
                }
                let mut tampered = datagrams[0].1.clone();
                *tampered.last_mut().unwrap() ^= 0x01;
                assert!(mixer.receive(&tampered, start).is_err());
                let mut datagrams = datagrams.into_iter().peekable();
                let due = start + Duration::from_millis(25);
                let blocks_per_mode = 5 * size.samples() / 240;
                for (index, stereo) in [false, true, false].into_iter().enumerate() {
                    for block in 0..blocks_per_mode {
                        let offset = (index * blocks_per_mode + block) as u64 * 5;
                        let now = due + Duration::from_millis(offset);
                        while datagrams.peek().is_some_and(|(arrival, _)| *arrival <= now) {
                            let (arrival, bytes) = datagrams.next().unwrap();
                            mixer.receive(&bytes, arrival)?;
                        }
                        let out = mixer.render(now, 1., |_, _| {});
                        if block + 2 >= blocks_per_mode {
                            assert!(out.iter().any(|s| s.abs() > 0.01));
                            assert_eq!(
                                out.chunks_exact(2).any(|p| (p[0] - p[1]).abs() > 0.01),
                                stereo && (!mono_voice || kind == 2)
                            );
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn protected_device_opens_only_with_matching_id() -> Result<()> {
    use invid_engine::identity::{Protection::System, handle, signing_seed};
    use serde_json::json;
    let device = B64.encode([1; 16]);
    let created = handle(json!({"op":"create","device":device}))?;
    let mut req = json!({"device":device,"credential":created["credential"]});
    let key = SigningKey::from_bytes(signing_seed(&System, &req)?.as_slice().try_into()?);
    assert_eq!(
        created["ed25519"],
        B64.encode(key.verifying_key().as_bytes())
    );
    req["device"] = json!(B64.encode([2; 16]));
    assert!(signing_seed(&System, &req).is_err());
    Ok(())
}

#[test]
fn three_devices_rotate_to_a_new_roster_without_the_departing_device() -> Result<()> {
    // Two devices share an account, but each has a separate sender and credential.
    let make = |device: u8, generation: u8, members: &[u8]| {
        let roster = members
            .iter()
            .map(|&id| {
                let key = SigningKey::from_bytes(&[id; 32]);
                serde_json::json!({"device":B64.encode([id;16]),"user":if id==3 {2}else{id},
                "sender":id,"signingKey":B64.encode(key.verifying_key().as_bytes())})
            })
            .collect::<Vec<_>>();
        Room::new(
            Scope::Text,
            "server",
            "channel",
            B64.encode([generation; 32]),
            serde_json::from_value(serde_json::json!(roster))?,
            &B64.encode([device; 16]),
            vec![device; 32],
        )
    };
    let members = &[1, 2, 3];
    let mut creator = make(1, 10, members)?;
    let mut phone = make(2, 10, members)?;
    let mut laptop = make(3, 10, members)?;
    let (welcome, expected) =
        creator.welcome(&[phone.package()?.unwrap(), laptop.package()?.unwrap()])?;
    assert_eq!(phone.accept(&welcome)?, expected);
    assert_eq!(laptop.accept(&welcome)?, expected);
    let (group, device) = creator.keys()?;
    let before = group.send(device, b"before")?;
    assert_eq!(phone.open(&before)?.1, b"before");
    assert_eq!(laptop.open(&before)?.1, b"before");
    let mut next = make(1, 11, &[1, 3])?;
    let mut remaining = make(3, 11, &[1, 3])?;
    let (welcome, confirmation) = next.welcome(&[remaining.package()?.unwrap()])?;
    assert_ne!(confirmation, expected);
    assert_eq!(remaining.accept(&welcome)?, confirmation);
    let (group, device) = next.keys()?;
    let after = group.send(device, b"after")?;
    assert!(phone.open(&after).is_err());
    assert!(remaining.open(&before).is_err());
    assert_eq!(remaining.open(&after)?.1, b"after");
    Ok(())
}

fn roster(ids: &[u8]) -> serde_json::Value {
    serde_json::json!(
        ids.iter()
            .map(|&id| {
                let signing = SigningKey::from_bytes(&[id; 32]);
                serde_json::json!({"device":B64.encode([id;16]),"user":id,"sender":id,
                    "signingKey":B64.encode(signing.verifying_key().as_bytes())})
            })
            .collect::<Vec<_>>()
    )
}

fn member(ids: &[u8], id: u8) -> Result<Room> {
    Room::new(
        Scope::Voice,
        "test",
        "lobby",
        B64.encode([4; 32]),
        serde_json::from_value(roster(ids))?,
        &B64.encode([id; 16]),
        vec![id; 32],
    )
}

#[test]
fn a_bad_key_package_names_its_device_and_the_leader_can_retry() -> Result<()> {
    let mut leader = member(&[1, 2, 3], 1)?;
    let good = member(&[1, 2, 3], 2)?.package()?.unwrap();
    // Device 3 sends a package signed by device 2's key.
    let error = leader.welcome(&[good.clone(), good.clone()]).unwrap_err();
    let rejected = error
        .downcast_ref::<invid_engine::room::Rejected>()
        .expect("names the device");
    assert_eq!(rejected.0, B64.encode([3; 16]));
    // Junk is attributed the same way.
    let mut leader = member(&[1, 2, 3], 1)?;
    let error = leader.welcome(&[good, "AAAA".into()]).unwrap_err();
    assert_eq!(
        error
            .downcast_ref::<invid_engine::room::Rejected>()
            .unwrap()
            .0,
        B64.encode([3; 16])
    );
    Ok(())
}

#[test]
fn a_roster_with_the_wrong_key_for_this_device_is_refused() -> Result<()> {
    let mut members = roster(&[1, 2]);
    members[1]["signingKey"] = members[0]["signingKey"].clone();
    let error = Room::new(
        Scope::Voice,
        "test",
        "lobby",
        B64.encode([4; 32]),
        serde_json::from_value(members)?,
        &B64.encode([2; 16]),
        vec![2; 32],
    )
    .err()
    .expect("refused");
    assert_eq!(error.to_string(), "local key mismatch");
    Ok(())
}
