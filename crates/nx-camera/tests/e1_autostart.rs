use nx_camera::autostart;

#[test]
fn autostart_can_begin_immediately_within_e1_deadline() {
    let cases = [
        (true, 0, true),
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
