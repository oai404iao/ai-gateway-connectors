use serde::Serialize;
use std::{io, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    time::timeout,
};

pub const HELLO: u8 = 1;
pub const READY: u8 = 2;
pub const BEGIN: u8 = 3;
pub const BODY: u8 = 4;
pub const END_BODY: u8 = 5;
pub const HEAD: u8 = 6;
pub const OBSERVATION: u8 = 7;
pub const DATA: u8 = 8;
pub const END: u8 = 9;
pub const ERROR: u8 = 10;
pub const EVENT_END: u8 = 11;
pub const INTERRUPT: u8 = 12;
pub const CONTROL: u8 = 13;
pub const CONTROL_RESULT: u8 = 14;
pub const MAX_DATA: usize = 64 * 1024;
const MAX_CONTROL: usize = 256 * 1024;
pub const INVALID: &str = "invalid_frame";
pub type Result<T> = std::result::Result<T, &'static str>;

pub async fn read(r: &mut (impl AsyncRead + Unpin)) -> Result<(u8, Vec<u8>)> {
    let n = r
        .read_u32()
        .await
        .map_err(|_| INVALID)?
        .checked_sub(1)
        .ok_or(INVALID)? as usize;
    let k = r.read_u8().await.map_err(|_| INVALID)?;
    if n > MAX_CONTROL || (k == BODY && n > MAX_DATA) {
        return Err(INVALID);
    }
    let mut data = vec![0; n];
    r.read_exact(&mut data).await.map_err(|_| INVALID)?;
    Ok((k, data))
}

pub async fn send(w: &mut (impl AsyncWrite + Unpin), kind: u8, data: &[u8]) -> Result<()> {
    if data.len() > MAX_CONTROL {
        return Err("frame_too_large");
    }
    timeout(Duration::from_secs(60), async {
        w.write_u32((data.len() + 1) as u32).await?;
        w.write_u8(kind).await?;
        w.write_all(data).await
    })
    .await
    .map_err(|_| "write_timeout")?
    .map_err(|_: io::Error| "disconnected")
}
pub async fn json(
    w: &mut (impl AsyncWrite + Unpin),
    kind: u8,
    value: &impl Serialize,
) -> Result<()> {
    send(w, kind, &serde_json::to_vec(value).map_err(|_| INVALID)?).await
}
