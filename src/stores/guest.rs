use super::*;
use futures::TryStreamExt;
use std::io;

pub(super) use crate::runtime_sidecar::MAX_PAYLOAD as IPC;
// Store policy and validation need a whole snapshot, including off-page items.
pub(super) const SNAPSHOT: i32 = 1024 * 1024;

pub(super) fn active() -> bool {
    crate::endpoints::GUEST.try_with(|_| ()).is_ok()
}

pub(super) fn oversized() -> Status {
    Status::resource_exhausted("Endpoint store limit exceeded")
}

pub(super) struct Budget(usize);

impl io::Write for Budget {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = self.0.min(bytes.len());
        self.0 -= n;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Budget {
    pub(super) fn reply() -> Self {
        Self(IPC - br#"{"result":}"#.len())
    }

    fn charge(&mut self, bytes: usize) -> Result<()> {
        self.0 = self.0.checked_sub(bytes).ok_or_else(oversized)?;
        Ok(())
    }

    fn json(&mut self, value: impl Serialize) -> Result<()> {
        serde_json::to_writer(self, &value).map_err(|_| oversized())
    }

    pub(super) fn page(&mut self, count: usize, cursor: &str) -> Result<()> {
        // Both "objects" and "records" have seven bytes.
        self.charge(br#"{"records":[],"nextCursor":}"#.len() + count.saturating_sub(1))?;
        self.json(cursor)
    }

    pub(super) fn record(&mut self, item: &Item) -> Result<()> {
        let (_, id) = required(item.path.split_once('/'))?;
        self.charge(br#"{"id":,"revision":,"fields":}"#.len())?;
        self.json(id)?;
        self.json(&item.revision)?;
        if required(item.data.as_str())?.len() > self.0 {
            return Err(oversized());
        }
        // Legacy fields may expand when the endpoint re-encodes their numbers.
        self.json(item.fields()?)
    }

    pub(super) fn object(&mut self, info: &ObjectInfo) -> Result<()> {
        self.json(info)?;
        // ObjectInfo skips the timestamp; tools::info adds its string form.
        self.charge(br#","updatedAt":"#.len())?;
        self.json(info.updated_at.map(|t| t.to_string()))
    }
}

pub(super) async fn blob(storage: &Storage, hash: &str, info: &ObjectInfo) -> Result<Vec<u8>> {
    if !crate::valid_hash(hash) {
        return Err(invalid("Invalid SHA-256"));
    }
    let mut budget = Budget::reply();
    budget.charge(br#"{"object":,"data":""}"#.len())?;
    budget.object(info)?;
    let limit = budget.0 / 4 * 3;
    if info.size > limit as u64 {
        return Err(oversized());
    }
    // Store metadata may be stale. Check the GET and bound the stream itself.
    let object = storage
        .blobs
        .get(&format!("{OWNER}/{hash}").into())
        .await
        .map_err(internal)?;
    if object.meta.size > limit as u64 {
        return Err(oversized());
    }
    let mut stream = object.into_stream();
    let mut data = Vec::new();
    while let Some(chunk) = stream.try_next().await.map_err(internal)? {
        if chunk.len() > limit - data.len() {
            return Err(oversized());
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}
