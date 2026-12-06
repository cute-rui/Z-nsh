use std::collections::BTreeMap;
use std::fmt;

use crate::discovery::CameraId;
use crate::failure::LinkFailure;
use crate::pairing::Paired;
use crate::session::PtpSession;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObjectId(u64);

impl ObjectId {
    pub fn from_raw(raw: u64) -> Self {
        Self(raw)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shot {
    camera: CameraId,
    id: ObjectId,
    body: Vec<u8>,
}

impl Shot {
    pub fn camera(&self) -> &CameraId {
        &self.camera
    }

    pub fn id(&self) -> ObjectId {
        self.id
    }

    pub fn body(&self) -> &[u8] {
        &self.body
    }

    pub fn name(&self) -> String {
        format!("DSC_{:04}", self.id.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureError {
    Link(LinkFailure),
    UnknownObject,
}

impl fmt::Display for CaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CaptureError::Link(failure) => write!(f, "{failure}"),
            CaptureError::UnknownObject => f.write_str("unknown object"),
        }
    }
}

impl std::error::Error for CaptureError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            CaptureError::Link(failure) => Some(failure),
            CaptureError::UnknownObject => None,
        }
    }
}

#[derive(Debug)]
pub struct Objects {
    camera: CameraId,
    next: u64,
    shots: BTreeMap<ObjectId, Vec<u8>>,
}

impl Objects {
    pub fn open(paired: &Paired) -> Self {
        Self {
            camera: paired.id().clone(),
            next: 1,
            shots: BTreeMap::new(),
        }
    }

    pub fn shutter(&mut self, session: &PtpSession) -> Result<Shot, CaptureError> {
        if !session.is_up() {
            return Err(CaptureError::Link(LinkFailure::Timeout));
        }
        let id = ObjectId(self.next);
        self.next += 1;
        let body = self.image(id);
        self.shots.insert(id, body.clone());
        Ok(Shot {
            camera: self.camera.clone(),
            id,
            body,
        })
    }

    pub fn burst(&mut self, session: &PtpSession) -> Result<[Shot; 3], CaptureError> {
        Ok([
            self.shutter(session)?,
            self.shutter(session)?,
            self.shutter(session)?,
        ])
    }

    pub fn download(
        &self,
        id: ObjectId,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<u8>, CaptureError> {
        let Some(body) = self.shots.get(&id) else {
            return Err(CaptureError::UnknownObject);
        };
        let start = offset.min(body.len());
        let end = start.saturating_add(limit).min(body.len());
        Ok(body[start..end].to_vec())
    }

    fn image(&self, id: ObjectId) -> Vec<u8> {
        let mut body = self.camera.as_str().as_bytes().to_vec();
        body.extend_from_slice(&id.0.to_le_bytes());
        body
    }
}
