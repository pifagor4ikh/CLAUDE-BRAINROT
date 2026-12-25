//! Команда плееру от хука.

pub struct Message {
    pub verb: String,
    pub session: String,
    pub transcript: String,
    /// Окно агента; заполняется только для `start` и только на Windows.
    pub host: isize,
}

impl Message {
    pub fn new(verb: &str, session: &str, transcript: &str) -> Self {
        Self { verb: verb.into(), session: session.into(), transcript: transcript.into(), host: 0 }
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let mut parts = std::str::from_utf8(bytes).ok()?.split('\0');
        let message = Self::new(parts.next()?, parts.next()?, parts.next()?);
        Some(message.with_host(parts.next()?.parse().ok()?))
    }

    pub fn with_host(mut self, host: isize) -> Self {
        self.host = host;
        self
    }

    pub fn encode(&self) -> Vec<u8> {
        [&*self.verb, &self.session, &self.transcript, &self.host.to_string()].join("\0").into_bytes()
    }
}
