use nx_camera::transfer_allowed;

#[test]
fn transfer_allowed_follows_e2_wifi_rule() {
    let cases = [
        (true, true, true, true),
        (true, false, true, false),
        (false, true, false, false),
        (false, false, true, true),
    ];
    for (wifi_only, on_wifi, matched, want) in cases {
        assert_eq!(
            transfer_allowed(wifi_only, on_wifi, matched),
            want,
            "wifi_only={wifi_only} on_wifi={on_wifi} matched={matched}"
        );
    }
}
