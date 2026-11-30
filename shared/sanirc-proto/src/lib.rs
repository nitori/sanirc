//! Role-neutral IRC message layer.
//!
//! Everything here works on raw bytes: IRC has no defined character encoding, so
//! parameters are kept as octets and decoding is left to the caller. Message tags
//! are the exception — they are UTF-8 by specification.
//!
//! Nothing in this crate knows whether it runs in a client or a server.

pub mod casemap;
pub mod ctcp;
pub mod formatting;
pub mod framing;
pub mod isupport;
pub mod message;
pub mod mode;
pub mod numeric;
pub mod source;
pub mod split;
pub mod sts;
pub mod tags;

pub use casemap::{Casemapping, IrcKey};
pub use framing::LineBuffer;
pub use isupport::{ChanModes, ISupport, ModeKind, Prefix};
pub use message::{Command, EncodeError, Message, ParseError};
pub use mode::ModeChange;
pub use source::Source;
pub use sts::StsPolicy;
pub use tags::{Tag, Tags};
