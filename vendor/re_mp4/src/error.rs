use std::fmt;

use crate::mp4box::BoxType;

#[derive(Debug)]
pub enum Error {
    IoError(std::io::Error),
    InvalidData(&'static str),
    BoxNotFound(BoxType),
    Box2NotFound(BoxType, BoxType),
    TrakNotFound(u32),
    BoxInTrakNotFound(u32, BoxType),
    BoxInTrafNotFound(u32, BoxType),
    BoxInStblNotFound(u32, BoxType),
    EntryInStblNotFound(u32, BoxType, u32),
    EntryInTrunNotFound(u32, BoxType, u32),
    UnsupportedBoxVersion(BoxType, u8),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IoError(err) => write!(f, "{err}"),
            Self::InvalidData(msg) => write!(f, "{msg}"),
            Self::BoxNotFound(b) => write!(f, "{b} not found"),
            Self::Box2NotFound(a, b) => write!(f, "{a} and {b} not found"),
            Self::TrakNotFound(id) => write!(f, "trak[{id}] not found"),
            Self::BoxInTrakNotFound(id, b) => write!(f, "trak[{id}].{b} not found"),
            Self::BoxInTrafNotFound(id, b) => write!(f, "traf[{id}].{b} not found"),
            Self::BoxInStblNotFound(id, b) => write!(f, "trak[{id}].stbl.{b} not found"),
            Self::EntryInStblNotFound(id, b, idx) => {
                write!(f, "trak[{id}].stbl.{b}.entry[{idx}] not found")
            }
            Self::EntryInTrunNotFound(id, b, idx) => {
                write!(f, "traf[{id}].trun.{b}.entry[{idx}] not found")
            }
            Self::UnsupportedBoxVersion(b, ver) => {
                write!(f, "{b} version {ver} is not supported")
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::IoError(err) => Some(err),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Self {
        Self::IoError(err)
    }
}
