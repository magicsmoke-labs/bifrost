//! Comprehensive real-TCP/WebSocket (`127.0.0.1:0`) multi-node integration tests for Bifrost.

use bifrost_core::clipboard::{compute_rgba_pixel_hash, ClipboardMime, ClipboardTracker};
use bifrost_core::crypto::sha256_hex;
use bifrost_core::mesh::{MeshEvent, PeerInfo};
use bifrost_core::protocol::PlatformKind;
use bifrost_tests::{
    assert_file_sha256, assert_no_part_files, encode_minimal_png_rgba, init_test_tracing,
    wait_for_peer_count, wait_for_peer_ids, wait_for_peer_presence, write_deterministic_file,
    TestNode,
};
use std::collections::HashSet;
use std::time::Duration;
use tempfile::TempDir;
use tokio::time::{sleep, timeout_at, Instant};

const TEST_PSK: &str = "bifrost-integration-test-psk-2026";
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

/// Helper to spin up the standard 3-node topology (`win-hub` + `linux-peer` + `android-peer`)
/// and wait until all 3 nodes see each other's presence.
async fn start_three_node_mesh() -> (TestNode, TestNode, TestNode) {
    let win_hub = TestNode::start_hub(
        "win-hub",
        "Windows Workstation",
        PlatformKind::Windows,
        TEST_PSK,
        vec![],
    )
    .await
    .expect("failed to start win-hub");

    let hub_url = win_hub.ws_url();

    let linux_peer = TestNode::start_client(
        "linux-peer",
        "Linux Laptop",
        PlatformKind::Linux,
        TEST_PSK,
        vec![hub_url.clone()],
    )
    .await
    .expect("failed to start linux-peer");

    let android_peer = TestNode::start_client(
        "android-peer",
        "Pixel 9 Pro",
        PlatformKind::Android,
        TEST_PSK,
        vec![hub_url],
    )
    .await
    .expect("failed to start android-peer");

    // Wait for full 3-node presence visibility across all nodes.
    let (hub_res, linux_res, android_res) = tokio::join!(
        wait_for_peer_ids(
            &win_hub.handle,
            &["linux-peer", "android-peer"],
            DEFAULT_TIMEOUT
        ),
        wait_for_peer_ids(
            &linux_peer.handle,
            &["win-hub", "android-peer"],
            DEFAULT_TIMEOUT
        ),
        wait_for_peer_ids(
            &android_peer.handle,
            &["win-hub", "linux-peer"],
            DEFAULT_TIMEOUT
        ),
    );
    hub_res.expect("win-hub did not discover both peers");
    linux_res.expect("linux-peer did not discover both peers");
    android_res.expect("android-peer did not discover both peers");

    (win_hub, linux_peer, android_peer)
}

#[tokio::test]
async fn test_three_node_auth_presence_and_wrong_psk_rejected() {
    init_test_tracing();

    let (mut win_hub, mut linux_peer, android_peer) = start_three_node_mesh().await;

    // Verify initial platform metadata across all 3 legitimate nodes.
    let hub_peers = win_hub.handle.connected_peers().await;
    assert_eq!(hub_peers.len(), 2);
    assert!(hub_peers
        .iter()
        .any(|p| p.device_id == "linux-peer" && p.platform == PlatformKind::Linux));
    assert!(hub_peers
        .iter()
        .any(|p| p.device_id == "android-peer" && p.platform == PlatformKind::Android));

    let linux_peers = linux_peer.handle.connected_peers().await;
    assert_eq!(linux_peers.len(), 2);
    assert!(linux_peers
        .iter()
        .any(|p| p.device_id == "win-hub" && p.platform == PlatformKind::Windows));
    assert!(linux_peers
        .iter()
        .any(|p| p.device_id == "android-peer" && p.platform == PlatformKind::Android));

    // Drain any initial handshake presence events before broadcasting battery update.
    win_hub.drain_events();
    linux_peer.drain_events();

    // Update Android battery telemetry (84%, charging = true) and verify both desktop nodes receive it.
    android_peer
        .handle
        .update_local_battery(Some(84), Some(true), true)
        .await
        .expect("update_local_battery failed");

    let match_android_battery = |ev: &MeshEvent| match ev {
        MeshEvent::PeerPresenceUpdated(info)
            if info.device_id == "android-peer"
                && info.battery_percent == Some(84)
                && info.is_charging == Some(true) =>
        {
            Some(info.clone())
        }
        _ => None,
    };

    let (hub_ev, linux_ev) = tokio::join!(
        win_hub.wait_event(DEFAULT_TIMEOUT, match_android_battery),
        linux_peer.wait_event(DEFAULT_TIMEOUT, match_android_battery),
    );
    let hub_info: PeerInfo = hub_ev.expect("win-hub did not receive Android battery PresenceUpdate");
    let linux_info: PeerInfo =
        linux_ev.expect("linux-peer did not receive Android battery PresenceUpdate");
    assert_eq!(hub_info.battery_percent, Some(84));
    assert_eq!(hub_info.is_charging, Some(true));
    assert_eq!(linux_info.battery_percent, Some(84));
    assert_eq!(linux_info.is_charging, Some(true));

    // Verify stored peer table also reflects updated battery telemetry.
    wait_for_peer_presence(&win_hub.handle, "android-peer", DEFAULT_TIMEOUT, |p| {
        p.battery_percent == Some(84) && p.is_charging == Some(true)
    })
    .await
    .expect("win-hub peer table missing updated battery");
    wait_for_peer_presence(&linux_peer.handle, "android-peer", DEFAULT_TIMEOUT, |p| {
        p.battery_percent == Some(84) && p.is_charging == Some(true)
    })
    .await
    .expect("linux-peer peer table missing updated battery");

    // Spawn a 4th rogue node with the wrong PSK and verify authentication is strictly rejected.
    let rogue_peer = TestNode::start_client(
        "rogue-peer",
        "Unauthorized Device",
        PlatformKind::Linux,
        "wrong-pairing-key-9999",
        vec![win_hub.ws_url()],
    )
    .await
    .expect("failed to start rogue-peer");

    // Allow enough time for multiple connection & handshake rejection attempts.
    sleep(Duration::from_millis(600)).await;

    assert!(
        rogue_peer.handle.connected_peers().await.is_empty(),
        "rogue-peer must have 0 connected peers after wrong PSK rejection"
    );

    for (name, handle) in [
        ("win-hub", &win_hub.handle),
        ("linux-peer", &linux_peer.handle),
        ("android-peer", &android_peer.handle),
    ] {
        let peers = handle.connected_peers().await;
        assert_eq!(
            peers.len(),
            2,
            "{name} should still have exactly 2 legitimate peers"
        );
        assert!(
            !peers.iter().any(|p| p.device_id == "rogue-peer"),
            "{name} must NEVER admit rogue-peer into connected_peers()"
        );
    }

    rogue_peer.shutdown().await;
    android_peer.shutdown().await;
    linux_peer.shutdown().await;
    win_hub.shutdown().await;
}

