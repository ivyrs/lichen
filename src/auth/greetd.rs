//! The real transport: greetd's socket at `$GREETD_SOCK`.

use super::{Request, Response, Transport, TransportError};
use greetd_ipc::codec::SyncCodec;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

pub struct Greetd {
    path: PathBuf,
    /// Opened on first use, and again after a failure.
    stream: Option<UnixStream>,
}

impl Greetd {
    /// The socket greetd named in `GREETD_SOCK`, if it named one.
    pub fn from_env() -> Option<Self> {
        let path = std::env::var_os("GREETD_SOCK").filter(|path| !path.is_empty())?;
        Some(Self {
            path: PathBuf::from(path),
            stream: None,
        })
    }
}

impl Transport for Greetd {
    fn roundtrip(&mut self, request: &Request) -> Result<Response, TransportError> {
        let stream = match &mut self.stream {
            Some(stream) => stream,
            None => self
                .stream
                .insert(UnixStream::connect(&self.path).map_err(|error| {
                    TransportError(format!("connecting to {}: {error}", self.path.display()))
                })?),
        };

        let result = request
            .write_to(stream)
            .and_then(|()| Response::read_from(stream));
        result.map_err(|error| {
            // The stream may be half-written; start over next time.
            self.stream = None;
            TransportError(error.to_string())
        })
    }
}
