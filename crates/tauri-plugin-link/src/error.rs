use serde::{ser::SerializeStruct, Serialize, Serializer};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("joining or hosting a network is only possible on Android")]
    Unsupported,
    /// A network name or password this plugin will not host.
    #[error("{0}")]
    Invalid(&'static str),
    /// Android turned the request down. See the README for the codes.
    #[error("{message}")]
    Refused { code: String, message: String },
    #[error("the phone is not on the laptop's network")]
    NotJoined,
    #[error("could not tie the socket to the link: {0}")]
    Bind(std::io::Error),
    #[error("the Android side failed: {0}")]
    Plugin(String),
}

impl Error {
    pub fn code(&self) -> &str {
        match self {
            Error::Unsupported => "unsupported",
            Error::Invalid(_) => "invalid",
            Error::Refused { code, .. } => code,
            Error::NotJoined => "not_joined",
            Error::Bind(_) => "bind_failed",
            Error::Plugin(_) => "plugin",
        }
    }
}

// The interface gets `{ code, message }`.
impl Serialize for Error {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_struct("Error", 2)?;
        out.serialize_field("code", self.code())?;
        out.serialize_field("message", &self.to_string())?;
        out.end()
    }
}
