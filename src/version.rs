//! Supported PDF header versions.
use std::io;

/// PDF version for new documents. The default is PDF 1.7.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum PdfVersion {
    V1_4,
    V1_5,
    V1_6,
    #[default]
    V1_7,
    V2_0,
}

impl PdfVersion {
    /// The major and minor numbers used by [crate::Document::with_header].
    pub const fn numbers(self) -> (u8, u8) {
        match self {
            Self::V1_4 => (1, 4),
            Self::V1_5 => (1, 5),
            Self::V1_6 => (1, 6),
            Self::V1_7 => (1, 7),
            Self::V2_0 => (2, 0),
        }
    }
}

impl TryFrom<(u8, u8)> for PdfVersion {
    type Error = io::Error;

    fn try_from(pair: (u8, u8)) -> io::Result<Self> {
        match pair {
            (1, 4) => Ok(Self::V1_4),
            (1, 5) => Ok(Self::V1_5),
            (1, 6) => Ok(Self::V1_6),
            (1, 7) => Ok(Self::V1_7),
            (2, 0) => Ok(Self::V2_0),
            _ => Err(crate::writer::invalid("unsupported PDF version")),
        }
    }
}

impl std::fmt::Display for PdfVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (major, minor) = self.numbers();
        write!(f, "{major}.{minor}")
    }
}

/// Parse a header version such as `1.7` or `2.0` without the `%PDF-` prefix.
impl std::str::FromStr for PdfVersion {
    type Err = io::Error;

    fn from_str(text: &str) -> io::Result<Self> {
        match *text.as_bytes() {
            [major @ b'0'..=b'9', b'.', minor @ b'0'..=b'9'] => {
                Self::try_from((major - b'0', minor - b'0'))
            }
            _ => Err(crate::writer::invalid("expected a PDF version such as 1.7")),
        }
    }
}
