//! One public OAuth client per application, bound to a reviewed upload origin.
//! The UI receives browser instructions and an opaque account ID. Refresh and
//! access tokens stay in the OS credential store, separate from queued targets.
use crate::{endpoint, id, now, service::keyring, Error, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
#[cfg(test)]
use url::Url;
use zeroize::{Zeroize, Zeroizing};

static STORE: Mutex<()> = Mutex::new(());

#[derive(Serialize, Deserialize, Zeroize)]
#[zeroize(drop)]
struct Account {
    id: String,
    issuer: String,
    client: String,
    origin: String,
    endpoint: String,
    access: String,
    refresh: String,
    expires: u64,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct SignIn {
    action: String,
    issuer: String,
    client: String,
    scope: String,
    origin: String,
    device: bool,
}
impl Account {
    fn store(&self, app: &str) -> Result<()> {
        let raw = Zeroizing::new(serde_json::to_string(self)?);
        keyring(&format!("{app}-oauth"))?
            .set_password(&raw)
            .map_err(|_| Error::Keyring)
    }
    fn load(app: &str) -> Result<Option<Self>> {
        #[cfg(not(target_os = "android"))]
        use keyring::Error as KeyError;
        #[cfg(target_os = "android")]
        use keyring_core::Error as KeyError;
        match keyring(&format!("{app}-oauth"))?.get_password() {
            Ok(s) => Ok(Some(serde_json::from_str(&Zeroizing::new(s))?)),
            Err(KeyError::NoEntry) => Ok(None),
            Err(_) => Err(Error::Keyring),
        }
    }
    fn public(&self) -> Value {
        json!({"state":"Linked","id":self.id,"issuer":self.issuer,"origin":self.origin})
    }
    fn update(&mut self, value: &Value) -> Result<()> {
        if !field(value, "token_type")?.eq_ignore_ascii_case("bearer") {
            return Err(Error::Auth);
        }
        let access = field(value, "access_token")?;
        if access.len() > 8192 || !access.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(Error::Auth);
        }
        self.access.zeroize();
        self.access.push_str(access);
        if let Some(refresh) = value["refresh_token"].as_str() {
            if refresh.is_empty() || refresh.len() > 16384 {
                return Err(Error::Auth);
            }
            self.refresh.zeroize();
            self.refresh.push_str(refresh);
        }
        self.expires = match value.get("expires_in") {
            None => u64::MAX,
            Some(n) => now()
                .checked_add(n.as_u64().filter(|n| *n > 0).ok_or(Error::Auth)?)
                .ok_or(Error::Auth)?,
        };
        Ok(())
    }
    fn access(&mut self, account: &str, origin: &str) -> Result<bool> {
        if self.id != account || self.origin != origin {
            return Err(Error::Auth);
        }
        if self.expires > now() + 30 {
            return Ok(false);
        }
        if self.refresh.is_empty() {
            return Err(Error::Auth);
        }
        let value = post(
            &self.endpoint,
            &[
                ("grant_type", "refresh_token"),
                ("refresh_token", &self.refresh),
                ("client_id", &self.client),
            ],
        )?;
        self.update(&value)?;
        Ok(true)
    }
}
pub(super) fn bearer(app: &str, id: &str, origin: &str) -> Result<String> {
    let _lock = STORE.lock().map_err(|_| Error::Locked)?;
    let mut session = Account::load(app)?.ok_or(Error::Auth)?;
    if session.access(id, origin)? {
        session.store(app)?;
    }
    Ok(format!("Bearer {}", session.access))
}

fn field<'a>(data: &'a Value, k: &str) -> Result<&'a str> {
    data[k]
        .as_str()
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
        .ok_or(Error::Auth)
}
fn string() -> Result<String> {
    let mut bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| Error::Auth)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}
fn read(response: ureq::Response) -> Result<Value> {
    let mut bytes = Zeroizing::new(vec![]);
    response.into_reader().take(65537).read_to_end(&mut bytes)?;
    if bytes.len() > 65536 {
        return Err(Error::TooLarge);
    }
    Ok(serde_json::from_slice(&bytes)?)
}
fn client() -> ureq::Agent {
    crate::client_builder()
        .timeout(Duration::from_secs(20))
        .build()
}
fn post(uri: &str, body: &[(&str, &str)]) -> Result<Value> {
    endpoint(uri)?;
    match client()
        .post(uri)
        .set("Accept", "application/json")
        .send_form(body)
    {
        Ok(r) if r.status() == 200 => read(r),
        Err(ureq::Error::Status(400, r)) => {
            let error = read(r)?;
            Ok(json!({"error":field(&error,"error")?}))
        }
        Err(e) => Err(e.into()),
        _ => Err(Error::Auth),
    }
}
fn metadata(issuer: &str) -> Result<Value> {
    let url = endpoint(issuer)?;
    let host = url.origin().ascii_serialization();
    let auth = format!(
        "{host}/.well-known/oauth-authorization-server{}",
        url.path().trim_end_matches('/')
    );
    let get = |uri: &str| client().get(uri).set("Accept", "application/json").call();
    let response = match get(&auth) {
        Err(ureq::Error::Status(404, _)) => get(&format!(
            "{}/.well-known/openid-configuration",
            issuer.trim_end_matches('/')
        ))?,
        r => r?,
    };
    if response.status() != 200 {
        return Err(Error::Auth);
    }
    let doc = read(response)?;
    if field(&doc, "issuer")? != issuer {
        return Err(Error::Auth);
    }
    endpoint(field(&doc, "token_endpoint")?)?;
    Ok(doc)
}

