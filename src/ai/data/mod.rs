//! The AI assistant's side of business data: what is opened to it, the tools it gets and the
//! record changes it proposes. Every read and write goes through `crate::data`.
pub mod policy;
pub mod proposals;
pub mod store;
pub mod tools;
