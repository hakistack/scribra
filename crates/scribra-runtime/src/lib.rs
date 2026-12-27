//! Runtime for the Scribra template engine: the native [`Value`] model,
//! operator semantics, the interpreter, scopes, resource limits, the
//! host-function ABI, output sinks and template loaders.
//!
//! Most users should depend on the `scribra` facade crate instead.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod bridge;
pub mod context;
pub mod convert;
pub mod error;
pub mod escape;
pub mod function;
pub mod host;
mod include;
mod interp;
pub mod iter;
pub mod limits;
pub mod loader;
pub mod ops;
pub mod output;
#[cfg(feature = "serde")]
mod serde_impl;
pub mod task;
pub mod time;
pub mod value;

pub use context::{Clock, Context, DateFormatter, Environment, Flow, ScalarFormatter};
pub use error::{ErrorKind, Result, RuntimeError};
pub use function::{
    Args, Effects, FromValue, Function, IntoAsyncFunction, IntoFunction, IntoResult, ParamInfo, ParamKind, Signature,
    VarParams,
};
pub use host::{HostData, HostValue};
pub use include::{IncludeCache, include_function, include_join_function, load_template};
pub use interp::{builtin_member_names, datetime_member, timespan_member};
pub use limits::{CancellationToken, Capabilities, Limits, Options};
pub use loader::{AsyncTemplateLoader, CachePolicy, IncludeRequest, MemoryLoader, TemplateLoader};
pub use output::{FmtOutput, IoOutput, Output};
pub use scribra_syntax::Span;
pub use task::{AsyncRun, BoxFuture, RenderTask};
pub use time::{DateEnum, DateKind, DateTime, DayOfWeek, TimeSpan};
pub use value::{Array, Object, Range, ReadOnlyError, Value};
