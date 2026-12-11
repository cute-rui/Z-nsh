use nx_camera::retry_delay_ms;
use nx_contract::UploadErrorCode;

#[test]
fn retry_delay_ms_follows_e5_cap() {
    let cases = [
        (UploadErrorCode::Network, 0, Some(1_000)),
        (UploadErrorCode::Network, 4, Some(16_000)),
        (UploadErrorCode::Network, 5, None),
        (UploadErrorCode::Auth, 0, None),
    ];
    for (code, attempt, want) in cases {
        assert_eq!(
            retry_delay_ms(code, attempt),
            want,
            "{code:?} attempt {attempt}"
        );
    }
}
