//! Reports can only originate in the native allowlisted diagnostics ring.
//! An unconfigured build never opens a reporting connection.
use crate::{client_builder, endpoint, Error, Result};
use serde_json::{json, Value};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Default)]
pub(crate) struct Reporter {
    status: Arc<Mutex<Value>>,
}

fn address() -> Option<url::Url> {
    endpoint(option_env!("ZNSH_DIAGNOSTIC_URL")?).ok()
}

fn payload(snapshot: &Value, interruption: bool) -> Result<Value> {
    if !matches!(snapshot["level"].as_str(), Some("Errors" | "Activity")) {
        return Err(Error::InvalidConfig);
    }
    if !interruption {
        return Ok(snapshot.clone());
    }
    let at = snapshot["lastWorkerPanic"]
        .as_u64()
        .ok_or(Error::NotFound)?;
    Ok(
        json!({"schema":1,"platform":snapshot["platform"],"architecture":snapshot["architecture"],"lastWorkerPanic":at}),
    )
}

fn post(url: &url::Url, body: &Value) -> Result<()> {
    let bytes = serde_json::to_vec(body)?;
    if bytes.len() > 5_000_000 {
        return Err(Error::TooLarge);
    }
    let response = client_builder()
        .timeout(Duration::from_secs(20))
        .build()
        .post(url.as_str())
        .set("Content-Type", "application/json")
        .send_bytes(&bytes)?;
    if !(200..300).contains(&response.status()) {
        return Err(Error::Network);
    }
    Ok(())
}

impl Reporter {
    pub(crate) fn view(&self) -> Value {
        let status = self.status.lock().unwrap();
        json!({"destination":address().map(|u|u.to_string()),"delivery":*status})
    }
    pub(crate) fn send(
        &self,
        reviewed: &Value,
        interruption: bool,
        confirmed: &str,
    ) -> Result<Value> {
        let url = address().ok_or(Error::Unsupported)?;
        if url.as_str() != confirmed {
            return Err(Error::InvalidConfig);
        }
        let body = payload(reviewed, interruption)?;
        let mut status = self.status.lock().unwrap();
        if status["state"] == "Sending" {
            return Err(Error::Locked);
        }
        let at = if interruption {
            body["lastWorkerPanic"].as_u64()
        } else {
            None
        };
        *status = json!({"state":"Sending","interruption":at});
        let response = status.clone();
        drop(status);
        let shared = self.status.clone();
        std::thread::spawn(move || {
            let result = post(&url, &body);
            let state = if result.is_ok() { "Sent" } else { "Failed" };
            *shared.lock().unwrap() = json!({"state":state,"interruption":at});
        });
        Ok(json!({"delivery":response}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
    };

    #[test]
    fn startup_summary_excludes_events_and_rejects_redirects() -> Result<()> {
        let raw = json!({"schema":1,"level":"Activity","platform":"android","architecture":"aarch64",
            "lastWorkerPanic":1234,"sessions":{"known":5,"crashes":1,"anrs":0,"missing":2},"events":[{"operation":"connect","ms":13}]});
        let body = payload(&raw, true)?;
        assert_eq!(payload(&raw, false)?, raw);
        assert_eq!(
            body,
            json!({"schema":1,"platform":"android","architecture":"aarch64","lastWorkerPanic":1234})
        );
        assert!(payload(&json!({"level":"Off","lastWorkerPanic":1}), true).is_err());
        assert!(payload(&json!({"level":"Errors"}), true).is_err());
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = endpoint(&format!("http://{}/diagnostic", listener.local_addr()?))?;
        let expected = body.clone();
        let fixture = std::thread::spawn(move || {
            for code in [204, 302] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&stream);
                let mut length = 0usize;
                for line in reader.by_ref().lines() {
                    let line = line.unwrap().to_lowercase();
                    if line.is_empty() {
                        break;
                    }
                    assert!(!line.starts_with("authorization:"));
                    if let Some(n) = line.strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap();
                    }
                }
                let mut bytes = vec![0; length];
                reader.read_exact(&mut bytes).unwrap();
                assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), expected);
                write!(stream,"HTTP/1.1 {code} Test\r\nLocation: /other\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            }
        });
        post(&url, &body)?;
        assert!(post(&url, &body).is_err());
        fixture.join().unwrap();
        Ok(())
    }
}
