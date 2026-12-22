//! Runtime-supplied lexical entries, exact grammar class signatures, classification, persistence,
//! and the revision-keyed overlay every adapter reaches through the session.

pub mod classification;
pub mod generation;
pub mod overrides;
pub mod runtime;
pub mod shape;
pub mod signature;
pub mod stem_shape;
pub mod store;

pub use classification::*;
pub use generation::*;
pub use overrides::active_override_ids;
pub use runtime::*;
pub use shape::validate_shape;
pub use signature::{
    identity_class_id, resolve_features, AuthoredRef, CanonicalFeature, CanonicalFeatureValue,
    ClassCatalog, ClassInfo, ClassPart, ClassPartKind, ClassSignature, ResolvedSignature,
    SignatureId,
};
pub use stem_shape::StemShape;
pub use store::*;
