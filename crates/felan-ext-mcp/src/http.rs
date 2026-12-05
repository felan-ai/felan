use reqwest::Response;

pub(crate) const MAX_FRAME: usize = 8 * 1024 * 1024;

pub(crate) enum ReadError {
    Http(reqwest::Error),
    TooLarge,
}

pub(crate) async fn read_body(mut response: Response) -> Result<String, ReadError> {
    if response
        .content_length()
        .is_some_and(|size| size > MAX_FRAME as u64)
    {
        return Err(ReadError::TooLarge);
    }
    let mut buffer = Vec::new();
    while let Some(bytes) = response.chunk().await.map_err(ReadError::Http)? {
        if buffer.len() + bytes.len() > MAX_FRAME {
            return Err(ReadError::TooLarge);
        }
        buffer.extend_from_slice(&bytes);
    }
    Ok(String::from_utf8_lossy(&buffer).into_owned())
}
