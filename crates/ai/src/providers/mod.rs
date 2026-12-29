//! The providers on top of the protocols. Each builds the model JSON the TypeScript package builds for
//! the same settings, and the credential that is read when a request is sent.
//!
//! Settings come from a config object or from a typed struct; the environment is passed in as a
//! function, so tests never read the real one. Keys are held only in `http::secret::Secret`.

pub mod anthropic;
pub mod google;
pub mod openai;
pub mod openai_compatible;
pub mod route;
pub mod settings;
