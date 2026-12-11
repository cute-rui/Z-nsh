use nx_camera::{
    handoff_leaving_reserve, CameraId, Objects, Pairing, PtpSession, Radio, SessionConfig, Shot,
};
use nx_contract::{NetworkConfig, Retry, PASSPHRASE_OCTETS, SSID_OCTETS};
use nx_core::UploadQueue;

fn shot() -> Shot {
    let network = NetworkConfig {
        ssid: [1; SSID_OCTETS],
        passphrase: [2; PASSPHRASE_OCTETS],
        mode: 1,
    };
    let mut pairing = Pairing::start(CameraId::new("cam").expect("camera id"));
    pairing.auth(&Radio::ready()).expect("auth");
    pairing
        .network(&network, &network.passphrase)
        .expect("network");
    let paired = pairing.confirm().expect("confirm");
    let mut objects = Objects::open(&paired);
    let session = PtpSession::open(SessionConfig::default(), &Radio::ready()).expect("open");
    objects.shutter(&session).expect("shutter")
}

#[test]
fn handoff_leaving_reserve_sends_at_reserve_and_refuses_one_under() {
    let shot = shot();
    let write = shot.body().len() as u64;
    let reserve = 64;
    let cases = [(write + reserve, true), (write + reserve - 1, false)];
    for (free, accept) in cases {
        let mut queue = UploadQueue::default();
        let mut calls = 0usize;
        let result = handoff_leaving_reserve(&mut queue, &shot, free, reserve, |meta, body| {
            calls += 1;
            assert_eq!(meta.size, write);
            assert_eq!(body, shot.body());
            Ok(())
        });
        assert_eq!(calls, usize::from(accept), "free={free}");
        assert!(queue.attempts().is_empty());
        if accept {
            let put = result.expect("at reserve");
            assert!(put.wrote);
            assert_eq!(queue.body(put.handle), Some(shot.body()));
        } else {
            assert_eq!(result, Err(Retry::NoRetry));
            assert_eq!(queue.len(), 0);
        }
    }
}