fn callback(input: &str, host: &str, state: &str, issuer: &str) -> Option<String> {
    let (headers, _) = input.split_once("\r\n\r\n")?;
    let mut lines = headers.split("\r\n");
    let path = lines
        .next()?
        .strip_prefix("GET ")?
        .strip_suffix(" HTTP/1.1")?;
    let hosts = lines
        .filter_map(|line| line.split_once(':'))
        .filter(|(key, _)| key.eq_ignore_ascii_case("host"))
        .map(|(_, s)| s.trim())
        .collect::<Vec<_>>();
    if hosts != [host] || !path.starts_with("/callback?") || path.contains('#') {
        return None;
    }
    let params =
        url::form_urlencoded::parse(path.split_once('?')?.1.as_bytes()).collect::<Vec<_>>();
    let get = |key: &str| {
        params
            .iter()
            .filter(|(n, _)| n == key)
            .map(|(_, v)| v.to_string())
            .collect::<Vec<_>>()
    };
    let codes = get("code");
    let declared = get("iss");
    if get("state") != [state]
        || !get("error").is_empty()
        || (!declared.is_empty() && declared != [issuer])
        || codes.len() != 1
        || codes[0].is_empty()
        || codes[0].chars().any(char::is_control)
    {
        return None;
    }
    codes.into_iter().next()
}

fn browser(
    form: &SignIn,
    doc: &Value,
    send: impl Fn(Value) -> Result<()>,
    running: impl Fn() -> Result<()>,
) -> Result<Value> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let host = listener.local_addr()?.to_string();
    let redirect = format!("http://{host}/callback");
    let verifier = Zeroizing::new(string()?);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = string()?;
    let mut url = endpoint(field(doc, "authorization_endpoint")?)?;
    url.query_pairs_mut().extend_pairs(&[
        ("response_type", "code"),
        ("client_id", &form.client),
        ("redirect_uri", &redirect),
        ("state", &state),
        ("scope", &form.scope),
        ("code_challenge_method", "S256"),
        ("code_challenge", &challenge),
    ]);
    send(json!({"state":"Browser","url":url.as_str(),"origin":form.origin}))?;
    let deadline = Instant::now() + Duration::from_secs(300);
    while Instant::now() < deadline {
        running()?;
        let (mut stream, peer) = match listener.accept() {
            Ok(v) => v,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(60));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        if !peer.ip().is_loopback() {
            continue;
        }
        stream.set_read_timeout(Some(Duration::from_millis(650)))?;
        stream.set_write_timeout(Some(Duration::from_millis(650)))?;
        let mut buffer = [0; 16384];
        let mut len = 0;
        let began = Instant::now();
        while len < buffer.len() && began.elapsed() < Duration::from_secs(2) {
            let Ok(n) = stream.read(&mut buffer[len..]) else {
                break;
            };
            len += n;
            if n == 0 || buffer[..len].windows(4).any(|s| s == b"\r\n\r\n") {
                break;
            }
        }
        let code = std::str::from_utf8(&buffer[..len])
            .ok()
            .and_then(|s| callback(s, &host, &state, &form.issuer));
        let Some(code) = code else {
            let _ = stream.write_all(
                b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
            );
            continue;
        };
        let _=stream.write_all(b"HTTP/1.1 200 OK\r\nCache-Control: no-store\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\nReturn to the app to check sign-in.");
        drop(stream);
        drop(listener);
        running()?;
        return post(
            field(doc, "token_endpoint")?,
            &[
                ("grant_type", "authorization_code"),
                ("client_id", &form.client),
                ("redirect_uri", &redirect),
                ("code_verifier", verifier.as_str()),
                ("code", &code),
            ],
        );
    }
    Err(Error::Auth)
}

