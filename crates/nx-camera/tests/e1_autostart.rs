use nx_camera::autostart;

#[test]
fn autostart_follows_e1_threshold() {
    let cases = [
        (true, 4_999, false),
        (true, 5_000, true),
        (false, 5_000, false),
    ];
    for (enabled, connected_ms, want) in cases {
        assert_eq!(
            autostart(enabled, connected_ms),
            want,
            "enabled={enabled} connected_ms={connected_ms}"
        );
    }
}
