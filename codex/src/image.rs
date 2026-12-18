use crate::{
    ipc::*,
    request::{Begin, Request},
};
use ai_gateway_connector_codex::dispatch;
use base64::{Engine, engine::general_purpose::STANDARD};
use multer::Multipart;
use serde_json::json;
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    net::unix::ReadHalf,
};
use tokio_util::io::ReaderStream;

const LIMIT: usize = 512 * 1024 * 1024;
const INVALID_IMAGE: &str = "invalid_multipart";
const DISK: &str = "spool_unavailable";
fn spool() -> Result<File> {
    tempfile::tempfile_in(".")
        .map(File::from_std)
        .map_err(|_| DISK)
}

pub async fn upload(begin: Begin, r: &mut ReadHalf<'_>) -> Result<Request> {
    let mime = begin
        .headers
        .iter()
        .flatten()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .ok_or(INVALID_IMAGE)?;
    let boundary = multer::parse_boundary(&mime.1).map_err(|_| INVALID_IMAGE)?;
    if boundary.is_empty() || boundary.len() > 70 {
        return Err(INVALID_IMAGE);
    }
    let mut source = spool()?;
    let mut total = 0;
    loop {
        let (kind, bytes) = read(r).await?;
        total += bytes.len();
        match kind {
            BODY if !bytes.is_empty() && total <= LIMIT => {
                source.write_all(&bytes).await.map_err(|_| DISK)?
            }
            END_BODY if bytes.is_empty() => break,
            _ => return Err(INVALID_IMAGE),
        }
    }
    source.rewind().await.map_err(|_| DISK)?;
    let mut parts = Multipart::new(ReaderStream::with_capacity(source, MAX_DATA), boundary);
    let mut output = spool()?;
    let mut count = 0;
    let mut fields = Vec::new();
    let mut text_size = 0;
    let mut model = None;
    while let Some(mut field) = parts.next_field().await.map_err(|_| INVALID_IMAGE)? {
        let name = field.name().ok_or(INVALID_IMAGE)?.to_owned();
        if matches!(name.as_str(), "image" | "image[]") {
            if count >= 5 {
                return Err(INVALID_IMAGE);
            }
            let options = json!({
                "index":count,
                "file_name":field.file_name(),
                "content_type":field.content_type().map(|m|m.essence_str()),
            });
            let plan = dispatch("attempt.image_part_plan", options, &[])
                .map_err(|_| INVALID_IMAGE)?
                .metadata;
            output
                .write_all(plan["prefix"].as_str().ok_or(INVALID_IMAGE)?.as_bytes())
                .await
                .map_err(|_| DISK)?;
            let mut bytes = Vec::new();
            let mut seen = false;
            while let Some(chunk) = field.chunk().await.map_err(|_| INVALID_IMAGE)? {
                seen |= !chunk.is_empty();
                bytes.extend_from_slice(&chunk);
                let n = bytes.len() / 3 * 3;
                output
                    .write_all(STANDARD.encode(&bytes[..n]).as_bytes())
                    .await
                    .map_err(|_| DISK)?;
                bytes.drain(..n);
            }
            if !seen {
                return Err(INVALID_IMAGE);
            }
            output
                .write_all(STANDARD.encode(&bytes).as_bytes())
                .await
                .map_err(|_| DISK)?;
            output
                .write_all(plan["suffix"].as_str().ok_or(INVALID_IMAGE)?.as_bytes())
                .await
                .map_err(|_| DISK)?;
            count += 1;
        } else {
            if name == "mask" || field.file_name().is_some() || fields.len() >= 128 {
                return Err(INVALID_IMAGE);
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = field.chunk().await.map_err(|_| INVALID_IMAGE)? {
                text_size += chunk.len();
                if text_size > 256 * 1024 {
                    return Err(INVALID_IMAGE);
                }
                bytes.extend_from_slice(&chunk);
            }
            let value = String::from_utf8(bytes).map_err(|_| INVALID_IMAGE)?;
            if name == "model" {
                model = Some(value.clone())
            }
            fields.push(json!({"name":name,"value":value}));
        }
    }
    if count == 0 {
        return Err(INVALID_IMAGE);
    }
    let plan = dispatch(
        "attempt.image_edit_plan",
        json!({"image_count":count,"mask_count":0}),
        &serde_json::to_vec(&fields).map_err(|_| INVALID_IMAGE)?,
    )
    .map_err(|_| INVALID_IMAGE)?;
    let len = plan.metadata["prefix_bytes"]
        .as_u64()
        .ok_or(INVALID_IMAGE)? as usize;
    let (prefix, suffix) = plan.body.split_at_checked(len).ok_or(INVALID_IMAGE)?;
    let model = model.ok_or(INVALID_IMAGE)?;
    let mut request =
        begin.prepare(&serde_json::to_vec(&json!({"model":model})).map_err(|_| INVALID_IMAGE)?)?;
    let length = output.stream_position().await.map_err(|_| DISK)? + plan.body.len() as u64;
    output.rewind().await.map_err(|_| DISK)?;
    let stream = std::io::Cursor::new(prefix.to_vec())
        .chain(output)
        .chain(std::io::Cursor::new(suffix.to_vec()));
    request
        .headers
        .insert(http::header::CONTENT_LENGTH, length.into());
    request.image = Some(reqwest::Body::wrap_stream(ReaderStream::with_capacity(
        stream, MAX_DATA,
    )));
    Ok(request)
}