#[tokio::test]
async fn test_three_node_bidirectional_clipboard_text_and_png() {
    init_test_tracing();

    let (mut win_hub, mut linux_peer, mut android_peer) = start_three_node_mesh().await;
    win_hub.drain_events();
    linux_peer.drain_events();
    android_peer.drain_events();

    // 1. UTF-8 text copied on android-peer arrives identically on win-hub and linux-peer.
    let text_bytes = "Bifrost 🌈 clipboard sync — café 日本語 🚀".as_bytes().to_vec();
    let expected_text_hash = sha256_hex(&text_bytes);

    let published = android_peer
        .handle
        .publish_local_clipboard(ClipboardMime::PlainText, text_bytes.clone())
        .await
        .expect("android publish_local_clipboard failed");
    assert!(published, "first local clipboard publish must return true");

    let extract_clip = |ev: &MeshEvent| match ev {
        MeshEvent::ClipboardReceived(payload) => Some(payload.clone()),
        _ => None,
    };

    let (hub_text, linux_text) = tokio::join!(
        win_hub.wait_event(DEFAULT_TIMEOUT, extract_clip),
        linux_peer.wait_event(DEFAULT_TIMEOUT, extract_clip),
    );
    let hub_text = hub_text.expect("win-hub did not receive text clipboard");
    let linux_text = linux_text.expect("linux-peer did not receive text clipboard");

    for payload in [&hub_text, &linux_text] {
        assert_eq!(payload.mime, ClipboardMime::PlainText);
        assert_eq!(payload.bytes, text_bytes);
        assert_eq!(payload.sha256_hex, expected_text_hash);
    }

    // 2. PNG image copied on linux-peer arrives identically on win-hub and android-peer.
    let rgba_pixels: Vec<u8> = vec![
        255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255, // row 0
        128, 64, 32, 255, 32, 64, 128, 255, 10, 20, 30, 255, 200, 150, 100, 255, // row 1
    ];
    let png_bytes = encode_minimal_png_rgba(4, 2, &rgba_pixels, None);
    let expected_png_hash = sha256_hex(&png_bytes);

    let published_png = linux_peer
        .handle
        .publish_local_clipboard(ClipboardMime::ImagePng, png_bytes.clone())
        .await
        .expect("linux publish_local_clipboard PNG failed");
    assert!(published_png, "PNG clipboard publish must return true");

    let (hub_png, android_png) = tokio::join!(
        win_hub.wait_event(DEFAULT_TIMEOUT, extract_clip),
        android_peer.wait_event(DEFAULT_TIMEOUT, extract_clip),
    );
    let hub_png = hub_png.expect("win-hub did not receive PNG clipboard");
    let android_png = android_png.expect("android-peer did not receive PNG clipboard");

    for payload in [&hub_png, &android_png] {
        assert_eq!(payload.mime, ClipboardMime::ImagePng);
        assert_eq!(payload.bytes, png_bytes);
        assert_eq!(payload.sha256_hex, expected_png_hash);
    }

    android_peer.shutdown().await;
    linux_peer.shutdown().await;
    win_hub.shutdown().await;
}

