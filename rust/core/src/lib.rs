pub mod analysis;
pub mod debugger;
pub mod demo;
pub mod extensions;
pub mod imports;
pub mod live;
pub mod memory;
pub mod pattern;
pub mod pointers;
pub mod scan;
pub mod table;
pub mod value;

pub use analysis::*;
pub use demo::*;
pub use live::*;
pub use memory::*;
pub use pattern::*;
pub use pointers::*;
pub use scan::*;
pub use table::*;
pub use value::*;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(String),
    #[error("操作已取消")]
    Cancelled,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
