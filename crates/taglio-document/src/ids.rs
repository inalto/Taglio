use serde::{Deserialize, Serialize};
use uuid::Uuid;
macro_rules! id {
    ($($n:ident),*) => {$(
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $n(pub Uuid);
        impl $n {
            #[allow(clippy::new_without_default)]
            pub fn new() -> Self { Self(Uuid::new_v4()) }
            /// Reproducible identifier for tests, samples and generators.
            pub fn from_name(name: &str) -> Self { Self(Uuid::new_v5(&Uuid::NAMESPACE_OID, name.as_bytes())) }
        }
        impl std::fmt::Display for $n {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { self.0.fmt(f) }
        }
    )*};
}
id!(ProjectId, ShapeId, OperationId, DeviceId, PresetId, ResourceId);
