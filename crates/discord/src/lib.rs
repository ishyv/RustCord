//! The Discord protocol layer of RustCord: typed models, a rate-limit aware REST
//! client and a resumable gateway connection.

<<<<<<< HEAD
=======
pub mod checks;
>>>>>>> d19fef1c2e29cf4d0dc094a271236ab4177f07b4
pub mod commerce;
pub mod fingerprint;
pub mod gateway;
pub mod guard;
pub mod http;
pub mod looks;
pub mod model;
pub mod ratelimit;
pub mod reqlog;
pub mod settings_proto;
pub mod shape;
pub mod spotify;
<<<<<<< HEAD
=======
pub mod trust;
>>>>>>> d19fef1c2e29cf4d0dc094a271236ab4177f07b4

pub use http::Http;
pub use model::*;
