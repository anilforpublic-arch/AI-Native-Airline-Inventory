//! Product Core - Shared product catalog models
//! PRD §3.1, §5.2.1, §5.2.2

pub mod attribute;
pub mod error;
pub mod product;

pub use attribute::{Attribute, AttributeCreate, AttributeDataType};
pub use error::{ProductError, Result};
pub use product::{Product, ProductCategory, ProductCreate, ProductLifecycle, ProductUpdate};
