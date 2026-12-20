//! Review a single preset and an explicit list of saved bodies before writing.
//! A secondary transfer session never receives a camera control command.
use super::*;
use std::collections::BTreeSet;

pub(super) struct Plan {
    token: String,
    source: String,
    profile: Profile,
    bodies: Vec<(String, Target)>,
}

impl Plan {
    fn new(source: &str, registry: &Registry, ids: Vec<String>, profile: Profile) -> Result<Self> {
        ensure!(
            (1..=8).contains(&ids.len()),
            "Choose up to eight saved cameras"
        );
        let mut serials = BTreeSet::new();
        let mut bodies = Vec::new();
        for id in ids {
            let body = registry.cameras.get(&id).context("Unknown camera")?;
            ensure!(
                id.len() == 64
                    && id.bytes().all(|b| b.is_ascii_hexdigit())
                    && !body.serial.trim().is_empty()
                    && serials.insert(body.serial.clone())
                    && (id == source || (body.address.is_some() && body.usb_device.is_none()))
                    && profile.matches_model(&body.model),
                "Choose distinct cameras of this model with known serial numbers"
            );
            bodies.push((id, body.clone()));
        }
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(|_| anyhow::anyhow!("Review unavailable"))?;
        Ok(Self {
            token: format!("{:032x}", u128::from_be_bytes(nonce)),
            source: source.to_owned(),
            profile,
            bodies,
        })
    }

    fn review(&self) -> Value {
        let controls = self
            .profile
            .controls()
            .iter()
            .map(|(&code, &value)| {
                let name = PROPERTIES
                    .iter()
                    .find(|(k, _)| code == *k)
                    .map(|(_, name)| *name)
                    .unwrap_or("");
                json!({"name":name,"code":code,"value":value})
            })
            .collect::<Vec<_>>();
        let cameras=self.bodies.iter().map(|(id,t)|json!({"id":id,"alias":t.alias,"model":t.model,"serial":t.serial,"address":t.address})).collect::<Vec<_>>();
        json!({"token":self.token,"name":self.profile.name(),"controls":controls,"cameras":cameras})
    }

    fn apply<T: crate::ptp::Transport>(
        &self,
        camera: &mut Camera<T>,
        target: &Target,
    ) -> Result<usize> {
        ensure!(
            camera.info.serial == target.serial && camera.info.model == target.model,
            "Camera identity changed. No settings applied."
        );
        self.profile.apply(camera)
    }
}

impl<P: Platform> Worker<P> {
    pub(super) fn preset_group(&mut self, r: &Value) -> Result<()> {
        ensure!(
            !self.live
                && self.timer.is_none()
                && !self.movie_ack
                && !self.secondary
                && !self.import_only,
            "Stop shooting before applying a preset"
        );
        let info = &self.link.as_ref().context("Connect a camera first")?.info;
        if r["action"] == "reviewGroup" {
            self.group = None;
            self.stop_group.store(false, Ordering::Release);
            let name = r["name"].as_str().context("Choose a preset")?;
            let profile = Profile::list(self.dir.parent().unwrap(), info)?
                .remove(name)
                .context("Refresh controls and select a preset for this model")?;
            let plan = Plan::new(
                &self.device,
                &self.registry,
                serde_json::from_value(r["ids"].clone())?,
                profile,
            )?;
            self.send(json!({"groupReview":plan.review(),"groupResults":[]}));
            self.group = Some(plan);
            return Ok(());
        }
        let plan = self.group.take().context("Review the cameras again")?;
        ensure!(
            r["token"] == plan.token
                && self.device == plan.source
                && plan
                    .bodies
                    .iter()
                    .all(|(id, body)| self.registry.cameras.get(id) == Some(body)),
            "Review the cameras again"
        );
        // Acquire every lease before making the first change. An active
        // transfer on any selected body requires another review.
        let _leases = plan
            .bodies
            .iter()
            .filter(|(id, _)| id != &self.device)
            .map(|(id, _)| camera_lease(&self.dir, id))
            .collect::<Result<Vec<_>>>()?;
        let mut results = Vec::new();
        for (id, body) in &plan.bodies {
            let outcome =
                if self.stop.load(Ordering::Acquire) || self.stop_group.load(Ordering::Acquire) {
                    Err(anyhow::anyhow!("Cancelled"))
                } else if id == &self.device {
                    plan.apply(self.link()?, body)
                } else {
                    (|| -> Result<usize> {
                        let transport = PtpIp::connect(
                            &self.platform,
                            body.address.context("Choose a saved Wi-Fi camera")?,
                            self.registry.guid.context("Choose a library")?,
                        )?;
                        let mut link = Camera::open(transport)?;
                        let changed = plan.apply(&mut link, body);
                        let _ = link.close();
                        changed
                    })()
                };
            results.push(match outcome{
                Ok(changed)=>json!({"alias":body.alias,"serial":body.serial,"verified":true,"changed":changed}),
                Err(e)=>json!({"alias":body.alias,"serial":body.serial,"verified":false,"error":e.to_string()}),
            });
            self.send(json!({"groupResults":results,"groupReview":null,"groupRunning":results.len()<plan.bodies.len()}));
        }
        self.settings()
    }
}
