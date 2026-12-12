//! Product Core - Shared product catalog models
//! PRD §3.1, §5.2.1, §5.2.2

pub mod product;
pub mod attribute;
pub mod error;

pub use product::{Product, ProductCategory, ProductLifecycle, ProductCreate, ProductUpdate};
pub use attribute::{Attribute, AttributeDataType, AttributeCreate};
pub use error::{ProductError, Result};