#[tokio::test]
async fn test_strict_zero_clipboard_sync_loops() {
    init_test_tracing();

    let (mut win_hub, mut linux_peer, mut android_peer) = start_three_node_mesh().await;
    win_hub.drain_events();
    linux_peer.drain_events();
    android_peer.drain_events();

    let extract_clip = |ev: &MeshEvent| match ev {
        MeshEvent::ClipboardReceived(payload) => Some(payload.clone()),
        _ => None,
    };
    let is_clipboard_event = |ev: &MeshEvent| matches!(ev, MeshEvent::ClipboardReceived(_));

    // --- Phase A: Exact-byte OS clipboard echo suppression ---
    let text_bytes = b"Strict zero-loop clipboard test payload".to_vec();
    let published = win_hub
        .handle
        .publish_local_clipboard(ClipboardMime::PlainText, text_bytes.clone())
        .await
        .expect("win-hub publish failed");
    assert!(published);

    let (linux_recv, android_recv) = tokio::join!(
        linux_peer.wait_event(DEFAULT_TIMEOUT, extract_clip),
        android_peer.wait_event(DEFAULT_TIMEOUT, extract_clip),
    );
    let linux_recv = linux_recv.expect("linux-peer did not receive text update");
    let android_recv = android_recv.expect("android-peer did not receive text update");
    assert_eq!(linux_recv.bytes, text_bytes);
    assert_eq!(android_recv.bytes, text_bytes);

    // Immediately simulate OS clipboard listener echo callbacks on both peers.
    let linux_echo = linux_peer
        .handle
        .publish_local_clipboard(linux_recv.mime, linux_recv.bytes.clone())
        .await
        .expect("linux echo publish call failed");
    let android_echo = android_peer
        .handle
        .publish_local_clipboard(android_recv.mime, android_recv.bytes.clone())
        .await
        .expect("android echo publish call failed");
    assert!(
        !linux_echo,
        "linux-peer exact-byte echo MUST be suppressed (Ok(false))"
    );
    assert!(
        !android_echo,
        "android-peer exact-byte echo MUST be suppressed (Ok(false))"
    );

    let lamport_hub_before = win_hub.handle.current_lamport();
    let lamport_linux_before = linux_peer.handle.current_lamport();
    let lamport_android_before = android_peer.handle.current_lamport();

    let quiet_window = Duration::from_millis(400);
    let (q_hub, q_linux, q_android) = tokio::join!(
        win_hub.assert_no_event(quiet_window, is_clipboard_event),
        linux_peer.assert_no_event(quiet_window, is_clipboard_event),
        android_peer.assert_no_event(quiet_window, is_clipboard_event),
    );
    q_hub.expect("unexpected ClipboardReceived loop on win-hub (exact echo)");
    q_linux.expect("unexpected ClipboardReceived loop on linux-peer (exact echo)");
    q_android.expect("unexpected ClipboardReceived loop on android-peer (exact echo)");

    assert_eq!(
        win_hub.handle.current_lamport(),
        lamport_hub_before,
        "win-hub Lamport clock drifted during quiet window"
    );
    assert_eq!(
        linux_peer.handle.current_lamport(),
        lamport_linux_before,
        "linux-peer Lamport clock drifted during quiet window"
    );
    assert_eq!(
        android_peer.handle.current_lamport(),
        lamport_android_before,
        "android-peer Lamport clock drifted during quiet window"
    );

    // --- Phase B: Re-encoded PNG + registered RGBA8 pixel alias hash echo suppression ---
    let rgba_2x2: [u8; 16] = [
        0xFF, 0x10, 0x20, 0xFF, 0x30, 0xFF, 0x40, 0xFF, // row 0
        0x50, 0x60, 0xFF, 0xFF, 0xAA, 0xBB, 0xCC, 0xFF, // row 1
    ];
    let pixel_alias = compute_rgba_pixel_hash(2, 2, &rgba_2x2);
    let png_original = encode_minimal_png_rgba(2, 2, &rgba_2x2, None);
    let png_reencoded = encode_minimal_png_rgba(2, 2, &rgba_2x2, Some("os-reencoded-png"));

    // Sanity-check that the two PNGs have distinct raw bytes & raw SHA-256 digests.
    assert_ne!(png_original, png_reencoded);
    assert_ne!(sha256_hex(&png_original), sha256_hex(&png_reencoded));

    let published_png = win_hub
        .handle
        .publish_local_clipboard(ClipboardMime::ImagePng, png_original.clone())
        .await
        .expect("win-hub PNG publish failed");
    assert!(published_png);

    let (linux_png, android_png) = tokio::join!(
        linux_peer.wait_event(DEFAULT_TIMEOUT, extract_clip),
        android_peer.wait_event(DEFAULT_TIMEOUT, extract_clip),
    );
    assert_eq!(
        linux_png.expect("linux-peer did not receive PNG").bytes,
        png_original
    );
    assert_eq!(
        android_png.expect("android-peer did not receive PNG").bytes,
        png_original
    );

    // Simulate OS clipboard adapters writing the PNG, registering the decoded RGBA8 pixel alias,
    // and then immediately receiving an OS clipboard callback with re-encoded PNG bytes.
    linux_peer
        .handle
        .register_clipboard_alias_hash(pixel_alias.clone())
        .await;
    android_peer
        .handle
        .register_clipboard_alias_hash(pixel_alias.clone())
        .await;

    let linux_png_echo = linux_peer
        .handle
        .publish_local_clipboard_with_alias(
            ClipboardMime::ImagePng,
            png_reencoded.clone(),
            Some(pixel_alias.clone()),
        )
        .await
        .expect("linux PNG alias echo call failed");
    let android_png_echo = android_peer
        .handle
        .publish_local_clipboard_with_alias(
            ClipboardMime::ImagePng,
            png_reencoded.clone(),
            Some(pixel_alias.clone()),
        )
        .await
        .expect("android PNG alias echo call failed");

    assert!(
        !linux_png_echo,
        "linux-peer re-encoded PNG echo MUST be suppressed via pixel alias hash (Ok(false))"
    );
    assert!(
        !android_png_echo,
        "android-peer re-encoded PNG echo MUST be suppressed via pixel alias hash (Ok(false))"
    );

    let lamport_hub_after_png = win_hub.handle.current_lamport();
    let lamport_linux_after_png = linux_peer.handle.current_lamport();
    let lamport_android_after_png = android_peer.handle.current_lamport();

    let (q_hub2, q_linux2, q_android2) = tokio::join!(
        win_hub.assert_no_event(quiet_window, is_clipboard_event),
        linux_peer.assert_no_event(quiet_window, is_clipboard_event),
        android_peer.assert_no_event(quiet_window, is_clipboard_event),
    );
    q_hub2.expect("unexpected ClipboardReceived loop on win-hub (PNG alias echo)");
    q_linux2.expect("unexpected ClipboardReceived loop on linux-peer (PNG alias echo)");
    q_android2.expect("unexpected ClipboardReceived loop on android-peer (PNG alias echo)");

    assert_eq!(
        win_hub.handle.current_lamport(),
        lamport_hub_after_png,
        "win-hub Lamport clock drifted after PNG alias echo"
    );
    assert_eq!(
        linux_peer.handle.current_lamport(),
        lamport_linux_after_png,
        "linux-peer Lamport clock drifted after PNG alias echo"
    );
    assert_eq!(
        android_peer.handle.current_lamport(),
        lamport_android_after_png,
        "android-peer Lamport clock drifted after PNG alias echo"
    );

    android_peer.shutdown().await;
    linux_peer.shutdown().await;
    win_hub.shutdown().await;
}

