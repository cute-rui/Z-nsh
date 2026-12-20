//! Live release hints can only trigger a re-read of the fixed, signed catalog.
//! This worker never changes a staged download or interrupts a camera operation.
use super::*;
use std::{
    io::{BufRead, BufReader},
    time::{Duration, Instant},
};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Features {
    pub product: String,
    pub channel: String,
    pub parallel_download: u8,
    pub exposure_bracket: u8,
}
impl Features {
    pub fn valid(&self) -> bool {
        !self.product.is_empty()
            && self.product.len() <= 200
            && !self.channel.is_empty()
            && self.channel.len() <= 40
            && self
                .channel
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            && self.parallel_download <= 100
            && self.exposure_bracket <= 100
    }
}

#[derive(Default)]
pub(super) struct Notices {
    generation: u64,
    hints: u64,
    failures: u64,
    refreshes: u64,
    last_contact: u64,
    policy: Value,
}
impl Notices {
    pub fn accept(&mut self, catalog: &Catalog, installed: &Installed, bucket: u8) -> Result<()> {
        let channel = option_env!("ZNSH_UPDATE_CHANNEL").unwrap_or("stable");
        let flags = catalog
            .features
            .as_ref()
            .filter(|rule| rule.product == installed.id && rule.channel == channel);
        let entry = select(
            catalog,
            "android",
            installed,
            &Request {
                bucket,
                ..Default::default()
            },
        )?;
        self.policy = json!({
            "parallel":flags.is_none_or(|f| bucket < f.parallel_download),
            "bracket":flags.is_none_or(|f| bucket < f.exposure_bracket),
            "build": entry.as_ref().map(|e| e.build.to_string()),
            "expires":catalog.expires
        });
        self.generation += 1;
        Ok(())
    }
    pub fn status(&self) -> Value {
        let mut view = if self.policy["expires"].as_u64().is_some_and(|e| e > now()) {
            self.policy.clone()
        } else {
            json!({})
        };
        view["hints"] = json!(self.hints);
        view["refreshes"] = json!(self.refreshes);
        view["failures"] = json!(self.failures);
        view["lastContact"] = json!(self.last_contact);
        view
    }
}
pub(super) type State = Arc<Mutex<Notices>>;

fn event(url: &str, timeout: Duration) -> Result<bool> {
    let uri = endpoint(url)?;
    let agent = crate::client_builder().timeout(timeout).build();
    let response = agent
        .get(uri.as_str())
        .set("Accept", "text/event-stream")
        .call()?;
    if response.status() != 200
        || response
            .header("Content-Type")
            .unwrap_or_default()
            .split(';')
            .next()
            .map(str::trim)
            != Some("text/event-stream")
    {
        return Err(Error::InvalidDocument);
    }
    let mut refresh = false;
    for line in BufReader::new(response.into_reader().take(8192)).lines() {
        let line = line?;
        if line.is_empty() {
            if refresh {
                return Ok(true);
            }
        } else if !line.starts_with(':') {
            if line != "data: refresh" || refresh {
                return Err(Error::InvalidDocument);
            }
            refresh = true;
        }
    }
    Ok(false)
}

pub(super) fn start(
    state: &State,
    dir: PathBuf,
    meta: &'static str,
    key: &'static str,
    feed: &'static str,
) {
    let weak = Arc::downgrade(state);
    std::thread::spawn(move || {
        let Ok(installed) = serde_json::from_str::<Installed>(meta) else {
            return;
        };
        let Ok(group) = bucket(&dir) else { return };
        let events = option_env!("ZNSH_UPDATE_EVENTS").unwrap_or("");
        let mut next = Instant::now() + Duration::from_secs(210);
        loop {
            let Some(state) = weak.upgrade() else { break };
            let remaining = next.saturating_duration_since(Instant::now());
            if !remaining.is_zero() && events.is_empty() {
                std::thread::sleep(remaining.min(Duration::from_secs(15)));
                continue;
            }
            let began = Instant::now();
            if !remaining.is_zero() {
                match event(events, remaining.min(Duration::from_secs(60))) {
                    Ok(true) => state.lock().unwrap().hints += 1,
                    other => {
                        if other.is_err() {
                            state.lock().unwrap().failures += 1;
                        }
                        std::thread::sleep(
                            Duration::from_secs(15)
                                .min(next.saturating_duration_since(Instant::now())),
                        );
                        continue;
                    }
                }
            }
            let generation = state.lock().unwrap().generation;
            let result = (|| -> Result<Catalog> {
                let uri = endpoint(feed)?;
                let response = crate::client_builder()
                    .timeout(Duration::from_secs(15))
                    .build()
                    .get(uri.as_str())
                    .call()?;
                if response.status() != 200 {
                    return Err(Error::Network);
                }
                verify(&read_limited(response.into_reader(), 1 << 20)?, key)
            })();
            {
                let mut current = state.lock().unwrap();
                current.refreshes += 1;
                if generation == current.generation {
                    if result
                        .and_then(|c| current.accept(&c, &installed, group))
                        .is_ok()
                    {
                        current.last_contact = now();
                    } else {
                        current.failures += 1;
                    }
                }
            }
            next = Instant::now() + Duration::from_secs(210);
            // Bound catalog reads even if the event server immediately reconnects.
            std::thread::sleep(Duration::from_secs(15).saturating_sub(began.elapsed()));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    #[test]
    fn only_a_complete_refresh_hint_can_trigger_a_pull() -> Result<()> {
        for (body, expected) in [
            (": heartbeat\n\ndata: refresh\r\n\r\n", Some(true)),
            ("data: refresh\n", Some(false)),
            ("data: https://example.org/other\n\n", None),
            ("data: refresh\ndata: another\n\n", None),
        ] {
            let socket = TcpListener::bind("127.0.0.1:0")?;
            let url = format!("http://{}/changes", socket.local_addr()?);
            let task = std::thread::spawn(move || {
                let (mut stream, _) = socket.accept().unwrap();
                for line in BufReader::new(&stream).lines() {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
            });
            assert_eq!(event(&url, Duration::from_secs(3)).ok(), expected);
            task.join().unwrap();
        }
        Ok(())
    }
}