fn device(
    form: &SignIn,
    doc: &Value,
    send: impl Fn(Value) -> Result<()>,
    running: impl Fn() -> Result<()>,
) -> Result<Value> {
    let response = post(
        field(doc, "device_authorization_endpoint")?,
        &[("client_id", &form.client), ("scope", &form.scope)],
    )?;
    let code = field(&response, "device_code")?;
    let verify = field(&response, "verification_uri")?;
    endpoint(verify)?;
    let expires = response["expires_in"]
        .as_u64()
        .ok_or(Error::Auth)?
        .min(1800);
    let deadline = Instant::now() + Duration::from_secs(expires);
    let mut interval = response["interval"].as_u64().unwrap_or(5).clamp(1, 1800);
    send(
        json!({"state":"Device","url":verify,"code":field(&response,"user_code")?,"origin":form.origin}),
    )?;
    loop {
        let next = Instant::now() + Duration::from_secs(interval);
        while Instant::now() < next {
            running()?;
            if Instant::now() >= deadline {
                return Err(Error::Auth);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if Instant::now() >= deadline {
            return Err(Error::Auth);
        }
        let data = post(
            field(doc, "token_endpoint")?,
            &[
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ("client_id", &form.client),
                ("device_code", code),
            ],
        );
        match data {
            Err(Error::Network) => interval = (interval * 2).min(1800),
            Err(e) => return Err(e),
            Ok(v) => match v["error"].as_str() {
                Some("authorization_pending") => (),
                Some("slow_down") => interval += 5,
                Some(_) => return Err(Error::Auth),
                None => return Ok(v),
            },
        }
    }
}

#[derive(Clone)]
pub(super) struct Sessions {
    app: &'static str,
    status: Arc<Mutex<Value>>,
    generation: Arc<AtomicU64>,
}
impl Sessions {
    pub(super) fn new(app: &'static str) -> Self {
        Self {
            app,
            status: Arc::new(Mutex::new(json!({"state":"Idle"}))),
            generation: Arc::new(AtomicU64::new(0)),
        }
    }
    fn active(&self, epoch: u64) -> Result<()> {
        if self.generation.load(Ordering::Acquire) == epoch {
            Ok(())
        } else {
            Err(Error::Paused)
        }
    }
    fn display(&self, epoch: u64, data: Value) -> Result<()> {
        let mut slot = self.status.lock().unwrap();
        self.active(epoch)?;
        *slot = data;
        Ok(())
    }
    fn work(&self, mut form: SignIn, epoch: u64) -> Result<Value> {
        {
            let _lock = STORE.lock().map_err(|_| Error::Locked)?;
            self.active(epoch)?;
            if form.action == "account.logout" {
                if Account::load(self.app)?.is_some() {
                    keyring(&format!("{}-oauth", self.app))?
                        .delete_credential()
                        .map_err(|_| Error::Keyring)?;
                }
                return Ok(json!({"state":"Idle"}));
            }
            if let Some(current) = Account::load(self.app)? {
                return Ok(current.public());
            }
            if form.action == "account.load" {
                return Ok(json!({"state":"Idle"}));
            }
        }
        if form.client.trim().is_empty()
            || form.scope.len() > 2048
            || form.client.len() > 1024
            || form.issuer.len() > 2048
            || form
                .client
                .chars()
                .chain(form.scope.chars())
                .any(char::is_control)
        {
            return Err(Error::InvalidConfig);
        }
        form.origin = super::http::parse(&form.origin)?
            .origin()
            .ascii_serialization();
        let doc = metadata(&form.issuer)?;
        let send = |value| self.display(epoch, value);
        let running = || self.active(epoch);
        running()?;
        let grant = if form.device || cfg!(target_os = "android") {
            device(&form, &doc, send, running)?
        } else {
            browser(&form, &doc, send, running)?
        };
        let mut account = Account {
            id: id(),
            issuer: form.issuer,
            origin: form.origin,
            client: form.client,
            endpoint: field(&doc, "token_endpoint")?.to_owned(),
            access: String::new(),
            refresh: String::new(),
            expires: 0,
        };
        account.update(&grant)?;
        let _lock = STORE.lock().map_err(|_| Error::Locked)?;
        self.active(epoch)?;
        account.store(self.app)?;
        if self.active(epoch).is_err() {
            keyring(&format!("{}-oauth", self.app))?
                .delete_credential()
                .map_err(|_| Error::Keyring)?;
            return Err(Error::Paused);
        }
        Ok(account.public())
    }
    pub(super) fn call(&self, input: &str) -> Result<Value> {
        let form: SignIn = serde_json::from_str(input)?;
        let mut status = self.status.lock().unwrap();
        match form.action.as_str() {
            "account.status" => return Ok(status.clone()),
            "account.cancel" => {
                if matches!(
                    status["state"].as_str(),
                    Some("Browser" | "Device" | "Starting")
                ) {
                    self.generation.fetch_add(1, Ordering::AcqRel);
                    *status = json!({"state":"Idle"});
                }
                return Ok(status.clone());
            }
            "account.login" | "account.load" | "account.logout" => (),
            _ => return Err(Error::InvalidConfig),
        }
        if matches!(
            status["state"].as_str(),
            Some("Browser" | "Device" | "Starting" | "Updating")
        ) {
            return Err(Error::Locked);
        }
        let epoch = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        *status = json!({"state":if form.action=="account.login"{"Starting"}else{"Updating"}});
        let manager = self.clone();
        std::thread::spawn(move || {
            let end = manager
                .work(form, epoch)
                .unwrap_or_else(|e| json!({"state":"Failed","error":e.to_string()}));
            let _ = manager.display(epoch, end);
        });
        Ok(status.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn grant(input: &str) -> Option<String> {
        callback(input, "127.0.0.1:8000", "expected", "https://id.example")
    }
    #[test]
    fn callback_rejects_forged_or_ambiguous_redirects() {
        let valid = "GET /callback?state=expected&code=ok HTTP/1.1\r\nHost: 127.0.0.1:8000\r\n\r\n";
        assert_eq!(grant(valid).as_deref(), Some("ok"));
        for (from, to) in [
            ("expected", "unrelated"),
            ("code=ok", "code=a&code=b"),
            ("expected", "expected&state=wrong"),
            ("code=ok", "code=ok&iss=https://outside.example"),
            ("127.0.0.1", "localhost"),
            ("GET", "POST"),
            ("/callback", "/other"),
        ] {
            assert!(grant(&valid.replace(from, to)).is_none());
        }
    }
    fn wait(session: &Sessions, state: &str) -> Value {
        let begin = Instant::now();
        loop {
            let v = session.call(r#"{"action":"account.status"}"#).unwrap();
            for secret in [
                "private-code",
                "private-renew",
                "first-access",
                "renewed-access",
                "code_verifier",
            ] {
                assert!(!v.to_string().contains(secret))
            }
            if v["state"] == state {
                return v;
            }
            assert_ne!(v["state"], "Failed", "{:?}", v["error"]);
            assert!(
                begin.elapsed() < Duration::from_secs(15),
                "waiting for {state}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    #[test]
    #[ignore = "Uses only a disposable keyring and HTTP provider in PR CI"]
    fn credential_service_round_trip_oauth() -> Result<()> {
        assert_eq!(std::env::var("NX_KEYRING_FIXTURE").unwrap(), "isolated");
        let issuer = std::env::var("NX_OAUTH_FIXTURE").unwrap();
        let app = "fixture-upload-oauth";
        let origin = "https://uploads.example";
        let start = |sessions: &Sessions, device: bool| {
            sessions.call(&json!({"action":"account.login","issuer":issuer,
            "client":"fixture","scope":"photos","device":device,"origin":format!("{origin}/upload")}).to_string())
        };
        for by_code in [false, true] {
            let session = Sessions::new(app);
            start(&session, by_code)?;
            if by_code {
                assert_eq!(wait(&session, "Device")["code"], "SHOW-ME");
            } else {
                let instructions = wait(&session, "Browser");
                let url = Url::parse(instructions["url"].as_str().unwrap()).unwrap();
                let params = url
                    .query_pairs()
                    .into_owned()
                    .collect::<std::collections::BTreeMap<_, _>>();
                assert_eq!(params["code_challenge_method"], "S256");
                let mut callback = Url::parse(&params["redirect_uri"]).unwrap();
                callback
                    .query_pairs_mut()
                    .append_pair("state", &params["state"])
                    .append_pair("code", &params["code_challenge"]);
                assert_eq!(client().get(callback.as_str()).call()?.status(), 200);
            }
            let signed = wait(&session, "Linked");
            assert_eq!(signed["origin"], origin);
            let id = signed["id"].as_str().unwrap();
            assert!(bearer(app, id, "https://unrelated.example").is_err());
            assert_eq!(bearer(app, id, origin)?, "Bearer renewed-access");
            assert_eq!(Account::load(app)?.unwrap().refresh, "rotated-renew");
            let resumed = Sessions::new(app);
            resumed.call(r#"{"action":"account.load"}"#)?;
            assert_eq!(wait(&resumed, "Linked")["id"], id);
            resumed.call(r#"{"action":"account.logout"}"#)?;
            wait(&resumed, "Idle");
            assert!(Account::load(app)?.is_none());
            assert!(bearer(app, id, origin).is_err());
        }
        let cancel = Sessions::new(app);
        start(&cancel, false)?;
        wait(&cancel, "Browser");
        cancel.call(r#"{"action":"account.cancel"}"#)?;
        wait(&cancel, "Idle");
        assert!(Account::load(app)?.is_none());
        Ok(())
    }
}