#[tokio::test]
async fn test_concurrent_clipboard_conflict_convergence() {
    init_test_tracing();

    // Part 1: Deterministic total-order verification on ClipboardTracker directly
    // when two conflicting updates have identical Lamport timestamps (origin_id breaks ties).
    {
        let mut tracker_a = ClipboardTracker::new("peer-a");
        let mut tracker_z = ClipboardTracker::new("peer-z");
        let (ts_a, payload_a) = tracker_a
            .on_local_change(ClipboardMime::PlainText, b"conflict-a".to_vec())
            .expect("peer-a local change must emit payload");
        let (ts_z, payload_z) = tracker_z
            .on_local_change(ClipboardMime::PlainText, b"conflict-z".to_vec())
            .expect("peer-z local change must emit payload");
        assert_eq!(ts_a, ts_z);

        // Hub 1 receives A then Z; Hub 2 receives Z then A. Both MUST converge on Z ("peer-z" > "peer-a").
        let mut hub_order_az = ClipboardTracker::new("hub-1");
        let r1 = hub_order_az
            .on_remote_update("peer-a", ts_a, &payload_a)
            .expect("remote A failed");
        assert!(r1.is_some());
        let r2 = hub_order_az
            .on_remote_update("peer-z", ts_z, &payload_z)
            .expect("remote Z failed");
        assert_eq!(r2.expect("Z must beat A").bytes, b"conflict-z");

        let mut hub_order_za = ClipboardTracker::new("hub-2");
        let s1 = hub_order_za
            .on_remote_update("peer-z", ts_z, &payload_z)
            .expect("remote Z failed");
        assert_eq!(s1.expect("Z applied first").bytes, b"conflict-z");
        let s2 = hub_order_za
            .on_remote_update("peer-a", ts_a, &payload_a)
            .expect("remote A failed");
        assert!(s2.is_none(), "stale/losing A must be rejected after Z");

        // Peer A must accept Z; Peer Z must reject A.
        let a_accepts_z = tracker_a
            .on_remote_update("peer-z", ts_z, &payload_z)
            .expect("peer-a remote Z failed");
        assert_eq!(a_accepts_z.expect("peer-a must converge to Z").bytes, b"conflict-z");
        let z_rejects_a = tracker_z
            .on_remote_update("peer-a", ts_a, &payload_a)
            .expect("peer-z remote A failed");
        assert!(z_rejects_a.is_none(), "peer-z must retain Z over A");

        assert_eq!(
            hub_order_az.current_state().map(|s| &s.sha256),
            hub_order_za.current_state().map(|s| &s.sha256)
        );
        assert_eq!(
            tracker_a.current_state().map(|s| &s.sha256),
            tracker_z.current_state().map(|s| &s.sha256)
        );
    }

    // Part 2: Live 3-node TCP/WebSocket concurrent conflict convergence.
    let mut hub_m = TestNode::start_hub(
        "hub-m",
        "Hub M",
        PlatformKind::Windows,
        TEST_PSK,
        vec![],
    )
    .await
    .expect("failed to start hub-m");

    let hub_url = hub_m.ws_url();

    let mut peer_a = TestNode::start_client(
        "peer-a",
        "Peer A",
        PlatformKind::Linux,
        TEST_PSK,
        vec![hub_url.clone()],
    )
    .await
    .expect("failed to start peer-a");

    let mut peer_z = TestNode::start_client(
        "peer-z",
        "Peer Z",
        PlatformKind::Android,
        TEST_PSK,
        vec![hub_url],
    )
    .await
    .expect("failed to start peer-z");

    let (r_m, r_a, r_z) = tokio::join!(
        wait_for_peer_ids(&hub_m.handle, &["peer-a", "peer-z"], DEFAULT_TIMEOUT),
        wait_for_peer_ids(&peer_a.handle, &["hub-m", "peer-z"], DEFAULT_TIMEOUT),
        wait_for_peer_ids(&peer_z.handle, &["hub-m", "peer-a"], DEFAULT_TIMEOUT),
    );
    r_m.expect("hub-m missing peers");
    r_a.expect("peer-a missing peers");
    r_z.expect("peer-z missing peers");

    hub_m.drain_events();
    peer_a.drain_events();
    peer_z.drain_events();

    // Establish an identical baseline across all 3 nodes so clocks start synchronized.
    let baseline = b"baseline-clipboard-state".to_vec();
    assert!(hub_m
        .handle
        .publish_local_clipboard(ClipboardMime::PlainText, baseline.clone())
        .await
        .expect("baseline publish failed"));

    let extract_clip = |ev: &MeshEvent| match ev {
        MeshEvent::ClipboardReceived(p) => Some(p.bytes.clone()),
        _ => None,
    };
    let (ba, bz) = tokio::join!(
        peer_a.wait_event(DEFAULT_TIMEOUT, extract_clip),
        peer_z.wait_event(DEFAULT_TIMEOUT, extract_clip),
    );
    assert_eq!(ba.expect("peer-a missed baseline"), baseline);
    assert_eq!(bz.expect("peer-z missed baseline"), baseline);

    // Concurrently publish conflicting clipboard values from peer-a and peer-z.
    let val_a = b"concurrent-value-from-peer-a".to_vec();
    let val_z = b"concurrent-value-from-peer-z".to_vec();

    let (pub_a, pub_z) = tokio::join!(
        peer_a
            .handle
            .publish_local_clipboard(ClipboardMime::PlainText, val_a.clone()),
        peer_z
            .handle
            .publish_local_clipboard(ClipboardMime::PlainText, val_z.clone()),
    );
    assert!(pub_a.expect("peer-a conflict publish failed"));
    assert!(pub_z.expect("peer-z conflict publish failed"));

    let ts_a_after_pub = peer_a.handle.current_lamport();
    let ts_z_after_pub = peer_z.handle.current_lamport();

    // Drain all ClipboardReceived events across a convergence window on all 3 nodes.
    async fn collect_last_clipboard(
        node: &mut TestNode,
        initial: Option<Vec<u8>>,
        window: Duration,
    ) -> Option<Vec<u8>> {
        let mut latest = initial;
        let deadline = Instant::now() + window;
        loop {
            match timeout_at(deadline, node.events.recv()).await {
                Ok(Ok(MeshEvent::ClipboardReceived(payload))) => {
                    latest = Some(payload.bytes);
                }
                Ok(Ok(_)) => continue,
                Ok(Err(_)) | Err(_) => break,
            }
        }
        latest
    }

    let settle_window = Duration::from_millis(600);
    let (final_m, final_a, final_z) = tokio::join!(
        collect_last_clipboard(&mut hub_m, Some(baseline.clone()), settle_window),
        collect_last_clipboard(&mut peer_a, Some(val_a.clone()), settle_window),
        collect_last_clipboard(&mut peer_z, Some(val_z.clone()), settle_window),
    );

    let final_m = final_m.expect("hub-m must have a converged clipboard value");
    let final_a = final_a.expect("peer-a must have a converged clipboard value");
    let final_z = final_z.expect("peer-z must have a converged clipboard value");

    assert!(
        final_m == val_a || final_m == val_z,
        "hub-m must converge to one of the two conflicting values"
    );
    assert_eq!(
        final_m, final_a,
        "hub-m and peer-a MUST converge to identical clipboard state"
    );
    assert_eq!(
        final_a, final_z,
        "peer-a and peer-z MUST converge to identical clipboard state"
    );

    // When both peers published at the exact same Lamport clock, "peer-z" > "peer-a" must win.
    if ts_a_after_pub == ts_z_after_pub {
        assert_eq!(
            final_m, val_z,
            "with equal Lamport timestamps, lexicographically greater origin_id ('peer-z') must win"
        );
    }

    // Confirm convergence is stable (no trailing oscillation).
    let is_clip = |ev: &MeshEvent| matches!(ev, MeshEvent::ClipboardReceived(_));
    let quiet = Duration::from_millis(250);
    let (qm, qa, qz) = tokio::join!(
        hub_m.assert_no_event(quiet, is_clip),
        peer_a.assert_no_event(quiet, is_clip),
        peer_z.assert_no_event(quiet, is_clip),
    );
    qm.expect("hub-m oscillated after convergence");
    qa.expect("peer-a oscillated after convergence");
    qz.expect("peer-z oscillated after convergence");

    peer_z.shutdown().await;
    peer_a.shutdown().await;
    hub_m.shutdown().await;
}

