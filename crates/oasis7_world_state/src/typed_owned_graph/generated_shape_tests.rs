//! Check staged schema fragments against their actual Rust types before they
//! acquire production Graph implementations and start measuring allocations.
fn check_field_type<T>(_: &T) {}

macro_rules! owned_struct {
    ($($ty:ident)::+, {$($field:ident: $ft:ty,)*}) => {
        const _: fn(&$($ty)::+) = |value| {
            let $($ty)::+ { $($field,)* } = value;
            $(check_field_type::<$ft>($field);)*
        };
    };
    ($($ty:ident)::+, ($($field:ident: $ft:ty,)*)) => {
        const _: fn(&$($ty)::+) = |value| {
            let $($ty)::+($($field,)*) = value;
            $(check_field_type::<$ft>($field);)*
        };
    };
    ($($ty:ident)::+,) => {
        const _: fn(&$($ty)::+) = |value| {
            let $($ty)::+ = *value;
        };
    };
}
macro_rules! owned_enum {
    ($($ty:ident)::+, {$(
        $variant:ident $({$($field:ident: $ft:ty,)*})? $(($($tuple:ident: $tt:ty,)*))?,
    )*}) => {
        const _: fn(&$($ty)::+) = |value| {
            use $($ty)::+ as Declaration;
            match value {
                $(
                    Declaration::$variant $({$($field,)*})? $(($($tuple,)*))? => {
                        $($(check_field_type::<$ft>($field);)*)?
                        $($(check_field_type::<$tt>($tuple);)*)?
                    }
                )*
            }
        };
    };
}

#[path = "generated/types_000.rs"]
mod types_000;
#[path = "generated/types_001.rs"]
mod types_001;
#[path = "generated/types_002.rs"]
mod types_002;
#[path = "generated/types_003.rs"]
mod types_003;