#[tokio::test]
async fn test_chunked_file_drop_broadcast_and_multihop_relay() {
    init_test_tracing();

    let src_dir = TempDir::new().expect("failed to create source temp dir");

    // --- Part (a) & Part (c): 3-node broadcast 1.5 MiB, 0-byte empty file, and path traversal ---
    {
        let (mut win_hub, mut linux_peer, mut android_peer) = start_three_node_mesh().await;
        win_hub.drain_events();
        linux_peer.drain_events();
        android_peer.drain_events();

        // (a) Broadcast 1.5 MiB (24 chunks of 64 KiB) from android-peer to win-hub & linux-peer.
        let size_1_5_mib: usize = 24 * 65_536; // 1,572,864 bytes
        let broadcast_src = src_dir.path().join("broadcast_1_5mib.bin");
        let expected_sha = write_deterministic_file(&broadcast_src, 0xB1F0_5701, size_1_5_mib)
            .expect("failed to write 1.5 MiB test file");

        let transfer_id = android_peer
            .handle
            .send_file(broadcast_src.clone(), None)
            .await
            .expect("send_file broadcast failed");

        let match_file = |tid: String| {
            move |ev: &MeshEvent| match ev {
                MeshEvent::FileReceived(done) if done.transfer_id == tid => Some(done.clone()),
                _ => None,
            }
        };

        let (hub_file, linux_file) = tokio::join!(
            win_hub.wait_event(Duration::from_secs(20), match_file(transfer_id.clone())),
            linux_peer.wait_event(Duration::from_secs(20), match_file(transfer_id.clone())),
        );
        let hub_file = hub_file.expect("win-hub did not receive 1.5 MiB file");
        let linux_file = linux_file.expect("linux-peer did not receive 1.5 MiB file");

        for (node_name, completed, dl_dir) in [
            ("win-hub", &hub_file, &win_hub.download_dir),
            ("linux-peer", &linux_file, &linux_peer.download_dir),
        ] {
            assert_eq!(completed.file_name, "broadcast_1_5mib.bin", "{node_name}");
            assert_eq!(completed.total_bytes, size_1_5_mib as u64, "{node_name}");
            assert_eq!(completed.sha256_hex, expected_sha, "{node_name}");
            assert_file_sha256(&completed.final_path, &expected_sha, size_1_5_mib as u64);
            assert_no_part_files(dl_dir);
        }

        // Wait for verified FileAckReceived from both win-hub and linux-peer on android-peer.
        let mut ack_senders = HashSet::new();
        let ack_deadline = Instant::now() + DEFAULT_TIMEOUT;
        while ack_senders.len() < 2 {
            let remaining = ack_deadline.saturating_duration_since(Instant::now());
            let (from_id, verified, err) = android_peer
                .wait_event(remaining, |ev| match ev {
                    MeshEvent::FileAckReceived {
                        transfer_id: tid,
                        from_device_id,
                        verified,
                        error,
                    } if tid == &transfer_id => {
                        Some((from_device_id.clone(), *verified, error.clone()))
                    }
                    _ => None,
                })
                .await
                .expect("android-peer did not receive FileAck from both peers");
            assert!(
                verified,
                "FileAck from {from_id} reported verified=false (error={err:?})"
            );
            assert!(err.is_none(), "FileAck from {from_id} had error: {err:?}");
            ack_senders.insert(from_id);
        }
        assert!(ack_senders.contains("win-hub"));
        assert!(ack_senders.contains("linux-peer"));

        // (c1) 0-byte empty file transfer.
        let empty_src = src_dir.path().join("empty_zero_bytes.txt");
        let empty_sha =
            write_deterministic_file(&empty_src, 0, 0).expect("failed to write empty file");

        let empty_tid = android_peer
            .handle
            .send_file(empty_src, Some("win-hub".to_string()))
            .await
            .expect("send_file 0-byte failed");

        let empty_done = win_hub
            .wait_event(DEFAULT_TIMEOUT, match_file(empty_tid.clone()))
            .await
            .expect("win-hub did not receive 0-byte file");
        assert_eq!(empty_done.total_bytes, 0);
        assert_eq!(empty_done.sha256_hex, empty_sha);
        assert_file_sha256(&empty_done.final_path, &empty_sha, 0);
        assert_no_part_files(&win_hub.download_dir);

        let empty_ack = android_peer
            .wait_event(DEFAULT_TIMEOUT, |ev| match ev {
                MeshEvent::FileAckReceived {
                    transfer_id: tid,
                    from_device_id,
                    verified,
                    error,
                } if tid == &empty_tid && from_device_id == "win-hub" => {
                    Some((*verified, error.clone()))
                }
                _ => None,
            })
            .await
            .expect("android-peer did not receive FileAck for 0-byte file");
        assert!(empty_ack.0);
        assert!(empty_ack.1.is_none());

        // (c2) Path-traversal filename sanitization ("../../evil\\secret.bin").
        let evil_src = src_dir.path().join("payload_source.bin");
        let evil_sha = write_deterministic_file(&evil_src, 0xDEAD_BEEF, 4096)
            .expect("failed to write traversal test file");

        let evil_tid = android_peer
            .handle
            .send_file_with_name(
                evil_src,
                Some("../../evil\\secret.bin".to_string()),
                Some("win-hub".to_string()),
            )
            .await
            .expect("send_file_with_name failed");

        let evil_done = win_hub
            .wait_event(DEFAULT_TIMEOUT, match_file(evil_tid.clone()))
            .await
            .expect("win-hub did not receive sanitized file");

        assert_eq!(
            evil_done.file_name, "secret.bin",
            "path traversal filename MUST be sanitized to 'secret.bin'"
        );
        assert_eq!(
            evil_done.final_path.parent(),
            Some(win_hub.download_dir.as_path()),
            "sanitized file MUST land strictly inside download_dir"
        );
        assert_eq!(
            evil_done.final_path.file_name().and_then(|n| n.to_str()),
            Some("secret.bin")
        );
        assert_file_sha256(&evil_done.final_path, &evil_sha, 4096);
        assert_no_part_files(&win_hub.download_dir);

        let evil_ack = android_peer
            .wait_event(DEFAULT_TIMEOUT, |ev| match ev {
                MeshEvent::FileAckReceived {
                    transfer_id: tid,
                    from_device_id,
                    verified,
                    error,
                } if tid == &evil_tid && from_device_id == "win-hub" => {
                    Some((*verified, error.clone()))
                }
                _ => None,
            })
            .await
            .expect("android-peer did not receive FileAck for sanitized file");
        assert!(evil_ack.0);
        assert!(evil_ack.1.is_none());

        android_peer.shutdown().await;
        linux_peer.shutdown().await;
        win_hub.shutdown().await;
    }

    // --- Part (b): 4-node multi-hop chain (android-c -> hub-a -> hub-b -> laptop-d) ---
    {
        let hub_b = TestNode::start_hub(
            "hub-b",
            "Desktop Hub B",
            PlatformKind::Linux,
            TEST_PSK,
            vec![],
        )
        .await
        .expect("failed to start hub-b");

        let hub_a = TestNode::start_hub(
            "hub-a",
            "Desktop Hub A",
            PlatformKind::Windows,
            TEST_PSK,
            vec![hub_b.ws_url()],
        )
        .await
        .expect("failed to start hub-a");

        let mut android_c = TestNode::start_client(
            "android-c",
            "Android C",
            PlatformKind::Android,
            TEST_PSK,
            vec![hub_a.ws_url()],
        )
        .await
        .expect("failed to start android-c");

        let mut laptop_d = TestNode::start_client(
            "laptop-d",
            "Laptop D",
            PlatformKind::Linux,
            TEST_PSK,
            vec![hub_b.ws_url()],
        )
        .await
        .expect("failed to start laptop-d");

        // Wait until the full 4-node chain has exchanged presence end-to-end.
        let (ra, rb, rc, rd) = tokio::join!(
            wait_for_peer_ids(&hub_a.handle, &["hub-b", "android-c", "laptop-d"], DEFAULT_TIMEOUT),
            wait_for_peer_ids(&hub_b.handle, &["hub-a", "android-c", "laptop-d"], DEFAULT_TIMEOUT),
            wait_for_peer_ids(&android_c.handle, &["hub-a", "hub-b", "laptop-d"], DEFAULT_TIMEOUT),
            wait_for_peer_ids(&laptop_d.handle, &["hub-a", "hub-b", "android-c"], DEFAULT_TIMEOUT),
        );
        ra.expect("hub-a missing peers in 4-node chain");
        rb.expect("hub-b missing peers in 4-node chain");
        rc.expect("android-c missing peers in 4-node chain");
        rd.expect("laptop-d missing peers in 4-node chain");

        android_c.drain_events();
        laptop_d.drain_events();

        // Send a 512 KiB (8 chunks) unicast file across 2 intermediate desktop relays.
        let size_512_kib: usize = 8 * 65_536;
        let multihop_src = src_dir.path().join("multihop_512kib.bin");
        let multihop_sha = write_deterministic_file(&multihop_src, 0x4444_8888, size_512_kib)
            .expect("failed to write multihop test file");

        let tid = android_c
            .handle
            .send_file(multihop_src, Some("laptop-d".to_string()))
            .await
            .expect("multihop send_file failed");

        let completed = laptop_d
            .wait_event(Duration::from_secs(20), |ev| match ev {
                MeshEvent::FileReceived(done) if done.transfer_id == tid => Some(done.clone()),
                _ => None,
            })
            .await
            .expect("laptop-d did not receive multi-hop unicast file");

        assert_eq!(completed.file_name, "multihop_512kib.bin");
        assert_eq!(completed.total_bytes, size_512_kib as u64);
        assert_eq!(completed.sha256_hex, multihop_sha);
        assert_file_sha256(&completed.final_path, &multihop_sha, size_512_kib as u64);
        assert_no_part_files(&laptop_d.download_dir);

        // Verify unicast FileAck travels back across both relays to android-c.
        let ack = android_c
            .wait_event(DEFAULT_TIMEOUT, |ev| match ev {
                MeshEvent::FileAckReceived {
                    transfer_id,
                    from_device_id,
                    verified,
                    error,
                } if transfer_id == &tid && from_device_id == "laptop-d" => {
                    Some((*verified, error.clone()))
                }
                _ => None,
            })
            .await
            .expect("android-c did not receive multi-hop FileAck from laptop-d");
        assert!(ack.0, "multi-hop FileAck verified must be true");
        assert!(ack.1.is_none(), "multi-hop FileAck error must be None");

        // Intermediate relays (hub-a, hub-b) MUST NOT save a unicast file intended for laptop-d.
        for (relay_name, relay_dir) in [
            ("hub-a", &hub_a.download_dir),
            ("hub-b", &hub_b.download_dir),
        ] {
            let entries: Vec<_> = std::fs::read_dir(relay_dir)
                .expect("failed to read relay download_dir")
                .collect();
            assert!(
                entries.is_empty(),
                "intermediate relay {relay_name} should not write unicast file to disk (found {} entries)",
                entries.len()
            );
        }

        laptop_d.shutdown().await;
        android_c.shutdown().await;
        hub_a.shutdown().await;
        hub_b.shutdown().await;
    }
}

#[tokio::test]
async fn test_notification_mirroring_and_bidirectional_dismiss() {
    init_test_tracing();

    let (mut win_hub, mut linux_peer, mut android_peer) = start_three_node_mesh().await;
    win_hub.drain_events();
    linux_peer.drain_events();
    android_peer.drain_events();

    let notif_key = "0|com.whatsapp|1001|null|88991".to_string();
    let app_package = "com.whatsapp".to_string();
    let app_name = "WhatsApp".to_string();
    let title = "Alice".to_string();
    let body = "Are we still on for 5pm?".to_string();

    // Android posts a notification; both win-hub and linux-peer receive exact metadata.
    android_peer
        .handle
        .post_notification(
            notif_key.clone(),
            app_package.clone(),
            app_name.clone(),
            title.clone(),
            body.clone(),
            false,
            true,
        )
        .await
        .expect("post_notification failed");

    let extract_notif = |ev: &MeshEvent| match ev {
        MeshEvent::NotificationPosted {
            from_device_id,
            notif_key,
            app_package,
            app_name,
            title,
            body,
            dismissible,
        } => Some((
            from_device_id.clone(),
            notif_key.clone(),
            app_package.clone(),
            app_name.clone(),
            title.clone(),
            body.clone(),
            *dismissible,
        )),
        _ => None,
    };

    let (hub_notif, linux_notif) = tokio::join!(
        win_hub.wait_event(DEFAULT_TIMEOUT, extract_notif),
        linux_peer.wait_event(DEFAULT_TIMEOUT, extract_notif),
    );
    let hub_notif = hub_notif.expect("win-hub did not receive NotificationPosted");
    let linux_notif = linux_notif.expect("linux-peer did not receive NotificationPosted");

    for received in [&hub_notif, &linux_notif] {
        assert_eq!(received.0, "android-peer");
        assert_eq!(received.1, notif_key);
        assert_eq!(received.2, app_package);
        assert_eq!(received.3, app_name);
        assert_eq!(received.4, title);
        assert_eq!(received.5, body);
        assert!(received.6, "dismissible should be true");
    }

    // Linux user dismisses the notification -> both win-hub and android-peer receive NotificationDismissed.
    linux_peer
        .handle
        .dismiss_notification(notif_key.clone())
        .await
        .expect("dismiss_notification failed");

    let extract_dismiss = |ev: &MeshEvent| match ev {
        MeshEvent::NotificationDismissed { notif_key } => Some(notif_key.clone()),
        _ => None,
    };

    let (hub_dismiss, android_dismiss) = tokio::join!(
        win_hub.wait_event(DEFAULT_TIMEOUT, extract_dismiss),
        android_peer.wait_event(DEFAULT_TIMEOUT, extract_dismiss),
    );
    assert_eq!(
        hub_dismiss.expect("win-hub did not receive NotificationDismissed"),
        notif_key
    );
    assert_eq!(
        android_dismiss.expect("android-peer did not receive NotificationDismissed"),
        notif_key
    );

    android_peer.shutdown().await;
    linux_peer.shutdown().await;
    win_hub.shutdown().await;
}

#[tokio::test]
async fn test_peer_disconnect_and_automatic_reconnect() {
    init_test_tracing();

    // 1. Start win-hub on an OS-assigned loopback port and connect linux-peer to it.
    let win_hub = TestNode::start_hub(
        "win-hub",
        "Windows Hub",
        PlatformKind::Windows,
        TEST_PSK,
        vec![],
    )
    .await
    .expect("failed to start initial win-hub");

    let hub_addr = win_hub.listen_addr();
    let hub_url = win_hub.ws_url();

    let mut linux_peer = TestNode::start_with_options(
        "linux-peer",
        "Linux Client",
        PlatformKind::Linux,
        TEST_PSK,
        None,
        vec![hub_url],
        Duration::from_secs(2),
    )
    .await
    .expect("failed to start linux-peer");

    wait_for_peer_ids(&win_hub.handle, &["linux-peer"], DEFAULT_TIMEOUT)
        .await
        .expect("win-hub did not see linux-peer");
    wait_for_peer_ids(&linux_peer.handle, &["win-hub"], DEFAULT_TIMEOUT)
        .await
        .expect("linux-peer did not see win-hub");

    linux_peer.drain_events();

    // 2. Shut down win-hub and verify linux-peer detects disconnect and emits PeerDisconnected.
    win_hub.shutdown().await;
    drop(win_hub);

    let disconnected_id = linux_peer
        .wait_event(DEFAULT_TIMEOUT, |ev| match ev {
            MeshEvent::PeerDisconnected { device_id, .. } if device_id == "win-hub" => {
                Some(device_id.clone())
            }
            _ => None,
        })
        .await
        .expect("linux-peer did not emit PeerDisconnected for win-hub");
    assert_eq!(disconnected_id, "win-hub");

    wait_for_peer_count(&linux_peer.handle, 0, Duration::from_secs(5))
        .await
        .expect("linux-peer connected_peers did not drop to 0 after hub shutdown");

    // Allow client reconnect backoff to kick in and OS socket state to settle.
    sleep(Duration::from_millis(250)).await;

    // 3. Restart win-hub on the exact same loopback SocketAddr.
    let mut restarted_hub = None;
    let bind_deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < bind_deadline {
        match TestNode::start_hub_on(
            "win-hub",
            "Windows Hub (Restarted)",
            PlatformKind::Windows,
            TEST_PSK,
            hub_addr,
            vec![],
        )
        .await
        {
            Ok(node) => {
                restarted_hub = Some(node);
                break;
            }
            Err(_) => sleep(Duration::from_millis(100)).await,
        }
    }
    let mut win_hub_v2 = restarted_hub.expect("failed to restart win-hub on previous port");

    // 4. Verify linux-peer automatically reconnects with exponential backoff and restores presence.
    let reconnect_timeout = Duration::from_secs(15);
    let (hub_restored, linux_restored) = tokio::join!(
        wait_for_peer_ids(&win_hub_v2.handle, &["linux-peer"], reconnect_timeout),
        wait_for_peer_ids(&linux_peer.handle, &["win-hub"], reconnect_timeout),
    );
    hub_restored.expect("restarted win-hub did not observe reconnected linux-peer");
    linux_restored.expect("linux-peer did not automatically reconnect to restarted win-hub");

    // Verify presence metadata was restored with the new hub name.
    wait_for_peer_presence(&linux_peer.handle, "win-hub", Duration::from_secs(5), |p| {
        p.device_name == "Windows Hub (Restarted)"
    })
    .await
    .expect("linux-peer did not restore updated PresenceUpdate from restarted hub");

    // 5. Verify live encrypted traffic flows normally over the reconnected session.
    win_hub_v2.drain_events();
    let msg = b"post-reconnect-clipboard-verified".to_vec();
    assert!(linux_peer
        .handle
        .publish_local_clipboard(ClipboardMime::PlainText, msg.clone())
        .await
        .expect("post-reconnect clipboard publish failed"));

    let received = win_hub_v2
        .wait_event(DEFAULT_TIMEOUT, |ev| match ev {
            MeshEvent::ClipboardReceived(payload) => Some(payload.bytes.clone()),
            _ => None,
        })
        .await
        .expect("restarted win-hub did not receive post-reconnect clipboard");
    assert_eq!(received, msg);

    linux_peer.shutdown().await;
    win_hub_v2.shutdown().await;
}
